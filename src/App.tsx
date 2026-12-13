import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./App.css";

// ---------- types ----------
interface InterfaceInfo {
  alias: string;
  name: string;
  ipv4: string;
  prefix_length: number;
  gateway: string;
}
interface HostInfo {
  ip: string;
  mac: string;
}
interface OnvifDevice {
  ip: string;
  xaddr: string;
}
interface Camera {
  id: string;
  name: string;
  ip: string;
  rtspPath: string;
  snapshotPort: number;
}
interface DiscoveredHost extends HostInfo {
  subnet: string;
  ports: number[] | null;
}
interface LogEntry {
  t: string;
  msg: string;
}

const RTSP_PRESETS = [
  { label: "Sub-stream /0/av1 (640×360, recommended)", value: "/0/av1" },
  { label: "Main stream /0/av0 (1080p)", value: "/0/av0" },
  { label: "/live/ch0", value: "/live/ch0" },
  { label: "/cam/realmonitor?channel=1&subtype=0", value: "/cam/realmonitor?channel=1&subtype=0" },
  { label: "/onvif1", value: "/onvif1" },
];

const LS_KEY = "ipc_cameras_v1";
function loadCameras(): Camera[] {
  try {
    const raw = localStorage.getItem(LS_KEY);
    if (raw) return JSON.parse(raw) as Camera[];
  } catch {
    /* ignore */
  }
  return [
    {
      id: "cam-outside",
      name: "Outside Camera (IPC365 AP)",
      ip: "192.168.233.1",
      rtspPath: "/0/av1",
      snapshotPort: 8001,
    },
  ];
}

// ---------- camera tile ----------
function CameraTile({
  camera,
  onRemove,
  onLog,
}: {
  camera: Camera;
  onRemove: (id: string) => void;
  onLog: (msg: string) => void;
}) {
  const [mode, setMode] = useState<"none" | "snapshot" | "live">("none");
  const [snapSrc, setSnapSrc] = useState<string | null>(null);
  const [snapError, setSnapError] = useState<string | null>(null);
  const [livePort, setLivePort] = useState<number | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [vendorAct, setVendorAct] = useState(1);
  const modeRef = useRef(mode);
  modeRef.current = mode;

  // snapshot polling
  useEffect(() => {
    if (mode !== "snapshot") return;
    let alive = true;
    const tick = async () => {
      try {
        const b64 = await invoke<string>("fetch_snapshot", {
          ip: camera.ip,
          port: camera.snapshotPort,
        });
        if (!alive) return;
        setSnapSrc(`data:image/jpeg;base64,${b64}`);
        setSnapError(null);
      } catch (e) {
        if (alive) setSnapError(String(e));
      }
    };
    tick();
    const iv = setInterval(tick, 500);
    return () => {
      alive = false;
      clearInterval(iv);
    };
  }, [mode, camera.ip, camera.snapshotPort]);

  const stopLive = useCallback(async () => {
    try {
      await invoke("stop_stream", { id: camera.id });
    } catch {
      /* already stopped */
    }
    setLivePort(null);
  }, [camera.id]);

  // cleanup stream on unmount
  useEffect(() => {
    return () => {
      invoke("stop_stream", { id: camera.id }).catch(() => {});
    };
  }, [camera.id]);

  const startLive = async () => {
    setBusy("live");
    try {
      const rtspUrl = `rtsp://${camera.ip}:554${camera.rtspPath}`;
      const port = await invoke<number>("start_stream", {
        id: camera.id,
        rtspUrl,
      });
      setLivePort(port);
      setMode("live");
      onLog(`${camera.name}: live stream started (ffmpeg → 127.0.0.1:${port}) from ${rtspUrl}`);
    } catch (e) {
      onLog(`${camera.name}: live stream FAILED — ${e}`);
      setMode("none");
    } finally {
      setBusy(null);
    }
  };

  const setView = (m: "none" | "snapshot" | "live") => {
    if (m !== "live") stopLive().catch(() => {});
    setMode(m);
    if (m === "live" && livePort === null) startLive();
  };

  const doPtz = async (label: string, x: number, y: number) => {
    setBusy("ptz");
    try {
      const r = await invoke<string>("onvif_ptz", { ip: camera.ip, x, y });
      onLog(`${camera.name}: PTZ ${label} → ${r.slice(0, 160)}`);
    } catch (e) {
      onLog(`${camera.name}: PTZ ${label} failed — ${e}`);
    } finally {
      setBusy(null);
    }
  };

  const doVendorPtz = async () => {
    setBusy("vptz");
    try {
      const r = await invoke<string>("vendor_ptz", { ip: camera.ip, act: vendorAct });
      onLog(`${camera.name}: vendor PTZ act=${vendorAct} → ${r}`);
    } catch (e) {
      onLog(`${camera.name}: vendor PTZ failed — ${e}`);
    } finally {
      setBusy(null);
    }
  };

  const doInfo = async () => {
    setBusy("info");
    try {
      const r = await invoke<Record<string, string | null>>("onvif_info", { ip: camera.ip });
      setInfo(JSON.stringify(r, null, 2));
      onLog(`${camera.name}: ONVIF info ${JSON.stringify(r)}`);
    } catch (e) {
      setInfo(`error: ${e}`);
      onLog(`${camera.name}: ONVIF info failed — ${e}`);
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="tile">
      <div className="tile-head">
        <div>
          <div className="tile-name">{camera.name}</div>
          <div className="tile-sub">
            {camera.ip} · rtsp :554{camera.rtspPath} · snapshot :{camera.snapshotPort}
          </div>
        </div>
        <span className={`dot ${mode !== "none" && !snapError ? "dot-on" : ""}`} title={snapError ?? mode} />
      </div>

      <div className="viewbox">
        {mode === "live" && livePort !== null ? (
          <img src={`http://127.0.0.1:${livePort}/`} alt="live stream" />
        ) : mode === "snapshot" && snapSrc ? (
          <img src={snapSrc} alt="snapshot stream" />
        ) : (
          <div className="view-empty">
            {mode === "snapshot" && snapError
              ? `Snapshot unavailable: ${snapError}`
              : "No view — pick Snapshot or Live below. If the camera is still in AP/setup mode its video services may not be running yet (see Provisioning)."}
          </div>
        )}
      </div>

      <div className="row">
        <button className={mode === "snapshot" ? "btn btn-active" : "btn"} onClick={() => setView("snapshot")}>
          Snapshot view
        </button>
        <button
          className={mode === "live" ? "btn btn-active" : "btn"}
          onClick={() => setView("live")}
          disabled={busy === "live"}
        >
          {busy === "live" ? "Starting…" : "Live stream"}
        </button>
        <button className="btn" onClick={() => setView("none")}>
          Stop view
        </button>
        <button className="btn" onClick={doInfo} disabled={busy === "info"}>
          ONVIF info
        </button>
        <button className="btn btn-danger" onClick={() => onRemove(camera.id)}>
          Remove
        </button>
      </div>

      <div className="ptz-row">
        <div className="ptz-pad">
          <span />
          <button className="btn btn-sm" disabled={busy === "ptz"} onClick={() => doPtz("up", 0, 0.5)}>▲</button>
          <span />
          <button className="btn btn-sm" disabled={busy === "ptz"} onClick={() => doPtz("left", -0.5, 0)}>◀</button>
          <button className="btn btn-sm" disabled={busy === "ptz"} onClick={() => doPtz("down", 0, -0.5)}>▼</button>
          <button className="btn btn-sm" disabled={busy === "ptz"} onClick={() => doPtz("right", 0.5, 0)}>▶</button>
        </div>
        <div className="ptz-note">
          PTZ (ONVIF): each tap is a fixed step to a mechanical limit — <b>no home/undo exists</b> on this camera family. Move deliberately, one tap at a time.
          <div className="row" style={{ marginTop: 6 }}>
            <label className="lbl">
              Vendor PTZ act=
              <select value={vendorAct} onChange={(e) => setVendorAct(Number(e.target.value))}>
                {[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11].map((n) => (
                  <option key={n} value={n}>{n}</option>
                ))}
              </select>
            </label>
            <button className="btn btn-sm" onClick={doVendorPtz} disabled={busy === "vptz"}>Send</button>
          </div>
        </div>
      </div>

      {info && <pre className="info-box">{info}</pre>}
    </div>
  );
}

// ---------- main app ----------
export default function App() {
  const [interfaces, setInterfaces] = useState<InterfaceInfo[]>([]);
  const [ffmpegOk, setFfmpegOk] = useState<boolean | null>(null);
  const [discovered, setDiscovered] = useState<DiscoveredHost[]>([]);
  const [onvifDevices, setOnvifDevices] = useState<OnvifDevice[]>([]);
  const [scanning, setScanning] = useState<string | null>(null);
  const [cameras, setCameras] = useState<Camera[]>(loadCameras);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [addName, setAddName] = useState("");
  const [addIp, setAddIp] = useState("");
  const [addPath, setAddPath] = useState("/0/av1");
  const [addSnapPort, setAddSnapPort] = useState(8001);
  const [provApIp, setProvApIp] = useState("192.168.233.1");
  const [provSsid, setProvSsid] = useState("");
  const [provKey, setProvKey] = useState("");
  const [provBusy, setProvBusy] = useState(false);
  const [provResult, setProvResult] = useState<string | null>(null);

  const onLog = useCallback((msg: string) => {
    const t = new Date().toLocaleTimeString();
    setLogs((prev) => [{ t, msg }, ...prev].slice(0, 80));
  }, []);

  useEffect(() => {
    localStorage.setItem(LS_KEY, JSON.stringify(cameras));
  }, [cameras]);

  const refreshInterfaces = useCallback(async () => {
    try {
      const ifs = await invoke<InterfaceInfo[]>("get_interfaces");
      setInterfaces(ifs);
      onLog(`Interfaces: ${ifs.map((i) => `${i.alias}=${i.ipv4} (${i.name || "?"})`).join(", ")}`);
    } catch (e) {
      onLog(`get_interfaces failed: ${e}`);
    }
  }, [onLog]);

  useEffect(() => {
    refreshInterfaces();
    invoke<boolean>("ffmpeg_available")
      .then((v) => setFfmpegOk(v))
      .catch(() => setFfmpegOk(false));
    onLog("App started. Tip: scan the Wi-Fi/AP subnet and the home subnet to find cameras.");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const scanSubnet = async (iface: InterfaceInfo) => {
    const base = iface.ipv4.split(".").slice(0, 3).join(".") + ".";
    setScanning(base);
    onLog(`Scanning ${base}0/24 via ${iface.alias} (${iface.ipv4})…`);
    try {
      const hosts = await invoke<HostInfo[]>("ping_sweep", { base });
      onLog(`Ping sweep ${base}0/24: ${hosts.length} host(s) up: ${hosts.map((h) => h.ip).join(", ") || "none"}`);
      setDiscovered((prev) => {
        const merged = prev.filter((h) => !h.ip.startsWith(base));
        return [...hosts.map((h) => ({ ...h, subnet: base, ports: null })), ...merged];
      });
      // probe ports per host
      for (const h of hosts) {
        const ports = await invoke<number[]>("probe_ports", { ip: h.ip });
        setDiscovered((prev) => prev.map((x) => (x.ip === h.ip ? { ...x, ports } : x)));
        onLog(`${h.ip} open ports: ${ports.length ? ports.join(", ") : "none (camera ports silent — may still be booting / in AP mode)"}`);
      }
    } catch (e) {
      onLog(`Scan ${base} failed: ${e}`);
    } finally {
      setScanning(null);
    }
  };

  const discoverOnvif = async (iface: InterfaceInfo) => {
    setScanning(`onvif-${iface.ipv4}`);
    onLog(`ONVIF WS-Discovery from ${iface.ipv4} (5s)…`);
    try {
      const devs = await invoke<OnvifDevice[]>("onvif_discover", { srcIp: iface.ipv4 });
      setOnvifDevices((prev) => {
        const merged = [...devs];
        for (const d of prev) if (!merged.some((m) => m.ip === d.ip)) merged.push(d);
        return merged;
      });
      onLog(devs.length ? `ONVIF found: ${devs.map((d) => d.ip).join(", ")}` : "ONVIF: no replies (normal while camera is in AP/setup mode)");
    } catch (e) {
      onLog(`ONVIF discover failed: ${e}`);
    } finally {
      setScanning(null);
    }
  };

  const addCamera = (ip: string, name?: string) => {
    if (cameras.some((c) => c.ip === ip)) {
      onLog(`Camera ${ip} already in list.`);
      return;
    }
    const cam: Camera = {
      id: `cam-${Date.now()}`,
      name: name || `Camera ${ip}`,
      ip,
      rtspPath: addPath,
      snapshotPort: addSnapPort,
    };
    setCameras((prev) => [...prev, cam]);
    onLog(`Added camera ${cam.name} (${ip})`);
  };

  const submitAdd = () => {
    const ip = addIp.trim();
    if (!/^\d{1,3}(\.\d{1,3}){3}$/.test(ip)) {
      onLog("Add camera: enter a valid IPv4 address.");
      return;
    }
    addCamera(ip, addName.trim() || undefined);
  };

  const doProvision = async () => {
    if (!provSsid.trim()) {
      onLog("Provisioning: enter your home Wi-Fi SSID first.");
      return;
    }
    const ok = window.confirm(
      `Send Wi-Fi settings to the camera at ${provApIp}?\n\nSSID: ${provSsid}\n\nThe camera will reboot and leave its AP — this PC's Wi-Fi connection to IPC365_AP-… will drop. Afterwards scan your home subnet to find the camera's new IP.`
    );
    if (!ok) return;
    setProvBusy(true);
    setProvResult(null);
    try {
      const r = await invoke<string>("provision_camera", {
        apIp: provApIp,
        ssid: provSsid,
        key: provKey,
      });
      setProvResult(r);
      onLog(`Provisioning → ${r.slice(0, 200)}`);
    } catch (e) {
      setProvResult(`error: ${e}`);
      onLog(`Provisioning failed: ${e}`);
    } finally {
      setProvBusy(false);
    }
  };

  return (
    <div className="app">
      <header className="topbar">
        <div>
          <h1>IP Camera Home</h1>
          <p className="subtitle">Monitor &amp; control your local IP cameras — no cloud, LAN only</p>
        </div>
        <div className="topbar-badges">
          {interfaces
            .filter((i) => i.name.toLowerCase().includes("ipc365") || i.name.toLowerCase().includes("ipc360"))
            .map((i) => (
              <span key={i.alias} className="badge badge-ok">
                Camera AP: {i.name} · {i.ipv4}
              </span>
            ))}
          <span className={`badge ${ffmpegOk ? "badge-ok" : ffmpegOk === false ? "badge-warn" : ""}`}>
            ffmpeg: {ffmpegOk === null ? "checking…" : ffmpegOk ? "found" : "NOT FOUND — live view needs ffmpeg on PATH"}
          </span>
          <button className="btn btn-sm" onClick={refreshInterfaces}>Refresh interfaces</button>
        </div>
      </header>

      <div className="layout">
        <aside className="sidebar">
          <section className="panel">
            <h2>Network discovery</h2>
            {interfaces.length === 0 && <p className="muted">No interfaces loaded yet…</p>}
            {interfaces.map((iface) => (
              <div key={iface.alias} className="iface-card">
                <div className="iface-head">
                  <b>{iface.alias}</b>
                  <span className="muted">{iface.ipv4}/{iface.prefix_length}</span>
                </div>
                <div className="muted small">
                  {iface.name || "(no profile name)"}
                  {iface.gateway ? ` · gateway ${iface.gateway}` : ""}
                </div>
                <div className="row">
                  <button className="btn btn-sm" disabled={scanning !== null} onClick={() => scanSubnet(iface)}>
                    {scanning === iface.ipv4.split(".").slice(0, 3).join(".") + "." ? "Scanning…" : "Scan subnet + probe ports"}
                  </button>
                  <button className="btn btn-sm" disabled={scanning !== null} onClick={() => discoverOnvif(iface)}>
                    ONVIF discover
                  </button>
                </div>
              </div>
            ))}

            {discovered.length > 0 && (
              <div className="hosts">
                <h3>Hosts found</h3>
                {discovered.map((h) => (
                  <div key={h.ip} className="host-row">
                    <div className="host-main">
                      <b>{h.ip}</b>
                      {h.mac && <span className="muted small"> {h.mac}</span>}
                      <div className="port-chips">
                        {h.ports === null ? (
                          <span className="muted small">probing…</span>
                        ) : h.ports.length === 0 ? (
                          <span className="muted small">no camera ports</span>
                        ) : (
                          h.ports.map((p) => (
                            <span key={p} className={`chip ${[80, 554, 8001, 20202].includes(p) ? "chip-cam" : ""}`}>{p}</span>
                          ))
                        )}
                      </div>
                    </div>
                    <button className="btn btn-sm" onClick={() => addCamera(h.ip)}>+ Add camera</button>
                  </div>
                ))}
              </div>
            )}

            {onvifDevices.length > 0 && (
              <div className="hosts">
                <h3>ONVIF devices</h3>
                {onvifDevices.map((d) => (
                  <div key={d.ip} className="host-row">
                    <div className="host-main">
                      <b>{d.ip}</b>
                      <div className="muted small">{d.xaddr}</div>
                    </div>
                    <button className="btn btn-sm" onClick={() => addCamera(d.ip)}>+ Add camera</button>
                  </div>
                ))}
              </div>
            )}
          </section>

          <section className="panel">
            <h2>Add a camera manually</h2>
            <label className="lbl">Name<input value={addName} onChange={(e) => setAddName(e.target.value)} placeholder="Outside camera" /></label>
            <label className="lbl">IP address<input value={addIp} onChange={(e) => setAddIp(e.target.value)} placeholder="192.168.1.50" /></label>
            <label className="lbl">
              RTSP path (:554)
              <select value={addPath} onChange={(e) => setAddPath(e.target.value)}>
                {RTSP_PRESETS.map((p) => (
                  <option key={p.value} value={p.value}>{p.label}</option>
                ))}
              </select>
            </label>
            <label className="lbl">Snapshot port<input type="number" value={addSnapPort} onChange={(e) => setAddSnapPort(Number(e.target.value))} /></label>
            <button className="btn btn-primary" onClick={submitAdd}>Add camera</button>
          </section>

          <section className="panel">
            <h2>Provision camera onto home Wi-Fi</h2>
            <p className="muted small">
              Use this while connected to the camera&apos;s AP (<code>IPC365_AP-…</code>) and the camera is not yet
              on your home network. It posts your Wi-Fi name/password to the camera&apos;s <code>:20202/setwifi</code>{' '}
              endpoint; the camera reboots onto your home Wi-Fi. Your password is sent only to the camera and is not stored.
            </p>
            <label className="lbl">Camera AP IP<input value={provApIp} onChange={(e) => setProvApIp(e.target.value)} /></label>
            <label className="lbl">Home Wi-Fi SSID<input value={provSsid} onChange={(e) => setProvSsid(e.target.value)} placeholder="Your home Wi-Fi name" /></label>
            <label className="lbl">Home Wi-Fi password<input type="password" value={provKey} onChange={(e) => setProvKey(e.target.value)} placeholder="(blank if open network)" /></label>
            <button className="btn btn-primary" disabled={provBusy} onClick={doProvision}>
              {provBusy ? "Sending…" : "Send Wi-Fi to camera"}
            </button>
            {provResult && <pre className="info-box">{provResult}</pre>}
            <p className="muted small">
              Note from research on this camera family: a locally-provisioned camera can lose its Wi-Fi config after a
              power cut unless it was once paired with the phone app (360Eyes/iCam365) with internet access. Test after a reboot.
            </p>
          </section>

          <section className="panel">
            <h2>Event log</h2>
            <div className="logbox">
              {logs.length === 0 && <div className="muted small">—</div>}
              {logs.map((l, i) => (
                <div key={i} className="log-line"><span className="log-t">{l.t}</span> {l.msg}</div>
              ))}
            </div>
          </section>
        </aside>

        <main className="cameras-area">
          {cameras.length === 0 && (
            <div className="panel">
              <p>No cameras yet. Scan a subnet on the left, or add one manually.</p>
            </div>
          )}
          {cameras.map((cam) => (
            <CameraTile
              key={cam.id}
              camera={cam}
              onLog={onLog}
              onRemove={(id) => {
                invoke("stop_stream", { id }).catch(() => {});
                setCameras((prev) => prev.filter((c) => c.id !== id));
                onLog(`Removed camera ${cam.name}`);
              }}
            />
          ))}
        </main>
      </div>
    </div>
  );
}
