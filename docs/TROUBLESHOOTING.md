# Troubleshooting XJAR Play

This guide explains how to collect diagnostic logs from your Xbox and streaming host PC, and how to diagnose common streaming issues.

---

## Collecting Logs

### Xbox (`xjar.log`)

1. Open **Xbox Device Portal** in a browser at `https://<xbox-ip>:11443`.
2. Navigate to **System → File Explorer**.
3. Open `LocalAppData\XJAR\LocalState\`.
4. Download:
   - `xjar.log` (most recent launch)
   - `xjar.log.prev` (previous launch)

### Host PC Logs

- **Sunshine**: `C:\Program Files\Sunshine\config\sunshine.log` (or `%ProgramData%\Sunshine\sunshine.log`, or Web UI → *Troubleshooting → Logs*).
- **Apollo**: `C:\Program Files\Apollo\config\sunshine.log`.
- **Rubylight / Nightjar host**: `%LOCALAPPDATA%\Rubylight\logs` or `%APPDATA%\Rubylight`.

When filing a bug report, please attach `xjar.log` and the relevant section of your host log.

---

## Common Issues

### No Game Audio

XJAR Play diagnoses missing sound automatically — check the in-stream warning pill, the **Sound** line in the Quick Menu (`Hold View + Menu`), or `STREAM audio problem:` / `AUDIO health` in `xjar.log`:

| Indicator / Log Pattern | Likely Cause | What to Try |
|---|---|---|
| **PC sends no audio** (`aud_rx=0` in `xjar.log`) | Host PC is not sending UDP audio, or firewall/audio capture failed | Check the host log for WASAPI / virtual audio sink errors and ensure UDP audio ports are allowed in Windows Firewall. |
| **PC is silent** (`decoded > 0`, `audible=0`, `peak=0`) | Host is streaming digital silence (game is playing to a different Windows playback device) | Turn on **Settings → PC speakers** (sends `localAudioPlayMode=1` so the host captures its normal playback device) and restart the stream. Also check your Windows default playback device and virtual audio sink (e.g., Steam Streaming Speakers / Sunshine / Apollo sink). |
| **Xbox cannot play it** (`decoded > 0`, `audible > 0`, `cb_end=0` or rising `reopens=`) | XAudio2 device was lost or rejected the channel layout (for example after an HDMI mode switch) | Check **Settings → Audio** (try **Stereo** if 5.1/7.1 does not match your TV/AVR setup) and verify Xbox HDMI audio output settings. |
| `aud_dec_fail > 0` or `aud_inv > 0` | Audio encryption / RTP framing mismatch between host and client | Update both XJAR Play and your host server (Sunshine/Apollo/Rubylight) and share `STREAM audio_init` + host logs in a bug report. |

### Video Hitching, Stuttering, or Frame Drops

Check **Settings → Stream statistics** (`STREAM stats` in `xjar.log`):

| Symptom | Likely Cause | What to Try |
|---|---|---|
| High `drops`, `fec_rec`, `need_idr`, or late audio arrival spikes | Wi-Fi congestion, interference, or router buffering | Test wired Ethernet, lower **Bitrate** (or use **Auto**), or drop from 4K to 1440p/1080p. |
| High `dec_drops` or `DECODER send_packet` / `receive_frame` errors | Hardware decoder error or bitstream issue | Check which codec (`H.264`, `HEVC`, `AV1`) was negotiated in `xjar.log` and try switching host codec/preset. |
| `tearing=0` when VRR is expected | Xbox display settings or Display Sync mode | Verify **Allow variable refresh rate** and **120 Hz** are enabled in Xbox *TV & display options*, and set **Settings → Display sync** to **VRR (fastest)**. |
| Low host FPS / low bitrate in host logs | Host GPU/CPU encoder saturation | Confirm hardware encoding (NVENC / AMF / QuickSync) is active on the host, plug laptops into AC power, and lower stream resolution or frame rate. |

### PC Not Discovered Automatically

- Ensure your Xbox and host PC are on the same local subnet (mDNS `_nvstream._tcp.local` uses multicast UDP port `5353` and does not cross routed VLANs without an mDNS reflector).
- Check Windows Firewall on the host PC to allow Sunshine/Apollo/Rubylight on **Private** networks.
- You can always add your host manually by local IP address or hostname from the **PCs** tab.

### HDR10 Looks Washed Out or Doesn't Activate

- XJAR Play switches Xbox HDMI output into HDR10 only once the host actually delivers an HDR10 video stream (10-bit HEVC/AV1 PQ).
- Make sure **Allow HDR10** is enabled in Xbox *TV & display options*, **HDR** is enabled in **Settings → HDR**, and HDR is enabled in Windows / the game on your host PC.
