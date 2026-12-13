<p align="center">
  <img src="docs/logo.svg" width="140" alt="IP Camera Home logo">
</p>

<h1 align="center">IP Camera Home</h1>

<p align="center">
  Watch and control a local IPC365 / Puwell PTZ camera from Windows —<br>
  no cloud account, no internet needed, LAN only.
</p>

<p align="center">
  <a href="https://github.com/yourbossdonpely/ipcamerahome/releases"><img alt="Release" src="https://img.shields.io/github/v/release/yourbossdonpely/ipcamerahome?label=release&color=10b981"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-MIT-green"></a>
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2-blue">
  <img alt="Windows" src="https://img.shields.io/badge/Windows-10%2F11-lightgrey">
</p>

![IP Camera Home app — camera tile and network discovery](docs/screenshots/app-tile.png)

## What this is

A small Windows desktop app (Tauri 2 + React + Rust, ~1.5 MB installer) built
to monitor the outdoor triple-lens camera on a home network — two fixed
lenses plus one moving PTZ ball in a single unit. The camera family speaks
a proprietary TCP protocol on port **23456** (the same one its phone app
uses) and exposes **no RTSP and no standalone ONVIF server** on the tested
firmware — so the app includes a native client for that protocol. The wire
format, opcode map and video demux are documented in
[docs/PROTOCOL.md](docs/PROTOCOL.md); the H.264 demux was verified offline
against captures of the phone app's own sessions (1920×1080 frames decode
cleanly once the 32-byte per-chunk media subheader is stripped).

> ⚠️ **Security first:** the 23456 protocol has no authentication
> ([CVE-2026-61514](https://nvd.nist.gov/vuln/detail/CVE-2026-61514)).
> Anyone who can reach that port can watch, move and reboot the camera.
> Keep these cameras on a trusted LAN/VLAN, never port-forward them, and
> treat the camera's ADB ports (5555/5037, present on the test unit) as a
> debug surface to be aware of, not a feature.

## Download

Grab the Windows installer from the
[latest release](https://github.com/yourbossdonpely/ipcamerahome/releases):
`IP Camera Home_0.1.0_x64-setup.exe` (NSIS, ~1.5 MB), or the MSI. Requirements:
Windows 10/11 with the Microsoft Edge WebView2 runtime (preinstalled on
current Windows) and `ffmpeg` on your `PATH` for the generic RTSP tile
transcoding. No account, no telemetry, nothing leaves your LAN.

## Features

- **Network discovery** — lists every IPv4 interface (home LAN, the camera's
  own `IPC365_AP-…` access point, VPN/virtual adapters), ping-sweeps a
  subnet, reads ARP, probes camera ports (80, 554, 8001, 20202, 6670, 23456,
  5555, …) and runs ONVIF WS-Discovery per interface.
- **Camera tiles** — add cameras by hand or from discovery results (saved
  locally). Tiles support snapshot polling and an ffmpeg-transcoded live
  view for generic RTSP cameras, plus ONVIF device info and PTZ where the
  camera offers it.
- **Vendor-protocol client** — hello/device-info and single-stream live
  video (`0x9c4d` stream-start) proven live from a PC client; the app
  rotates the three lenses over one connection (the camera serves one
  media session at a time) into three auto-starting tiles. See
  `docs/PROTOCOL.md` for the full opcode map, including the warning that
  `0x4f90` is a provisioning trigger that reboots the camera.
- **Provisioning panel** — while joined to the camera's AP, send your home
  Wi-Fi name/password to the camera (`POST :20202/setwifi` on sibling
  firmware) so it joins your home network; then re-scan the LAN to find it.
- **Event log** — every scan, probe and command result, timestamped, in the UI.

## The camera and network it was built against

- Camera AP: `IPC365_AP-XXXXXXXXXXXX` (suffix = device MAC), gateway
  `192.168.233.1`; the PC joins it directly (DHCP lease in `192.168.233.0/24`).
- In AP/setup mode the camera serves **only** its vendor protocol (TCP
  23456, UDP 34569) and ADB — RTSP/ONVIF/snapshot stay silent until the
  camera is provisioned onto a LAN, and even then this firmware starts no
  RTSP/ONVIF listener (measured; see PROTOCOL.md).
- Provisioned onto the home WLAN (2.4 GHz — the radio is 2.4 GHz only), the
  camera takes a DHCP lease on the home subnet and keeps serving 23456
  there. Find it by ping sweep + ARP (match the wlan0 MAC) or by its
  handshake serial. Addresses change with DHCP; never hardcode a lease.
- The camera reboots itself every few minutes while unbound (no cloud
  login), falling back to AP mode — expect brief gaps if you watch logs.

## Build from source

Prerequisites: Node 22+, Rust (MSVC toolchain) with VS 2022 Build Tools,
WebView2 runtime, `ffmpeg` on `PATH`.

```powershell
npm install
npm run tauri dev          # run the app in dev mode
npm run tauri build        # release installer under src-tauri/target/release/bundle/
```

Verified sizes from the v0.1.0 build: app exe 4.38 MiB, NSIS installer
1.46 MiB, MSI 2.13 MiB.

## Project layout

```
src/               React frontend (discovery panel, camera tiles, provisioning, log)
src-tauri/src/     Rust backend: discovery, probes, ONVIF, snapshot, PTZ,
                   provisioning, ffmpeg MJPEG streaming
docs/PROTOCOL.md   Vendor 23456 protocol: frames, opcodes, video demux
docs/logo.svg      App logo
docs/screenshots/  App screenshots used above
```

## Roadmap / status

- [x] Network recon (dual-homed PC: home Ethernet + camera-AP Wi-Fi)
- [x] Framework choice: Tauri 2 over Electron (~1.5 MB vs ~100 MB installer)
- [x] MVP app: discovery, generic RTSP/snapshot tiles, ONVIF info/PTZ, provisioning panel
- [x] Windows installers built (NSIS + MSI) and published as a GitHub release
- [x] Vendor protocol hello/device-info proven from a PC client
- [x] Video demux proven offline (H.264 1080p frames extracted from phone-app captures)
- [x] Live vendor stream proven from a PC client (single stream, multiple combos)
- [ ] Triple-lens rotating mux verified end-to-end in the app (implemented; needs a fresh camera window — see PROTOCOL.md status)
- [ ] PTZ over 23456 (test only with a person watching the phone view — this family has no home/undo)
- [ ] Snapshot/record button, multi-camera grid on the vendor protocol

## Continue this project

1. Read `docs/PROTOCOL.md`, then `src-tauri/src/lib.rs` (backend commands) and
   `src/App.tsx` (UI). State and next steps for the original build are kept
   current in `.100x/STATE.md` when that folder is present.
2. Live-test order: join the camera AP → hello pair → expect `0x4f8f` info +
   `0x4f8b` ack → login `0x4f90` (payload `u32, u32, string`) → expect
   `0x4f91` → stream-start `0x9c4d` (`u16 channel, u16 stream`) → expect
   `0x9c4e` then `0x9c45` video frames → strip 32 bytes per `0x9c45` payload
   → feed Annex-B H.264 to ffmpeg.
3. If a sibling unit behaves differently, trust the wire: capture its phone
   session and compare frames before changing the client.

## Troubleshooting

- **Camera tile stays black:** the camera is probably still in AP/setup mode
  (video services silent) or rebooting. Join `IPC365_AP-…`, run a subnet
  scan, and use the provisioning panel or the phone app once.
- **Camera vanished after provisioning:** it may have fallen back to AP mode
  after a reboot. Rejoin the AP, check `/config/cfg.txt` over ADB if you use
  it, and re-provision. A one-time supervised pairing in the phone app made
  sibling units keep their Wi-Fi config across power cuts.
- **“ffmpeg not found”:** live generic-RTSP tiles need ffmpeg on `PATH`
  (the app says so in its header badge).

## Acknowledgements

Protocol findings build on the IPC360/Victure community write-ups and the
CVE-2026-61514 disclosure linked in `docs/PROTOCOL.md`. Credit to those
researchers — this project just puts a Windows viewer in front of it.
