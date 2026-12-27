<p align="center">
  <img src="assets/logo/peylor-logo.svg" alt="Peylor Remote" width="64" /><br>
  <strong>English</strong> | <a href="README_WGC_FIX_ZH.md">中文</a> | <a href="DESIGN_NOTES.md">Design Notes (中文)</a> | <a href="SECURITY.md#english">Security</a> | <a href="https://github.com/Peylor/rustdesk/releases">Releases</a>
</p>

# RustDesk 1.5.4 Windows WGC Zero-Copy Build (Peylor Remote · V3.3.1)

[![Base](https://img.shields.io/badge/RustDesk-1.5.4%20%28244a2dc%29-blue?style=flat-square)](https://github.com/rustdesk/rustdesk/releases/tag/1.5.4)
[![Release](https://img.shields.io/badge/Release-v1.5.4--wgc--v3.3.1-9B7BFF?style=flat-square)](https://github.com/Peylor/rustdesk/releases/tag/v1.5.4-wgc-v3.3.1)
[![License](https://img.shields.io/badge/License-GNU%20AGPL--3.0-green?style=flat-square)](LICENCE)

An independent, unofficial community build modified on **2026-12-12** from official **[RustDesk](https://github.com/rustdesk/rustdesk) `1.5.4` (`244a2dc`)** under **GNU AGPL-3.0** ([`LICENCE`](LICENCE)). Thanks to the upstream team and contributors for the cross-platform `1.5.4` foundation. To respect upstream trademarks and avoid confusion with official RustDesk releases (per **GNU AGPL-3.0 §7(e)**), prebuilt binaries use the **`Peylor Remote` (`Peylor远程`)** identifier; the underlying technical patchset (`0001..0011`) contains zero branding changes and builds cleanly with stock appearance.

This build focuses on fixing **Windows `NT AUTHORITY\SYSTEM` service capture (physical and virtual displays alike)** on RustDesk 1.5.4 — including ~5-second `DXGI_ERROR_ACCESS_LOST` stalls and handle growth on virtual displays, post-reboot fallback out of zero-copy VRAM, Win10 WGC unload faults, and UAC fallback loops — under three hard constraints:
- **Wire-compatible**: Protocol unchanged (`hbb_common` untouched); official 1.5.4 clients and `hbbs`/`hbbr` servers interoperate directly.
- **Zero new dependencies**: `Cargo.toml` and `Cargo.lock` are untouched; added Windows capture and high-resolution timer code calls native Windows system APIs directly without adding new third-party crates.
- **Clean commit split**: Pure technical fixes (`0001..0011`) are strictly separated from optional UI/icon/no-autoupdate commits (`0012..0014`).

Engineering trade-offs: [`DESIGN_NOTES.md`](DESIGN_NOTES.md) *(Chinese)*. Verification policy: [`SECURITY.md`](SECURITY.md#english). Trademark notices & SIL OFL-1.1 attributions: [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md).

> **Technical Discussions (English / Chinese)**: Discussions on WGC capture, shared-VRAM zero-copy, cold-boot LUID recovery, or UAC — and hardware test reports — are welcome in English or Chinese via [Issues](https://github.com/Peylor/rustdesk/issues) or Discussions. Due to work, I don't check email or notifications regularly and catch up when time permits; no reply means I haven't checked my email yet.

> [!IMPORTANT]
> **Tested Scope**: Live verification covers a **single LAN Windows 10 host** (`Win10 LTSC 2021 19044.1288`, `RTX 2080 Ti 621.47`, `Ryzen 7 5700G Vega`) plus one cross-Internet P2P direct-link observation (~5 ms observed delay, HEVC HW decode). General WAN/relay/high-jitter Wi-Fi, other GPUs/drivers, physical HDR10 monitors, and Windows 11 have not been systematically tested — see [Tested Hardware & Empirical Scope](#tested-hardware--empirical-scope) and [Known Limitations](#known-limitations) below; revert to `dxgi` via env var or reinstall official 1.5.4 if issues occur.

---

## Quick Pick & Installation

*Prebuilt binaries are Windows x64 only; macOS connects with official RustDesk 1.5.4 within its 120 FPS protocol cap, or can be self-built from source.*

| Path | Scenario | Asset | Overview |
| :--- | :--- | :--- | :--- |
| **[Path 1 — Standalone EXE](#path-1--standalone-exe-portable-or-fresh-install)** *(Recommended)* | Fresh install, portable use, or migrating official 1.5.4 without Python | `rustdesk-1.5.4-x86_64-wgc-fix.exe` | Verify SHA256; run directly for portable mode, or click **Install** for `SYSTEM` service. Official 1.5.4 migration: back up configs and uninstall locally before installing. |
| **[Path 2 — Safe Drop-In Bundle](#path-2--safe-drop-in-on-official-154-requires-64-bit-python-38)** | Remote atomic replacement with 120s watchdog rollback, or DLL-only keeping official Flutter UI | `rustdesk-1.5.4-x86_64-wgc-fix-v3.3.1-bundle.zip` | Extract ZIP, open **Administrator PowerShell**, run `verify_release_bundle.ps1`, then `deploy_librustdesk_safe.ps1`. |
| **[Path 3 — Build From Source](#build-from-source)** | Independent audit, unbranded (`0001..0011`) builds, or macOS self-builds | `patches/0001..0013` inside `bundle.zip` (13 Windows-relevant) + branch `0014` (macOS tray only) + optional `hwcodec_v31_high_fps_presets.patch` | Apply onto official tag `1.5.4` (`244a2dc`), sync submodules, generate Flutter-Rust bridge, run tests, and build `--locked --release`. |

### Path 1 — Standalone EXE (Portable or Fresh Install)

1. Download `rustdesk-1.5.4-x86_64-wgc-fix.exe` from [GitHub Releases](https://github.com/Peylor/rustdesk/releases/tag/v1.5.4-wgc-v3.3.1) and verify SHA256 against `RELEASE_ASSETS_SHA256SUMS.txt` (`Get-FileHash .\rustdesk-1.5.4-x86_64-wgc-fix.exe -Algorithm SHA256`; see [`SECURITY.md`](SECURITY.md#english)).
2. **Unsigned binary**: Without a commercial Authenticode certificate, Windows SmartScreen may warn on first run (**More info → Run anyway** after verifying SHA256).
3. **Portable vs Service**: Direct launch runs portable mode (interactive session, no UAC elevation UI). For an unattended host, click **Install** inside the app to register the Windows `SYSTEM` service.
4. **Migrating official 1.5.4 (without Python)**: **Do not uninstall over an active RustDesk session** (removing the service drops the connection); run locally or via RDP/SSH, or use Path 2 below for remote upgrades. Back up `%AppData%\RustDesk` and `%SystemRoot%\ServiceProfiles\LocalService\AppData\Roaming\RustDesk` first, uninstall official 1.5.4 *(leaves both config folders intact, removes bundled printer/virtual-display drivers, and may revoke local trusted-device grants if pre-uninstall service sync fails)* and any `.msi` install, then run `.exe` and click **Install** to retain existing ID, password, and server settings.

### Path 2 — Safe Drop-In on Official 1.5.4 (Requires 64-bit Python 3.8+)

*For local installs, use Path 1 above (no Python required). Path 2 provides atomic replacement with 120s watchdog rollback for remote hosts, or DLL-only deployment keeping the official Flutter UI.*

Extract `rustdesk-1.5.4-x86_64-wgc-fix-v3.3.1-bundle.zip` (32 deliverables + `SHA256SUMS.txt` = 33 pure-ASCII paths) and run in **Administrator PowerShell** inside the extracted directory (`verify_release_bundle.ps1` has zero external deps; `deploy_librustdesk_safe.ps1` requires 64-bit Python >= 3.8 in `PATH`):

```powershell
# 1. Offline integrity check (built-in PowerShell 5.1, zero external deps)
powershell -ExecutionPolicy Bypass -File .\scripts\verify_release_bundle.ps1 -BundleDir . -RequireNoExtraFiles

# 2A. Dual-file drop-in (librustdesk.dll + data/app.so: WGC backend + optional UI/no-autoupdate)
#     Service restart briefly disconnects the session; reconnect and run the printed Set-Content
#     command within 120s, or the watchdog rolls both files back automatically.
#     Backups (.bak.<timestamp>) are stored in %ProgramData%\rustdesk-deploy\
powershell -ExecutionPolicy Bypass -File .\scripts\deploy_librustdesk_safe.ps1 `
    -NewDllPath .\librustdesk.dll `
    -NewAppSoPath .\data\app.so `
    -ConfirmTimeoutSec 120

# 2B. Omit -NewAppSoPath for DLL-only deployment (keeps official 1.5.4 Flutter UI;
#     tray icon & disabled update check come from librustdesk.dll)
powershell -ExecutionPolicy Bypass -File .\scripts\deploy_librustdesk_safe.ps1 `
    -NewDllPath .\librustdesk.dll `
    -ConfirmTimeoutSec 120
```

---

## Architecture & Key Changes

The branch contains **14 code commits** (plus repository docs/templates), with `Cargo.toml` / `Cargo.lock` untouched and pure technical fixes cleanly separated from optional branding:

### 1. Pure Technical Patchset (`0001..0011`, `328dff3..e883cac0`)

- **Dual-Mode Zero-Dependency WGC (`0001..0004`)**: Eliminates ~5-second `DXGI_ERROR_ACCESS_LOST` stalls and ~2:1 handle growth observed on virtual displays ([rustdesk#17169](https://github.com/rustdesk/rustdesk/discussions/17169)), and fixes upstream DXGI `release_frame()` ordering and multi-GPU empty-adapter enumeration.
  - **Mode 1 (Portable / Interactive)**: In-process `Windows.Graphics.Capture` with immediate frame release.
  - **Mode 2 (Windows `SYSTEM` Service)**: Skips in-process WGC (unavailable under `NT AUTHORITY\SYSTEM`), spawns a user-session `--wgc-helper`, and passes D3D11 textures via NT shared handles (`D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE`, `0x802`) + `OpenSharedResource1` + synchronous `CMD_HANDLES_OPENED` immediate dual-side `CloseHandle`. Hardened with `PIPE_REJECT_REMOTE_CLIENTS`, user-SID SDDL, PID validation, `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, `CaptureService_*` pre-check, per-monitor exponential backoff (30/60/120/300s), double-buffered `HdrToSdr` + `HdrStateWatcher`, and KMT / DXGI / GDI fallback.
- **Zero-Copy Pass-Through, Cold-Boot LUID Recovery & High-FPS Encoder Switching (`0005..0006`, `0010`)**:
  - Consumer feeds shared ping-pong textures directly into D3D11 `VideoProcessorBlt` → hardware encoder (`release_acquired_slot()`), dropping the second consumer `CopyResource` with zero CPU/PCIe pixel readback.
  - Validates cached `RustDesk_hwcodec.toml` `AdapterLuid` against live `Display::all()` with one-shot deduplicated reprobe (guarded against cold-boot probe races and malformed JSON, gated to enabled `H264|H265`) to restore zero-copy VRAM after reboots.
  - Re-opens CBR hardware encoders whenever effective FPS (`30..=500`) crosses **90 FPS** or shifts by `>= 2.0x` (ignoring `<= 30 FPS` congestion drops); paired external `hwcodec_v31_high_fps_presets.patch` (included in prebuilt binaries) selects low-latency fast presets at `>= 90 FPS` while preserving default quality presets below 90 FPS.
- **Win10 Unload Pin, UAC Loop Fix & GPU Fence (`0007..0008`)**:
  - Pins `GraphicsCapture.dll` via `GetModuleHandleExW(FROM_ADDRESS | PIN)` to prevent Win10 `RoUninitialize()` unload crashes (`0xc0000005`).
  - Aligns input desktop at `video_service::run()` entry and defers clearing `fallback_gdi` until a non-GDI frame arrives (`try_gdi > 0 && !c.is_gdi()`), stopping UAC (`Winlogon`) `DXGI -> VRAM -> GDI -> SWITCH` loops; raises `GPU_FENCE_TIMEOUT_MS` to 1000 ms with post-4 ms command-buffer flush.
- **Monotonic Pacing, Opt-In 500 FPS, 250 Hz Relative Mouse & Polish (`0009..0011`)**:
  - At 30–60 FPS, upstream's per-frame `#[tokio::main]` wait and relative `sleep(spf - elapsed)` lose only ~0.3 FPS to Windows' +0.42 ms timer wakeup overshoot, but at 120–500 FPS that drift drops 120 FPS to ~114–115 FPS (theoretical ~114.3 FPS). Replaced with `Condvar` + Windows high-resolution waitable timer + monotonic deadline (`next_deadline += spf`) that **re-anchors to `now` on stalls** to avoid catch-up bursts.
  - Preserves default 5–120 FPS and slow-start; per-session FPS **More** unlocks 5–500 FPS (2.00 ms/frame leaves ~1 ms margin for RustDesk's 1 ms integer PTS timebase, guarded by monotonic 1 ms PTS enforcement; optional LAN `RUSTDESK_FPS_PACER_MODE=direct`).
  - Upgrades client `fps_calculate` to microsecond precision (`>= 250 ms` / `<= 120` frames), scales `queue_burst_slack` by `min(custom_fps, min_decode_fps) / 60` (`1..=8`), adds a 2s `force_push` `refresh_video` cooldown, serializes 4 ms (250 Hz) relative-mouse flushes with NTP-safe 250 ms recenter protection, silences 1 Hz VRAM poll log spam, guards `>= 8 ms` portable GDI polling, and adds explicit Linux DRM `u8::MAX` clamp.

#### Enabling > 120 FPS (Optional LAN Control)

1. **Run Peylor Remote on both host and viewer** (unpatched official 1.5.4 servers ignore `custom_fps > 120`; sustained frame rate depends on GPU encode/decode headroom, monitor refresh rate, and network bandwidth; systematic live testing covers Windows 10 on both ends).
2. In the session toolbar, open **Display Settings → Image Quality → Custom**, check **FPS ☑ More**, and set target FPS (5–500, 1 FPS steps; default remains 5–120 FPS with upstream slow-start).
3. **Check Bitrate ☑ More and set 300%–600% on LAN** (RustDesk's base bitrate scales with resolution rather than FPS).

<p align="center">
  <img src="assets/screenshots/peylor-custom-fps-500-dark.png" alt="Custom Image Quality 5-500 FPS Dialog (Simplified Chinese UI)" width="520" /><br>
  <em>Simplified Chinese UI shown — top checkbox: Bitrate ☑ More; bottom checkbox: FPS ☑ More.</em>
</p>

### 2. Optional Peylor Remote Theme, Icons & Disabled Auto-Update (`0012..0014`, `52ce9d8..8376469`)

Strictly after `0011` (`0014` `8376469` modifies only macOS menu-bar tray icons with zero impact on Windows binaries, so Windows `bundle.zip` ships `0001..0013`):
- Matte dark charcoal (`#141416`/`#1A1A1D`/`#1C1C1F`) + lavender (`#9B7BFF`/`#8B6CE8`) default palette and dark portable splash, preserving Light / Dark / Follow System switching and the red toolbar close button.
- Black-and-white Peylor icon pack (typeset using `Pinyon Script`) replacing blue icons across Windows, macOS, and Linux (`0014` aligns the macOS menu-bar badge; primary `assets/logo/peylor-logo.{png,ico,svg}` ships in the bundle, with 4 archived SIL OFL-1.1 alternates in repo `assets/logo/`).
- Centered About card retaining upstream GNU AGPL-3.0 copyright, 2026-12-12 modification date, and clickable license link, with static vector text outlines drawn in code (zero bundled font binaries; attributions in [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md)).
- Disables upstream auto-update checks and lower-version upgrade banners across Rust & Flutter to prevent silent or accidental overwrites back to unpatched upstream (first-time **Install** and underlying `APP_NAME = "RustDesk"` config layout remain intact; see [`SECURITY.md`](SECURITY.md#english)).

<p align="center">
  <img src="assets/screenshots/peylor-home-dark.png" alt="Peylor Remote Dark Home Window (Simplified Chinese UI)" width="680" /><br>
  <em>Optional dark charcoal-lavender UI shown in Simplified Chinese.</em>
</p>

---

## Tested Hardware & Empirical Scope

| Component | Exact Hardware | Verified Driver / OS Version | Date | Scope |
| :--- | :--- | :--- | :--- | :--- |
| **Network (Core)** | Local Area Network (LAN) | Direct LAN | — | High-FPS streaming, soak, UAC, and cold-reboot tests |
| **Network (Case)** | Cross-Internet P2P direct link | HEVC HW decode (~5 ms observed delay) | — | 60 FPS nominal / 120–126 FPS peaks, 3.75 Mbps target (0.08–2 Mbps static); single direct-link observation |
| **OS** | Windows 10 Enterprise LTSC 2021 (`21H2`, `x64`) | `Build 19044.1288` (`GraphicsCapture.dll 10.0.19041.488`) | — | `SYSTEM` service (`--wgc-helper`), portable Mode 1, UAC (`Winlogon`), cold reboot |
| **NVIDIA GPU** | `NVIDIA GeForce RTX 2080 Ti` (`DEV_1E07`) | Driver `621.47` / WDDM `32.0.16.2147` | 2026-11-28 | Live 4K zero-copy NVENC steady at 120–121 FPS (4.98 ms NVENC encode time/frame); cold-reboot LUID recovery |
| **AMD iGPU** | `AMD Radeon(TM) Graphics` (Ryzen 7 5700G Vega, `DEV_1638`) | WDDM `31.0.21925.1001` | 2026-05-20 | NT shared-handle + `VideoProcessorBlt`, cold-reboot LUID shift, `avcodec_open2` up to `4K@500` |
| **Virtual Display** | `GameViewer Virtual Display Adapter` (`ROOT\DISPLAY\0000`) | `15.6.5.199` | 2026-02-28 | SDR `3840x2160` & `3440x1440 @144Hz` WGC capture without ~5s `ACCESS_LOST` |
| **Not Systematically Tested** | General WAN / relay / high-jitter Wi-Fi; Intel QSV; other NVIDIA/AMD GPUs & drivers; physical HDR10; Windows 11; multi-hour V3.3.1 soak ongoing | — | — | Public APIs + non-fatal fallback paths; hardware reports welcome |

---

## Verified Test Results

| Verification Dimension | Configuration | Result |
| :--- | :--- | :--- |
| **Live 4K Zero-Copy & Dual-File Cutover** | `3840x2160` LAN, `RTX 2080 Ti` (`621.47`) | Steady **120–121 FPS** (**4.98 ms** NVENC encode time/frame), 0 crashes; 10-cycle isolated cold-start capture smoke passed 10/10 (`81.3 / 82.6 / 84.2 ms` min/avg/max, handles `311 -> 311`) |
| **Live Physical Cold-Reboot LUID Recovery (2026-12-11)** | Single LAN Win10 host, zero manual cache deletion | LUIDs rotated (`RTX 2080 Ti` `67754:0 -> 67212:0`, `5700G Vega` `73429:0 -> 72437:0`); first reconnect auto-refreshed `RustDesk_hwcodec.toml` → 4K zero-copy VRAM NVENC steady at **120 FPS** (**4.98 ms/frame**) across the 6s window, **PCIe TX 4.3–7.0 MB/s** (compressed bitstream only; 4K@120 uncompressed BGRA host readback requires ~3,980 MB/s), health check `exit=0`, `rustdesk.exe` net handle delta `-16` over 30s (no sustained growth), 0 RustDesk crash events in Windows Event Log |
| **Live UAC (`Winlogon`) & Prior Soak** | `3840x2160` zero-copy NVENC *(multi-hour V3.3.1 soak ongoing)* | UAC prompt visible remotely + single-switch recovery back to 4K NVENC (0 loops, 0 crashes), alongside 50.5-min V3.2 soak |
| **Dual-GPU `avcodec_open2` & 60-Frame RAM Probe** | `h264_nvenc`, `hevc_nvenc`, `h264_amf`, `hevc_amf` up to `4K@500` | All 4 encoders opened cleanly (`err = 0`); RAM-upload peak (1080p / 1440p / 4K): RTX 2080 Ti `hevc_nvenc` **340.7 / 225.1 / 115.6 FPS**; 5700G Vega `h264_amf` **240.5 / 159.2 / 74.7 FPS** |
| **Rust Unit Tests (`--locked --release`)** | `scrap` + root crate | **71 passed** (`scrap`: 15 passed + 1 GPU-only `#[ignore]` in `vram::repeat_tests`; root: 56 passed; `0001..0011` alone: **68 passed**) |
| **Flutter Tests** | Full upstream + added widget tests | **207/207 passed** (197 upstream + 4 `More` FPS + 6 Peylor UI/theme/icon/no-autoupdate; `0001..0011` alone: **201/201**) |
| **ABI, Static CRT & Integrity Checks** | `librustdesk.dll`, `data/app.so`, `.exe`, `patches/0001..0013` | **345/345** DLL exports, static `/MT` (0 dynamic CRT), 0 new Cargo deps, offline integrity checks & binary string audit passed (see [`SECURITY.md`](SECURITY.md#english)) |

---

## FAQ

### 1. Why Didn't Task Manager's "Video Encode" % Drop From 120 to 60 FPS?

**Expected behavior.** Hardware encoder presets switch at **90 FPS**: `>= 90 FPS` uses low-latency fast presets (NVENC `p1 + ull`), while `< 90 FPS` (including 30–60 FPS) re-opens with default quality presets (NVENC `p4`) for sharper 4K text.

| Target FPS | NVML Output | Active Preset | NVENC Encode Time | Theoretical Duty Cycle (~Task Manager) |
| :--- | ---: | :--- | ---: | :--- |
| **120 FPS** (`>= 90`) | 120 FPS | Fast low-latency (`p1 + ull`) | 4.98 ms/frame | 597.6 ms/s (~59.8%) |
| **60 FPS** (`< 90`) | 60 FPS | Default quality (`p4`) | 9.92–9.98 ms/frame | 597.0 ms/s (~59.7%, Task Manager ~59%–60%) |

Output FPS, client decode load, and packet rate halve at 60 FPS; the freed encoder budget goes into `p4` compression quality. On a static desktop, encoding pauses and GPU load/power drop naturally.

### 2. Does This Build Depend on `GameViewer Virtual Display Adapter`?

**No — zero dependency.**

- All patches contain zero references to `GameViewer` or any third-party virtual display driver. WGC loads only native Windows DLLs from `C:\Windows\System32` (`LOAD_LIBRARY_SEARCH_SYSTEM32`) and binds to any active `HMONITOR` (with DXGI/GDI fallback).
- `GameViewer` appears in the test table solely because the test host already had that 4K 144 Hz virtual display active (reproducing upstream `#17169`'s ~5s `ACCESS_LOST`; RustDesk only mounts its built-in 60 Hz `Amyuni` display when 0 monitors are active).
- **Headless hosts & virtual displays**: This build does not bundle any additional third-party virtual display driver. Hosts with a physical monitor need nothing extra; headless hosts at 60 Hz continue to use RustDesk 1.5.4's built-in `Amyuni` display; for headless high-refresh streaming (**120 / 144 Hz**), use a physical HDMI/DP dummy plug or install an open-source virtual display driver separately (such as [Virtual-Display-Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver); on Windows 10 IddCx 1.5, [`24.12.24`](https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/tag/24.12.24) is recommended). Once any active display is mounted, WGC picks it up automatically.
- Beyond WGC, the DXGI `release_frame()` / multi-GPU enumeration fixes, cold-reboot `AdapterLuid` recovery, UAC loop fix, monotonic pacing, encoder switching, and 250 Hz relative mouse are independent of any display driver.

### 3. Why Keep `APP_NAME` (`"RustDesk"`) & Disable Auto-Update? Why No Prebuilt macOS `.dmg`?

- **`APP_NAME` & disabled auto-update**: Keeping `"RustDesk"` preserves existing device IDs, permanent passwords, address books, and `hbbs`/`hbbr` settings on hot-swap and allows reverting to official 1.5.4 cleanly. Because config/service paths are shared, upstream auto-update checks and lower-version upgrade banners are disabled across Rust & Flutter to prevent overwriting patched binaries (first-time **Install** remains intact). Track upstream security advisories and [Releases](https://github.com/Peylor/rustdesk/releases) manually (see [`SECURITY.md`](SECURITY.md#english)).
- **No prebuilt macOS `.dmg`**: (1) Core capture fixes are Windows-host-side, and official macOS 1.5.4 connects to this Windows host within its 120 FPS protocol cap; (2) without paid Apple Developer ID notarization, unsigned `.dmg` builds hit Gatekeeper quarantine (`xattr -cr`) and reset TCC privacy permissions on every update; (3) macOS host capture (ScreenCaptureKit / VideoToolbox) has not been hardware-tested. Source and cross-platform icons (`0014`) remain intact for self-builds.

---

## Build from Source

> **Prerequisites**: Official RustDesk 1.5.4 (`244a2dc`) omits generated Flutter-Rust bridge files (`src/bridge_generated*.rs`, `flutter/lib/generated_bridge.dart`). Set up `vcpkg`, LLVM/Clang, Rust `1.75`, and `flutter_rust_bridge_codegen` per [`.github/workflows/build-win-wgc-dll.yml`](.github/workflows/build-win-wgc-dll.yml) before running tests or building. The CI workflow verifies `--locked` builds/tests/ABI without auto-applying optional `hwcodec_v31_high_fps_presets.patch` (included in prebuilt Release binaries).

```bash
git clone --recursive https://github.com/rustdesk/rustdesk.git
cd rustdesk
git checkout 244a2dc  # official tag 1.5.4
git submodule update --init --recursive

# 1. Pure technical patchset (0001..0011, from patches/ inside extracted bundle.zip — no branding changes)
git am /path/to/bundle/patches/0001-*.patch /path/to/bundle/patches/0002-*.patch /path/to/bundle/patches/0003-*.patch \
       /path/to/bundle/patches/0004-*.patch /path/to/bundle/patches/0005-*.patch /path/to/bundle/patches/0006-*.patch \
       /path/to/bundle/patches/0007-*.patch /path/to/bundle/patches/0008-*.patch /path/to/bundle/patches/0009-*.patch \
       /path/to/bundle/patches/0010-*.patch /path/to/bundle/patches/0011-*.patch

# 2. Optional: Peylor Remote UI theme, black-and-white icons, About card & disabled auto-update (0012..0013)
git am /path/to/bundle/patches/0012-*.patch /path/to/bundle/patches/0013-*.patch
# macOS self-builders can also cherry-pick 0014 (8376469) from feat/wgc-dxgi-fix-1.5.4 for the menu-bar badge icon.

# 3. Optional for source builds (already included in prebuilt binaries): run `cargo fetch --locked`, then apply
#    hwcodec_v31_high_fps_presets.patch in $CARGO_HOME/git/checkouts/hwcodec-*/<rev>/ (cpp/common/util.cpp only; Cargo.lock untouched).
#    Main repo triggers >= 90 FPS encoder re-open; this patch selects fast presets (omitting it keeps default presets; all other fixes unaffected).

# 4. Generate Flutter-Rust bridge files, then run tests
#    (--features hwcodec,vram below is Windows x64 only; macOS self-builds follow upstream steps without vram):
#    scrap: 15 passed (+1 GPU-only #[ignore] in vram::repeat_tests)
cargo test --locked --release -p scrap --lib --features hwcodec,vram -- dxgi::wgc hwcodec::tests vram::repeat_tests --test-threads=1

#    root: 56 passed on 0001..0013 (53 passed on 0001..0011; last 3 auto-update tests belong to 0013)
cargo test --locked --release --lib --features hwcodec,vram,flutter -- video_qos static_refresh video_service::tests fps_calculate high_fps_queue_burst_slack check_software_update_clears_update_url is_installed_lower_version_always_disabled auto_update_entrypoints_are_disabled_noops

#    Flutter: 207/207 passed on 0001..0013 (201/201 on 0001..0011)
cd flutter && flutter test
```

---

## Environment Variables, Health Check & Rollback

| Variable | Values | Behavior |
| :--- | :--- | :--- |
| `RUSTDESK_WIN_CAPTURE_BACKEND` | `auto` *(default)* | WGC-first (Mode 1 in-process or Mode 2 `SYSTEM` `--wgc-helper`) with DXGI/GDI fallback & recovery. |
| `RUSTDESK_WIN_CAPTURE_BACKEND` | `wgc` | Explicit WGC preference (falls back to DXGI/GDI on UAC/Winlogon). |
| `RUSTDESK_WIN_CAPTURE_BACKEND` | `dxgi` | Disable WGC and use DXGI Desktop Duplication (no yellow border on Win10 physical monitors). |
| `RUSTDESK_WIN_CAPTURE_BACKEND` | `gdi` | Force top-down GDI capture (diagnostic / emergency fallback). |
| `RUSTDESK_FPS_PACER_MODE` | *unset* *(default)* | Preserves upstream slow-start ramp-up and congestion control alongside monotonic pacing. |
| `RUSTDESK_FPS_PACER_MODE` | `direct` | Optional **LAN-only** mode: skips slow-start ramp-up and paces directly at target custom FPS. |

```powershell
# Read-only health check (inside extracted bundle.zip directory; built-in PowerShell 5.1, zero external deps)
powershell -ExecutionPolicy Bypass -File .\scripts\check_rustdesk_wgc_health.ps1 `
    -SampleSeconds 30 `
    -ExpectedDllSha256 "c650714406ef86610c5a7eeda5f85dbb59f1ba868524e39300690bcacd5864b3"

# Switch to DXGI (Administrator PowerShell; service restart drops active session briefly;
# in portable mode without the service, quit and relaunch .exe)
[Environment]::SetEnvironmentVariable("RUSTDESK_WIN_CAPTURE_BACKEND", "dxgi", "Machine")
Restart-Service RustDesk

# Clear env var to restore default auto (WGC-first)
[Environment]::SetEnvironmentVariable("RUSTDESK_WIN_CAPTURE_BACKEND", $null, "Machine")
Restart-Service RustDesk
```

Reverting to official 1.5.4: for Path 2 deployments, run `Stop-Service RustDesk` in Administrator PowerShell, copy `.bak.<timestamp>` files from `%ProgramData%\rustdesk-deploy\` back over the install directory (stripping the `.bak.<timestamp>` suffix), and run `Start-Service RustDesk`; otherwise back up both config folders locally *(never over an active RustDesk session)*, uninstall, and reinstall official `rustdesk-1.5.4-x86_64.exe`.

---

## Known Limitations

1. **`> 120 FPS` Prerequisites**: Requires Peylor Remote on both host and viewer (prebuilt Windows x64 only; systematically tested on Windows 10 on both ends; unpatched official 1.5.4 servers ignore `custom_fps > 120`), subject to GPU encode/decode headroom, display refresh rate, and network bandwidth.
2. **AMD AMF `>= 90 FPS` Caveat**: Observed on the test host's `Ryzen 7 5700G Vega` iGPU (WDDM `31.0.21925.1001`, 2026-05-20): AMF stays on default presets below 90 FPS, but at `>= 90 FPS`, `usage=ultralowlatency` inherits the driver's default `RateControlSkipFrameEnable=true`, which can cause frame skips/stalls or softer text under low bitrates or complex scenes (other AMD GPUs have not been tested and may share this driver default; NVIDIA and Intel are unaffected). Raise bitrate or stay below 90 FPS in V3.3.1; disabling `skip_frame` and tuning AMF rate control is planned for a follow-up update.
3. **Transport Protocol**: Retains upstream TCP/KCP for wire compatibility; use **Sunshine + Moonlight** for lossy WAN UDP+FEC streaming.
4. **Ongoing Validation**: Multi-hour V3.3.1 soak testing and verification on untested GPUs, physical HDR10 monitors, and Windows 11 remain ongoing.
5. **Win10 Local Yellow Border**: Windows 10 (19041–19045) exposes no public API to suppress the local yellow WGC border (drawn locally by Windows DWM and excluded from WGC captured frames; no DWM hooks). Set `RUSTDESK_WIN_CAPTURE_BACKEND=dxgi` if undesired on physical monitors.
6. **Unsigned Binaries**: `.exe`, rebuilt `librustdesk.dll`, rebuilt `data/app.so`, and icon-updated inner binaries are unsigned (untouched official `flutter_windows.dll` retains its official RustDesk `Purslane Tech` signature); verify SHA256 offline or build from source (see [`SECURITY.md`](SECURITY.md#english)).

---

## License & Attribution

- **Authorship**: **佩伊洛 ([@Peylor](https://github.com/Peylor))** (developed with AI assistance).
- **GNU AGPL-3.0 §5(a)**: **Peylor Remote (`Peylor远程`)** is an independent, unofficial community build modified on **2026-12-12** from upstream [RustDesk](https://github.com/rustdesk/rustdesk) (`1.5.4`, `244a2dc`), licensed under **GNU AGPL-3.0** ([`LICENCE`](LICENCE) in repo / `LICENSE` in release bundle).
- **Trademarks & Brand Identity (GNU AGPL-3.0 §7(e))**:
  - `RustDesk` is a name and trademark of the upstream RustDesk project (Purslane Tech Pte. Ltd.). This fork is independent, unaffiliated with, and not endorsed by upstream; references to `RustDesk` identify the upstream baseline and compatibility only.
  - The `Peylor`, `Peylor Remote`, and `Peylor远程` names and associated logos/icons (`assets/logo/peylor-logo.*` and bundled app icons) identify this community build maintained by **佩伊洛 ([@Peylor](https://github.com/Peylor))**. Source code and assets remain under GNU AGPL-3.0, but per **GNU AGPL-3.0 §7(e)** this license grants no trademark rights to use those names or logos as brand identifiers. Modified redistributions (especially prebuilt binaries/installers) should replace the Peylor name and icons, or apply only the unbranded pure technical patchset `0001..0011`.
- **Third-Party Font Attributions (SIL OFL-1.1)**: Logo artwork and static About-card text graphics were typeset and converted to static vector outlines using **SIL OFL-1.1** typefaces (`Pinyon Script`, `Zhuque Fangsong`, and archived alternates in `assets/logo/`); no font binaries (`.ttf`/`.otf`) are redistributed or modified. Exact copyright notices and verbatim SIL OFL-1.1 text live in [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md).
