# IP Camera Home — Windows monitor for your outdoor IP camera

Desktop app (Windows `.exe`) to **discover, watch, and control** the IP camera
outside the house, on the local network only. Built with **Tauri 2 + React + Rust**.

> This README is the running log: aim, what we measured on the actual network,
> what the research says, decisions, and how to build/run. Keep it updated
> as features land.

---

## 1. Aim

- Monitor/control the outdoor IP camera from this Windows PC.
- The camera is on Wi-Fi. Right now this PC is connected to the camera's own
  access point, SSID **`IPC365_AP-406A8EE8D46F`** (user-confirmed).
- Find the camera's IP automatically, show live video, pan/tilt if supported,
  and (later) provision the camera onto the home Wi-Fi so it survives without
  the PC having to join its AP.

## 2. What we measured on this machine (2026-12-13, live recon)

This PC is dual-homed — two networks at once:

| Adapter | IPv4 | Gateway | Network profile | Notes |
|---|---|---|---|---|
| Ethernet (Realtek 2.5GbE) | `192.168.1.27/24` | `192.168.1.1` | "Don PELY's STARLINK GEN 3" | Home LAN / internet |
| Wi-Fi (Killer Wi-Fi 7 BE200) | `192.168.233.20/24` | `192.168.233.1` | **`IPC365_AP-406A8EE8D46F`** | Camera AP — no internet (`LocalNetwork`) |
| Tailscale / Hyper-V vEthernet | `100.112.218.88`, `172.20.x.1` | — | — | Ignored by the app |

SSIDs: `netsh wlan` is blocked without Location permission/elevation, but
`Get-NetConnectionProfile` confirmed the Wi-Fi profile name above.

### Camera AP subnet scan (`192.168.233.0/24`)

- Ping sweep: only **2 hosts up** — this PC (`.20`, self) and the gateway
  **`.1`** (MAC `7A-22-88-95-6B-1C`, ~6 ms). So in AP mode the camera's
  services, if any, live at **`192.168.233.1`**.
- TCP probes (repeated, one at a time): ports **80, 554, 8001, 20202, 6670,
  3576 all timeout** on `.1`. Ports **5037 and 5555 ACCEPT** connections.
- `adb connect 192.168.233.1:5555` **succeeded with no auth** →
  `Linux (none) 4.9.191 armv7l GNU/Linux`. The camera runs embedded Linux with
  an exposed ADB debug service.
- `ffprobe rtsp://192.168.233.1:554/0/av1` → connection failed (nothing on 554).
- ONVIF WS-Discovery multicast (`239.255.255.250:3702`) via both
  `192.168.233.20` and `192.168.1.27` → **no replies**.
- False positive explained: this PC itself listens on `0.0.0.0:554`
  (`wmpnetwk.exe`, Windows Media Sharing) — that is **not** the camera.

### Home LAN (`192.168.1.0/24`) spot-check

Known ARP hosts: gateway `.1` (router, port 80 open), `.72` (port 5555 open,
ADB *unauthorized* → an Android phone, not the camera), `.173`, `.180`
(no camera ports in a quick probe).

### Conclusion from recon

In **AP (setup) mode the camera is not yet serving RTSP/ONVIF/snapshot** on
`192.168.233.1` — only debug ADB responds. This matches the idea that these
cameras start their real services after being provisioned onto a LAN, and/or
part-way through boot. **The app therefore has to work in both states:**

1. **AP mode** — detect the camera AP/gateway, show status, offer Wi-Fi
   provisioning (`/setwifi`, see §3).
2. **Station/LAN mode** — discover the camera on the home subnet and stream.

Re-probe `.1` later without scanning (these cameras drop probes under load):
`http://192.168.233.1:8001/snapshot`, ports 80/554/20202. Record results here.

## 3. Camera research (same camera family: IPC360 Home / iCam365 / TAS-Tech)

Sources: vendor manuals (IPC365 AP hotspot, 360Eyes/iCam365 app flow) and the
reverse-engineering notes at
<https://github.com/jphein/eyeplus-icam365-camera> (measured on live units of
this family; treat as strong hints, verify against *this* unit):

| Surface | Finding |
|---|---|
| RTSP | `rtsp://<ip>:554/0/av1` sub-stream (640×360, H.265, ~12 fps clean) and `/0/av0` main (1080p, H.265, flaky). Other firmwares also use `/live/ch0` or `/cam/realmonitor?channel=1&subtype=0` — the app offers presets + custom path. |
| Codec trap | **H.265 only — no H.264 stream exists.** Browsers/WebView2 can't play it reliably → the app transcodes with ffmpeg sidecar (Rust spawns ffmpeg) or uses JPEG snapshots. |
| Snapshot | `GET http://<ip>:8001/snapshot` → 640×360 JPEG, no auth, ~10–25 KB/frame. Works anywhere, near-zero CPU. |
| ONVIF | Port 80, no auth. `GetDeviceInformation`, `GetProfiles`, `GetStreamUri` work. Path is ignored — the SOAP body decides. |
| PTZ | ONVIF `ContinuousMove` (x>0 right, y>0 up) physically moves the camera, self-terminating steps. **No presets/home/position feedback, `Stop` unsupported.** Warning in-app: moves are big and there's no undo. Vendor `GET :8001/ptzctrl?act=N` also exists (direction map unknown). |
| Provisioning | `POST http://<ap-ip>:20202/setwifi` JSON `{"ssid","key","userid":"0","bind_token":"and_xxxxx"}` → camera reboots into station mode. Both `userid` and `bind_token` are mandatory. **Caveat from research:** locally-provisioned units on that firmware lost Wi-Fi config after power cuts; a one-time supervised pairing with the phone app (360Eyes/iCam365) with internet access made the config durable. Test *this* unit after provisioning. |
| Security | These cameras expose unauthenticated services (incl. the ADB above). Keep them on a trusted LAN; never port-forward. |

## 4. Framework decision

| Option | Verdict |
|---|---|
| **Tauri 2 + React + Rust ✅ chosen** | Installer ~2–10 MB (vs Electron ~90–120 MB), uses system WebView2 (already present: EdgeWebView2 158.x), Rust backend spawns **ffmpeg** to transcode H.265 RTSP → MJPEG/HLS for the webview, and handles discovery/snapshot/ONVIF/provisioning natively. Rust 1.99 (MSVC), Node 22, ffmpeg 9, VS 2022 Build Tools all already installed here. |
| Electron | Same webview video problem (no native RTSP/H.265), ~100 MB+, no advantage for this app. |
| WPF/.NET + LibVLCSharp | Best raw RTSP playback (native VLC), but heavy UI work, VLC embedding quirks, and we'd still rebuild discovery/PTZ. Dotnet 8 is present if we ever revisit. |
| Python (PySide/OpenCV) | Fast prototype, messy `.exe` packaging, weak UI. Rejected. |

**Video strategy:** the webview cannot play RTSP/H.265, so
- *Live mode:* Rust spawns ffmpeg (`-rtsp_transport tcp -i rtsp://…/0/av1`),
  re-encodes to MJPEG, serves `multipart/x-mixed-replace` on
  `127.0.0.1:<port>`; the tile is a plain `<img>`. Low latency, no browser
  decoder needed. (~12 fps sub-stream is plenty for monitoring.)
- *Snapshot mode:* poll `:8001/snapshot` JPEGs through Rust — works even at
  1080p-main quality settings and costs almost no CPU.
- Future option: bundle `go2rtc` sidecar for WebRTC if lower latency is wanted.

## 5. App architecture (MVP)

```
React frontend (src/App.tsx)
  ├─ Discovery panel: interfaces, per-subnet ping-sweep + ARP, port probes, ONVIF multicast
  ├─ Camera tiles: snapshot view, ffmpeg live view, PTZ pad, ONVIF info, remove
  ├─ Add-camera form (IP + RTSP path presets)        └─ persisted in localStorage
  └─ Provisioning panel: send home Wi-Fi to camera in AP mode (/setwifi)
Rust backend (src-tauri/src/lib.rs) — Tauri commands, std-only networking:
  get_interfaces · ping_sweep · probe_ports · onvif_discover
  fetch_snapshot · http_get · onvif_info · onvif_ptz · vendor_ptz
  provision_camera · start_stream / stop_stream (ffmpeg sidecar) · ffmpeg_available
```

Notes: Windows-targeted (uses `ping`, `arp`, PowerShell `Get-NetIPAddress`
for interface/SSID data). All camera traffic stays on the LAN.

## 6. Run / build

Prerequisites (already verified on this PC): Node 22, Rust MSVC toolchain,
VS 2022 Build Tools, WebView2 runtime, ffmpeg on PATH.

```powershell
npm install
npm run tauri dev        # dev window with hot reload
npm run tauri build --debug   # debug exe + MSI/NSIS under src-tauri/target/debug/bundle/
npm run tauri build      # release installer under src-tauri/target/release/bundle/
```

## 7. Roadmap / status

- [x] Network recon: PC IPs, camera AP SSID + gateway `192.168.233.1`, port probes, ADB finding
- [x] Research: RTSP paths, snapshot, ONVIF, PTZ, `/setwifi` provisioning for this camera family
- [x] Framework decision: Tauri 2 (see §4)
- [x] Scaffold: Tauri 2 + React-TS at repo root (`npm create tauri-app`, identifier `com.donpely.ipcamerahome`)
- [x] MVP backend: discovery, probes, ONVIF, snapshot, PTZ, provisioning, ffmpeg MJPEG streaming
- [x] MVP frontend: discovery panel, camera tiles (snapshot + live), PTZ pad, add-camera, provisioning wizard, event log
- [x] Verify build: `npm run build` ✅, `cargo check` ✅, `tauri build` ✅ (2026-12-13)
  - `src-tauri/target/release/ipcamerahome-app.exe` — 4.38 MiB
  - `src-tauri/target/release/bundle/nsis/IP Camera Home_0.1.0_x64-setup.exe` — **1.46 MiB**
  - `src-tauri/target/release/bundle/msi/IP Camera Home_0.1.0_x64_en-US.msi` — 2.13 MiB
  - ffmpeg `mpjpeg` boundary verified empirically (`--ffmpeg` frames) matches the Rust MJPEG server header.
  - Launch smoke test: window opened, title "IP Camera Home", process responding.
- [ ] Live test against the real camera once it serves RTSP/snapshot (after provisioning or when services come up).
  Re-probed `192.168.233.1` ports 80/554/8001/20202 at build time (several minutes after first recon): **still all timeout** — camera still in AP/setup mode serving only ADB (5555/5037). Next step is in-app provisioning or phone-app pairing, then re-scan the home subnet.
- [ ] Later: record/screenshot, multi-camera grid polish, go2rtc WebRTC option, auto-reconnect, DHCP-reservation reminder

## 8. Open questions for the owner

1. Was this camera ever paired with the **360Eyes / iCam365 phone app**? (Affects whether a locally-provisioned Wi-Fi config survives a power cut — see §3.)
2. Do you want the camera **permanently on the home Wi-Fi** (recommended) or keep using its `IPC365_AP-…` hotspot from this PC only?
3. Home Wi-Fi SSID/password needed only when *you* run the provisioning step in-app — it is never stored by the app.

## 9. Changelog

- 2026-12-13 — Recon + research + framework decision (above); scaffolded Tauri 2 app; implemented MVP backend/frontend.
- 2026-12-13 — Build verified: frontend `tsc+vite` ✅, `cargo check` ✅, Tauri bundles built (NSIS 1.46 MiB, MSI 2.13 MiB); app launched OK. Camera at `192.168.233.1` still serving only ADB in AP mode — live-video test pending provisioning/pairing.
