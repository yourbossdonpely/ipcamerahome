// IP Camera Home — backend commands.
// Windows-targeted: discovery uses ping/arp/PowerShell, video uses an
// ffmpeg sidecar process transcoding RTSP/H.265 to MJPEG for the webview.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ---------------- small helpers ----------------

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            _ => o.push(c),
        }
    }
    o
}

/// Extract `<prefix:tag>value</...>` or `<tag>value</...>` content (first match).
fn xml_tag(xml: &str, local: &str) -> Option<String> {
    for pat in [format!(":{local}>"), format!("<{local}>")] {
        if let Some(start) = xml.find(&pat) {
            let rest = &xml[start + pat.len()..];
            if let Some(end) = rest.find('<') {
                return Some(rest[..end].trim().to_string());
            }
        }
    }
    None
}

/// Minimal HTTP/1.1 client: returns (status, body_bytes).
/// Handles Content-Length and chunked bodies (Connection: close semantics).
fn http_request(
    ip: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    content_type: &str,
) -> Result<(u16, Vec<u8>), String> {
    let addr: SocketAddr = format!("{ip}:{port}")
        .parse()
        .map_err(|e| format!("bad address {ip}:{port}: {e}"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|e| format!("connect {ip}:{port} failed: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();

    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {ip}:{port}\r\nConnection: close\r\nAccept: */*\r\nAccept-Encoding: identity\r\n"
    );
    if let Some(b) = body {
        req.push_str(&format!(
            "Content-Type: {content_type}\r\nContent-Length: {}\r\n",
            b.len()
        ));
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("write failed: {e}"))?;
    if let Some(b) = body {
        stream
            .write_all(b.as_bytes())
            .map_err(|e| format!("write body failed: {e}"))?;
    }
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("read failed: {e}"))?;

    // split headers / body
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response (no header terminator)".to_string())?;
    let headers = String::from_utf8_lossy(&raw[..split]).to_string();
    let body_bytes = &raw[split + 4..];
    let status: u16 = headers
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    if headers.to_lowercase().contains("transfer-encoding: chunked") {
        Ok((status, decode_chunked(body_bytes)))
    } else {
        Ok((status, body_bytes.to_vec()))
    }
}

fn decode_chunked(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        // find end of size line
        let line_end = match data[pos..].windows(2).position(|w| w == b"\r\n") {
            Some(p) => pos + p,
            None => break,
        };
        let size_str = String::from_utf8_lossy(&data[pos..line_end]).trim().to_string();
        let size = match usize::from_str_radix(size_str.split(';').next().unwrap_or("0"), 16) {
            Ok(n) => n,
            Err(_) => break,
        };
        if size == 0 {
            break;
        }
        let start = line_end + 2;
        let end = (start + size).min(data.len());
        out.extend_from_slice(&data[start..end]);
        pos = end + 2; // skip trailing CRLF
    }
    out
}

fn soap_post(ip: &str, body_inner: &str) -> Result<(u16, String), String> {
    let envelope = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<s:Envelope xmlns:s=\"http://www.w3.org/2003/05/soap-envelope\" xmlns:tds=\"http://www.onvif.org/ver10/device/wsdl\" xmlns:tt=\"http://www.onvif.org/ver10/schema\" xmlns:trt=\"http://www.onvif.org/ver10/media/wsdl\" xmlns:tptz=\"http://www.onvif.org/ver20/ptz/wsdl\"><s:Body>{body_inner}</s:Body></s:Envelope>"
    );
    let (status, bytes) = http_request(ip, 80, "POST", "/onvif/device_service", Some(&envelope), "application/soap+xml; charset=utf-8")?;
    Ok((status, String::from_utf8_lossy(&bytes).to_string()))
}

// ---------------- discovery ----------------

#[derive(serde::Serialize)]
struct InterfaceInfo {
    alias: String,
    name: String,
    ipv4: String,
    prefix_length: u32,
    gateway: String,
}

#[tauri::command]
fn get_interfaces() -> Result<Vec<InterfaceInfo>, String> {
    let script = r#"
$ErrorActionPreference='SilentlyContinue'
$profiles=@{}; Get-NetConnectionProfile | ForEach-Object { $profiles[$_.InterfaceAlias]=$_.Name }
$gw=@{}; Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | ForEach-Object { $gw[$_.InterfaceAlias]=$_.NextHop }
Get-NetIPAddress -AddressFamily IPv4 | Where-Object { $_.IPAddress -notlike '169.254*' -and $_.IPAddress -ne '127.0.0.1' } | ForEach-Object { "$($_.InterfaceAlias)|$($profiles[$_.InterfaceAlias])|$($_.IPAddress)|$($_.PrefixLength)|$($gw[$_.InterfaceAlias])" }
"#;
    let out = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script])
        .output()
        .map_err(|e| format!("failed to run PowerShell: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "PowerShell failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut ifs = Vec::new();
    for line in text.lines() {
        let p: Vec<&str> = line.split('|').collect();
        if p.len() >= 5 {
            ifs.push(InterfaceInfo {
                alias: p[0].trim().to_string(),
                name: p[1].trim().to_string(),
                ipv4: p[2].trim().to_string(),
                prefix_length: p[3].trim().parse().unwrap_or(24),
                gateway: p[4].trim().to_string(),
            });
        }
    }
    Ok(ifs)
}

#[derive(serde::Serialize)]
struct HostInfo {
    ip: String,
    mac: String,
}

#[tauri::command]
fn ping_sweep(base: String) -> Result<Vec<HostInfo>, String> {
    // base like "192.168.233."
    let parts: Vec<&str> = base.split('.').collect();
    if parts.len() != 4 || !parts[3].is_empty() {
        return Err(format!("expected subnet base like '192.168.1.', got '{base}'"));
    }
    let up: Vec<String> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for i in 1..=254u32 {
            let ip = format!("{base}{i}");
            handles.push(scope.spawn(move || {
                let ok = Command::new("ping")
                    .args(["-n", "1", "-w", "300", &ip])
                    .output()
                    .map(|o| {
                        let s = String::from_utf8_lossy(&o.stdout).to_string();
                        s.contains("TTL=")
                    })
                    .unwrap_or(false);
                if ok { Some(ip) } else { None }
            }));
        }
        handles
            .into_iter()
            .filter_map(|h| h.join().ok().flatten())
            .collect()
    });

    // enrich with MACs from arp -a
    let mut mac_by_ip: HashMap<String, String> = HashMap::new();
    if let Ok(out) = Command::new("arp").arg("-a").output() {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let toks: Vec<&str> = line.split_whitespace().collect();
            if toks.len() >= 2 && toks[0].starts_with(&base) {
                let mac = toks[1].to_string();
                if mac.contains('-') {
                    mac_by_ip.insert(toks[0].to_string(), mac);
                }
            }
        }
    }
    let mut hosts: Vec<HostInfo> = up
        .into_iter()
        .map(|ip| HostInfo {
            mac: mac_by_ip.get(&ip).cloned().unwrap_or_default(),
            ip,
        })
        .collect();
    hosts.sort_by_key(|h| {
        h.ip.rsplit('.').next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0)
    });
    Ok(hosts)
}

const PROBE_PORTS: [u16; 13] = [80, 554, 8001, 20202, 6670, 3576, 5555, 5037, 8080, 8899, 37777, 1935, 8554];

#[tauri::command]
fn probe_ports(ip: String) -> Vec<u16> {
    let open: Vec<u16> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for port in PROBE_PORTS {
            let ip2 = ip.clone();
            handles.push(scope.spawn(move || {
                let addr = format!("{ip2}:{port}");
                if let Ok(sa) = addr.parse::<SocketAddr>() {
                    if TcpStream::connect_timeout(&sa, Duration::from_millis(700)).is_ok() {
                        return Some(port);
                    }
                }
                None
            }));
        }
        handles
            .into_iter()
            .filter_map(|h| h.join().ok().flatten())
            .collect()
    });
    let mut o = open;
    o.sort_unstable();
    o
}

#[derive(serde::Serialize)]
struct OnvifDevice {
    ip: String,
    xaddr: String,
}

#[tauri::command]
fn onvif_discover(src_ip: String) -> Vec<OnvifDevice> {
    const PROBE: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<e:Envelope xmlns:e=\"http://www.w3.org/2003/05/soap-envelope\" xmlns:a=\"http://schemas.xmlsoap.org/ws/2004/08/addressing\">\r\n<e:Header><a:MessageID>uuid:11111111-1111-1111-1111-111111111111</a:MessageID><a:To>urn:schemas-xmlsoap-org:ws:2005:04:discovery</a:To><a:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</a:Action></e:Header>\r\n<e:Body><d:Probe xmlns:d=\"http://schemas.xmlsoap.org/ws/2005/04/discovery\" xmlns:tds=\"http://www.onvif.org/ver10/device/wsdl\"><d:Types>tds:Device</d:Types></d:Probe></e:Body></e:Envelope>\r\n";
    let mut devices: Vec<OnvifDevice> = Vec::new();
    let Ok(sock) = UdpSocket::bind((src_ip.as_str(), 0)) else {
        return devices;
    };
    sock.set_read_timeout(Some(Duration::from_millis(700))).ok();
    let start = Instant::now();
    let mut sent_at = Instant::now() - Duration::from_secs(2);
    let mut buf = [0u8; 8192];
    while start.elapsed() < Duration::from_secs(5) {
        if sent_at.elapsed() >= Duration::from_millis(1800) {
            let _ = sock.send_to(PROBE.as_bytes(), ("239.255.255.250", 3702));
            sent_at = Instant::now();
        }
        if let Ok((n, _addr)) = sock.recv_from(&mut buf) {
            let xml = String::from_utf8_lossy(&buf[..n]).to_string();
            if let Some(xaddrs) = xml_tag(&xml, "XAddrs") {
                let first = xaddrs.split_whitespace().next().unwrap_or("").to_string();
                let host = first
                    .trim_start_matches("http://")
                    .trim_start_matches("https://")
                    .split('/').next().unwrap_or("")
                    .split(':').next().unwrap_or("")
                    .to_string();
                if !host.is_empty() && !devices.iter().any(|d| d.ip == host) {
                    devices.push(OnvifDevice { ip: host, xaddr: first });
                }
            }
        }
    }
    devices
}

// ---------------- camera services ----------------

#[tauri::command]
fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// GET http://ip:port/snapshot -> base64 JPEG (for <img src="data:...">)
#[tauri::command]
fn fetch_snapshot(ip: String, port: u16) -> Result<String, String> {
    let (status, body) = http_request(&ip, port, "GET", "/snapshot", None, "text/plain")?;
    if status != 200 {
        return Err(format!("snapshot HTTP {status}"));
    }
    if body.is_empty() {
        return Err("empty snapshot body".to_string());
    }
    Ok(base64_encode(&body))
}

#[tauri::command]
fn onvif_info(ip: String) -> Result<serde_json::Value, String> {
    let (status, xml) = soap_post(&ip, "<tds:GetDeviceInformation/>")?;
    if status != 200 {
        return Err(format!("ONVIF HTTP {status}: {}", &xml[..xml.len().min(300)]));
    }
    Ok(serde_json::json!({
        "manufacturer": xml_tag(&xml, "Manufacturer"),
        "model": xml_tag(&xml, "Model"),
        "firmware": xml_tag(&xml, "FirmwareVersion"),
        "serial": xml_tag(&xml, "SerialNumber"),
        "hardware": xml_tag(&xml, "HardwareId"),
    }))
}

fn first_profile_token(ip: &str) -> String {
    if let Ok((_s, xml)) = soap_post(ip, "<trt:GetProfiles/>") {
        if let Some(pos) = xml.find("token=\"") {
            let rest = &xml[pos + 7..];
            if let Some(end) = rest.find('"') {
                return rest[..end].to_string();
            }
        }
    }
    "Profile_1".to_string()
}

/// ONVIF ContinuousMove. x>0 right, y>0 up. On this camera family a move is a
/// fixed self-terminating step (Stop is unsupported) — keep steps modest.
#[tauri::command]
fn onvif_ptz(ip: String, x: f64, y: f64) -> Result<String, String> {
    let token = first_profile_token(&ip);
    let inner = format!(
        "<tptz:ContinuousMove><tptz:ProfileToken>{token}</tptz:ProfileToken><tptz:Velocity><tt:PanTilt x=\"{x:.2}\" y=\"{y:.2}\"/></tptz:Velocity></tptz:ContinuousMove>"
    );
    let (status, xml) = soap_post(&ip, &inner)?;
    Ok(format!("HTTP {status} (token {token}): {}", xml.trim()))
}

/// Vendor PTZ: GET http://ip:8001/ptzctrl?act=<0..11>
#[tauri::command]
fn vendor_ptz(ip: String, act: u32) -> Result<String, String> {
    let path = format!("/ptzctrl?act={act}");
    let (status, body) = http_request(&ip, 8001, "GET", &path, None, "text/plain")?;
    Ok(format!("HTTP {status}: {}", String::from_utf8_lossy(&body).trim()))
}

/// Provision camera (AP mode) onto a Wi-Fi network:
/// POST http://ap_ip:20202/setwifi {"ssid","key","userid":"0","bind_token":"and_xxxxx"}
/// The camera reboots into station mode afterwards.
#[tauri::command]
fn provision_camera(ap_ip: String, ssid: String, key: String) -> Result<String, String> {
    // bind_token: "and_" + 5 lowercase letters derived from the clock
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 ^ d.as_secs())
        .unwrap_or(12345);
    let mut token = String::from("and_");
    let mut n = nanos;
    for _ in 0..5 {
        token.push((b'a' + (n % 26) as u8) as char);
        n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        n >>= 33;
    }
    let body = format!(
        "{{\"ssid\":\"{}\",\"key\":\"{}\",\"userid\":\"0\",\"bind_token\":\"{}\"}}",
        json_escape(&ssid),
        json_escape(&key),
        token
    );
    let (status, bytes) = http_request(&ap_ip, 20202, "POST", "/setwifi", Some(&body), "application/json")?;
    Ok(format!("HTTP {status}: {}", String::from_utf8_lossy(&bytes).trim()))
}

// ---------------- live stream (ffmpeg -> MJPEG) ----------------

struct StreamHandle {
    child: Child,
    #[allow(dead_code)]
    port: u16,
    stop: Arc<AtomicBool>,
}
struct StreamState(Mutex<HashMap<String, StreamHandle>>);

/// Start ffmpeg transcoding `rtsp_url` to MJPEG, serve it at
/// http://127.0.0.1:<port>/ for use as an <img> src. Returns the port.
#[tauri::command]
fn start_stream(
    state: tauri::State<'_, StreamState>,
    id: String,
    rtsp_url: String,
) -> Result<u16, String> {
    // stop any existing stream with the same id
    {
        let mut map = state.0.lock().map_err(|e| e.to_string())?;
        if let Some(mut old) = map.remove(&id) {
            old.stop.store(true, Ordering::Relaxed);
            let _ = old.child.kill();
            let _ = old.child.wait();
        }
    }
    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel", "error",
            "-rtsp_transport", "tcp",
            "-i", &rtsp_url,
            "-an",
            "-vf", "fps=12,scale=640:-2",
            "-q:v", "6",
            "-f", "mpjpeg",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn ffmpeg (is ffmpeg on PATH?): {e}"))?;
    let mut ffmpeg_out = child.stdout.take().ok_or("ffmpeg stdout not piped")?;

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind failed: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    std::thread::spawn(move || {
        let Ok((mut client, _)) = listener.accept() else { return };
        client.set_write_timeout(Some(Duration::from_secs(10))).ok();
        let header = "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=ffmpeg\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
        if client.write_all(header.as_bytes()).is_err() {
            return;
        }
        let mut buf = [0u8; 16384];
        loop {
            if stop_thread.load(Ordering::Relaxed) {
                break;
            }
            match ffmpeg_out.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if client.write_all(&buf[..n]).is_err() {
                        break; // viewer went away
                    }
                }
            }
        }
    });

    let mut map = state.0.lock().map_err(|e| e.to_string())?;
    map.insert(id, StreamHandle { child, port, stop });
    Ok(port)
}

#[tauri::command]
fn stop_stream(state: tauri::State<'_, StreamState>, id: String) -> Result<(), String> {
    let mut map = state.0.lock().map_err(|e| e.to_string())?;
    if let Some(mut h) = map.remove(&id) {
        h.stop.store(true, Ordering::Relaxed);
        let _ = h.child.kill();
        let _ = h.child.wait();
    }
    Ok(())
}

// ---------------- app entry ----------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(StreamState(Mutex::new(HashMap::new())))
        .invoke_handler(tauri::generate_handler![
            get_interfaces,
            ping_sweep,
            probe_ports,
            onvif_discover,
            ffmpeg_available,
            fetch_snapshot,
            onvif_info,
            onvif_ptz,
            vendor_ptz,
            provision_camera,
            start_stream,
            stop_stream,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
