# Puwell / IPC360 vendor protocol (TCP 23456) — field notes

Measured on one IPC365-family PTZ camera (Allwinner V853, firmware app
`zrt_app` V7.03.23, subtype `PA40B5C0A-GMY_061011`) by capturing the phone
app's own sessions and by reading the camera binary's dispatch table.
Sibling IPC360/Victure write-ups helped with verification, but everything
below marked **measured** was seen on this unit.

> ⚠️ **Security:** this protocol has **no authentication** (see
> CVE-2026-61514, Puwell 23456). Anyone who can reach TCP 23456 can watch,
> move and reboot the camera. Keep these cameras on a trusted LAN/VLAN and
> never port-forward 23456 (or the camera) to the internet.

## Transport

- TCP **23456** — control + video (and a second control/heartbeat channel
  used by the app).
- UDP **34569** — discovery/P2P helpers seen bound on the camera.
- The camera also exposes ADB on 5555/5037 in this firmware. Treat that as
  a debug surface, not a feature to rely on.

## Frame format (measured)

All integers little-endian. Every message is one frame:

| Offset | Size | Field | Notes |
|---|---|---|---|
| 0 | 4 | Magic | `CC DD EE FF` |
| 4 | 4 | Opcode | see table below |
| 8 | 4 | Session | never validated by the camera (CVE-2026-61514); heartbeat frames carry a tick-like value |
| 12 | 4 | Length | **total frame length, header included** |
| 16 | 4 | Zero | always `00 00 00 00` in captures |
| 20 | n | Payload | `Length - 20` bytes |

Header is therefore 20 bytes on the wire. Example heartbeat (client,
repeating while streaming): `cc dd ee ff 01 00 00 00 <sess> 14 00 00 00
00 00 00 00` — total length `0x14` = 20, no payload.

## Hello / device-info exchange (measured, works from a PC client)

Client sends, in order:

1. Opcode `0x4f8e`, session `1`, empty payload (20 bytes).
2. Opcode `0x4f8a`, session `1`, payload = `9a 60 1e 6b 00 00 00 00`
   (28 bytes total). The 4 token bytes from the capture were accepted
   verbatim in later tests.

Server replies on the same connection:

1. Opcode `0x4f8f`, payload (148 B): device serial (12 hex chars,
   null-padded), then three null-padded strings: address, address/gateway,
   netmask; then a `u32` and the subtype string
   (`PA40B5C0A-GMY_061011` on the test unit).
2. Opcode `0x4f8b`, empty payload (20 bytes total) — ack for step 2.

## Command map (from the firmware dispatch table)

Opcodes are compared in a binary-search tree in the camera's network
handler. Measured dispatch (camera-side handler addresses omitted here):

| Opcode | Direction | Meaning |
|---|---|---|
| `0x00000001` | both | heartbeat (20 B, no payload) |
| `0x00004f77` | client → camera | shake/PTZ control class (see PTZ note below) |
| `0x00004f78` | client → camera | shake-control sibling of `0x4f77` |
| `0x00004f88` | client → camera | set-parameters class (reads four `u32` payload fields) |
| `0x00004f8a` | client → camera | hello part 2 (above) |
| `0x00004f8b` | camera → client | hello ack |
| `0x00004f8e` | client → camera | hello part 1 / get device info |
| `0x00004f8f` | camera → client | device info reply |
| `0x00004f90` | client → camera | **provisioning trigger, NOT a viewing login**: payload `u32, u32, char string[]`; the handler deletes `/tmp/hostapd.conf` (via `rm -rf`) and **reboots the camera** into station mode. Sending it always reboots the unit. The server still echoes `0x00004f91` (92 B) first |
| `0x00004f91` | camera → client | login reply (92 B total, echoes the two `u32`s and the string) |
| `0x00009c41` | client → camera | register/associate session packet (stores it on the session object) |
| `0x00009c45` | camera → client | **video chunk** (below) |
| `0x00009c4d` | client → camera | stream request: payload `u32, u32, u16 channel, u16 stream, u32` |
| `0x00009c4e` | camera → client | stream-request reply (44 B total, echoes fields) |
| `0x00009c4f` | client → camera | stop video (posts stop to the media handler, clears session) |
| `0x00009c57` | client → camera | bulk data copy of `length-32` payload bytes |
| `0x0000ea61` | client → camera | set-parameters variant |

Status at time of writing (**project paused 2026-12-13 at the owner's
request; resume checklist in `.100x/STATE.md`**):

- Hello/info (`0x4f8e`/`0x4f8a` → `0x4f8f`/`0x4f8b`): **proven live** from a
  PC client, in AP mode.
- Single-stream live video: **proven repeatedly** — hello → register
  (`0x9c41`) → stream-start (`0x9c4d`, stream field 1) yields `0x9c4e`
  acks and `0x9c45` video chunks; demuxed offline to clean 640×360 and
  1920×1080 H.264 frames. Proven combos include `(len=0, stream=1)`,
  `(len=0, stream=0)`, `(len=1, stream=1)`, `(len=2, stream=1)`.
- Multiple simultaneous connections or back-to-back stream-starts cancel
  all video (**measured**). One connection only, one active stream.
- Successive stream-starts on **one** connection switch streams cleanly:
  the `u32` at payload offset 12 (`field12`) selects 0, 1, 2, 3 in turn,
  and frames are demuxed by the first payload byte (stream id). The app
  implements this as a rotating mux (5 s per stream, three lanes) —
  end-to-end verification in the app is the pending step, because the
  camera's media handler wedges (acks but sends no video) after many
  abrupt test sessions until it reboots.
- `0x4f90` must **never** be sent for viewing: it is the provisioning
  trigger above and reboots the camera every time (measured in disasm:
  `rm -rf /tmp/hostapd.conf`, sleep 1 s, `SystemReboot`).
- Bind state matters: with `bind.Bind=1` (after phone-app pairing) the
  camera closes its local 23456 listener and only serves the cloud relay
  (the slow path). With `Bind=0` the local listener is up, but boot
  cycles between AP mode and failed station attempts unless station
  mode is brought up manually (see README).

**Local-only goal (owner's main aim):** in Wi-Fi/station mode the vendor
app can relay through the vendor's cloud (slow, overseas), which is what
the owner wants to avoid. The direct 23456 client above talks to the
camera's LAN address only — camera → home router (Starlink) → PC/phone,
nothing leaves the house, and latency is local. That requires the camera
provisioned on the home 2.4 GHz WLAN (its config already carries the
SSID) and the client connecting to its DHCP address on that LAN.

## Three sensors in one unit (owner-confirmed, cfg-corroborated)

The test unit physically contains **three cameras**: two fixed lenses and
one moving PTZ ball. Its config carries matching channels
(`capture.ball.*` 1920×1080, `capture.gun.*`, a minor ball sub-stream),
and the daemon heartbeats both sides (`gun`/`ball`). The channel/stream
fields in the `0x9c4d` start request (payload `u16` at +8 and +10) are
the likely selectors; the demuxed stream below (1920×1080) is one of the
channels — which value maps to which lens is part of the live test.

## Video frames (measured, demux proven offline)

Video arrives as opcode `0x9c45` frames on the streaming connection.
Each frame payload is:

```
[4 bytes zero][28 bytes media subheader][media bytes]
```

i.e. **28 bytes to strip** from every `0x9c45` payload (payload here is after the 20-byte header; equivalently 32 bytes after a 16-byte header view). The media length `u32` at payload offset 24 confirms the strip: `strip = payload_len - media_len` is 28 in every measured chunk. Concatenating the
stripped payloads in frame order yields a clean Annex-B H.264 stream
(1920×1080 on the test unit; the subheader's length field at payload
offset 24 equals the media byte count, which is how the 32-byte strip
was verified). `ffprobe` reads the result as H.264 with only the expected
"missing PPS" notes when a capture starts mid-stream.

Media subheader sketch (payload offsets, measured):
`0..4` zero, `4..8` `5f fb 1a 01` constant, then counters/timestamps
(incrementing fields around offsets 8, 14 and 20), a `u16` media length
at offset 24, then the Annex-B bytes (`00 00 00 01` start codes).

## PTZ note

Sibling-model write-ups (Victure PC530 on the same IPC360 platform)
document raw 72-byte `0x4f77` frames for pan/tilt on TCP 23456 with a
persistent connection. The firmware dispatch confirms `0x4f77`/`0x4f78`
live in the shake-control handler (`CLIENT_SET_DEVICE_PANOVIEW_MSG`),
whose payload also carries a mode field — including a mode that toggles
motion detection. **Do not fire PTZ frames blindly**: this camera family
has no position feedback, presets or home, so a test move cannot be
undone remotely. Test with a person watching the phone view.

## What this firmware does not expose (measured)

- No RTSP server (no listener, no protocol strings in the binary).
- No standalone ONVIF server on 80/8080 (the `onvif_enable` config flag
  exists, and internal "OnvifSend" worker threads exist, but nothing
  listens in AP or station mode in the captures).
- No HTTP snapshot endpoint.

The vendor TCP protocol above is the only video path on this unit.

## References

- CVE-2026-61514 — Puwell IP Camera unauthenticated access via TCP 23456
  (Damiri disclosure; header layout and session non-validation).
- Victure PC530 IPC360 tips (girasella/victure-camera-tips-tools) —
  sibling-model PTZ byte sequences and ONVIF notes.
- IPC360 security statement (testofthings/statement-IPC360) — port scan
  of a sibling unit (23456/34567).
