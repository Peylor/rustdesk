# Multi-GPU High-FPS Zero-Copy Validation & Tuning Plan (V3.3.1)

> **Purpose**: Document the V3.1–V3.3.1 cross-vendor high-FPS (`>= 90 FPS`, up to `500 FPS` opt-in) pacing and encoder architecture (`v1.5.4-wgc-v3.3.1`, branch `feat/wgc-dxgi-fix-1.5.4`, pure technical stack `0001..0011` `328dff3..e883cac`, optional UI/icon/no-autoupdate `0012..0014` `52ce9d8..8376469`) and provide a reproducible LAN benchmark runbook for community validation on GPUs not yet systematically tested (NVIDIA Pascal/Ampere/Ada/Blackwell, AMD Polaris/RDNA 1–4, Intel QSV iGPU/Arc).
>
> **Tested Scope**: Live streaming, high-FPS, UAC, cold-reboot LUID recovery, and encoder probe results below were collected over **LAN on a single Windows 10 host**: `Windows 10 Enterprise LTSC 2021 (Build 19044.1288)` with `NVIDIA GeForce RTX 2080 Ti` (Driver `621.47` / WDDM `32.0.16.2147`, 2026-11-28), `AMD Radeon(TM) Graphics` (Ryzen 7 5700G Vega, WDDM `31.0.21925.1001`, 2026-05-20), and `GameViewer Virtual Display Adapter` (`15.6.5.199`, 2026-02-28, SDR — existing virtual display on the test host only; zero code dependency on third-party display drivers), plus one cross-Internet P2P direct-link observation (~5 ms observed delay, HEVC HW decode, 60 / 120–126 FPS, 3.75 Mbps). General non-LAN environments, other GPUs/drivers, Windows 11, and physical HDR10 monitors have not been systematically matrix-tested.
>
> **Out of Scope**: Entry-level GPUs without hardware video encoders (software encode only — no hardware preset tuning applies).

---

## 1. V3.3 / V3.3.1 High-FPS Pacing Design, Edge-Case Hardening & Why 500 FPS

Before benchmarking individual GPUs, keep the V3.3.1 pacing and encoder architecture clearly in mind:

1. **Upper-Bound Speed Limiter Design**: Video encoding is handled primarily by dedicated hardware codec blocks (NVENC / AMF / QSV), though very high frame rates (240–500 FPS) or 4K still incur D3D11 color-conversion, VRAM bandwidth, and network/CPU overhead. Raising `custom_fps` acts as an accurate **upper speed limiter** — software timer drift should not steal frames within what a user's GPU and LAN can sustain.
2. **Monotonic Deadline Pacing vs. Relative Sleep**: Upstream's `sleep(spf - elapsed)` worked well at 30 FPS (33.3 ms/frame, where +0.42 ms Windows timer wakeup overshoot only lost ~0.3 FPS). At 120–500 FPS (2.0–8.3 ms/frame), that +0.42 ms accumulated every frame and pulled 120 FPS down to ~114–115 FPS (theoretical 114.3 FPS). `FramePacer::pace` + `compute_paced_sleep` (`next_deadline += spf`, re-anchoring to `now` on stalls so the pacer does not accumulate catch-up burst debt on weak links) restored steady **120–121 FPS** (**4.98 ms** NVENC encode time/frame) on the tested LAN 4K zero-copy host.
3. **Why Exactly 500 FPS & Upstream Compatibility**: RustDesk's wire protocol and `hwcodec` use a **1 ms integer PTS timebase (`1/1000 s`)**. 500 FPS (2.00 ms/frame) leaves ~1 ms margin for the integer timebase, reinforced by the monotonic 1 ms PTS guard so consecutive frames stay strictly monotonic under typical sub-ms scheduling jitter without long-term clock runaway, while staying wire-compatible with official 1.5.4 (`> 120 FPS` requires patched binaries on both ends; video stays on upstream TCP/KCP — for lossy WAN UDP+FEC cloud gaming, use Sunshine + Moonlight).
4. **Opt-In Controls, Bitrate Pairing & V3.3.1 Edge-Case Hardening (`50dc9a5`, `0010`)**:
   - Default mode preserves upstream's default slow-start congestion protection and default UI 5–120 FPS. LAN power users explicitly tick per-session FPS **More** (5–500 FPS, 1 FPS steps; paired with serialized 4 ms / 250 Hz relative mouse batching and microsecond `fps_calculate`), can optionally set `RUSTDESK_FPS_PACER_MODE=direct` on clean LANs to bypass slow-start, and should also tick Bitrate **More** (e.g., 300%–600%) at high FPS because RustDesk's bitrate formula scales with resolution × bitrate slider rather than multiplying by FPS.
   - **Mid-Session `>= 2.0x` HW Encoder VBV Re-Open (`video_service.rs`)**: Because FFmpeg NVENC/AMF ignore post-open `c_->framerate` mutations under CBR, V3.3.1 automatically re-opens the hardware encoder whenever effective target FPS (`30..=500`) shifts by `>= 2.0x` (e.g., `120 -> 240/300/500` or `500 -> 120`) while skipping rebuilds during `<= 30 FPS` congestion drops or minor ripples (`120 <-> 144`).
   - **Cold-Boot LUID Reprobe & Malformed Cache Protection (`hwcodec.rs`, `vram.rs`)**: Prevents an in-flight cold-boot `--check-hwcodec-config` probe from burning `REPROBED_MISSING_LUIDS` before GPU init finishes, rejects malformed/truncated JSON in `HwCodecConfig::set()`, and gates empty-VRAM reprobe strictly to `H264|H265` when not disabled for service. *(Verified on physical cold reboot 2026-12-11 on the tested LAN Win10 host: `RTX 2080 Ti` `67754:0 -> 67212:0`, secondary `111442:0 -> 110341:0`, `5700G Vega` `73429:0 -> 72437:0`; zero manual intervention -> auto-refreshed `RustDesk_hwcodec.toml` -> `--wgc-helper` with NT shared handles (`0x802`) at `3840x2160` + zero-copy VRAM NVENC steady at 120 FPS / 4.98 ms NVENC encode time across the 6s window, PCIe TX 4.3–7.0 MB/s compressed bitstream vs ~3,980 MB/s uncompressed 4K@120 BGRA host readback, health check PASS (`exit=0`), `rustdesk.exe` net handle delta `-16` over the 30s window, 0 RustDesk crash events in Windows Event Log through reboot/reprobe/streaming.)*
   - **500 Hz Client Stability & Serialized 250 Hz Relative Mouse (`client.rs`, `io_loop.rs`, `relative_mouse_model.dart`)**: Extends high-FPS `fps_calculate` averaging window to `>= 250 ms` (up to 120 frames), scales `queue_burst_slack` by `min(custom_fps, min_decode_fps) / 60` (`1..=8`), adds a 2s cooldown to `force_push` `refresh_video`, and serializes 4 ms relative-mouse async FFI flushes (`_flushInProgress` + `_enableRequestId`) with `_skipNextMouseMove` + NTP-safe 250 ms edge-recenter protection.

---

## 2. Current Cross-Vendor Implementation & Host Empirical Baseline (V3.3.1)

All `>= 90 FPS` encoder options in `hwcodec/cpp/common/util.cpp` (`set_av_codec_ctx`) and V3.3.1 pacing/codec changes (`video_service.rs`, `video_qos.rs`, `common.rs`, `client.rs`, `io_loop.rs`, `drm_capturer.rs`, `hwcodec.rs`, `vram.rs`, `wgc_ipc.rs`, `dxgi/mod.rs`) are **designed to be vendor-neutral and non-fatal** (every optional `av_opt_set*` logs a warning on `< 0` without aborting `avcodec_open2`, and `< 90 FPS`, including standard 30–60 FPS, keeps default quality presets):

| GPU Family | Target Hardware | Effective FFmpeg 7.1.1 High-FPS (`>= 90 FPS`) Options (Patch + Upstream `hwcodec` Defaults) | Zero-Copy Path | Verification Status (Single LAN Host) |
| :--- | :--- | :--- | :--- | :--- |
| **NVIDIA NVENC** | **Tested**: `RTX 2080 Ti` (`DEV_1E07`, Driver `621.47` / WDDM `32.0.16.2147`, 2026-11-28)<br>**Not tested**: GTX 10 / RTX 30 / 40 / 50 | `preset=p1`, `tune=ull`, `multipass=disabled`, `zerolatency=1`, `delay=0`, `rc=cbr` | WGC-IPC NT shared handle (`0x802`) direct shared texture -> D3D11 `VideoProcessorBlt` -> `hevc_nvenc`/`h264_nvenc` | **Verified on RTX 2080 Ti (`621.47`)**: live LAN 4K **120–121 FPS** (4.98 ms NVENC encode time); **physical cold reboot (2026-12-11)** LUID `67754:0 -> 67212:0` -> auto-refresh & steady 120 FPS / 4.98 ms across 6s window (PCIe TX 4.3–7.0 MB/s, health PASS, 0 crash events); final DLL 4K 10/10 cold-start smoke (`81.3 / 82.6 / 84.2 ms` min/avg/max, handles `311 -> 311 (+0)`), `3440x1440` 144.1 FPS, `p1+ull` 1.38x over `p4`, 500 FPS `avcodec_open2` OK; other NVIDIA SKUs not yet tested *(multi-hour V3.3.1 soak ongoing)* |
| **AMD AMF** | **Tested**: `AMD Radeon(TM) Graphics` (Ryzen 7 5700G Vega, `DEV_1638`, WDDM `31.0.21925.1001`, 2026-05-20)<br>**Not tested**: Polaris / RDNA 1–4 discrete GPUs | `usage=ultralowlatency`, `quality=speed`, `latency=1`, `preencode=0`, `preanalysis=0`, `query_timeout=1000`, `rc=cbr` | WGC-IPC NT shared handle (`0x802`) direct shared texture -> D3D11 `VideoProcessorBlt` -> `hevc_amf`/`h264_amf` | **Verified on Ryzen 7 5700G Vega (`31.0.21925.1001`)**: `opt_ret=0`, physical cold-reboot LUID shift (`73429:0 -> 72437:0`) handled cleanly alongside RTX 2080 Ti, 500 FPS `avcodec_open2` OK, RAM peak 240.5 (1080p) / 159.2 (1440p) / 74.7 FPS (4K); discrete AMD GPUs not yet tested |
| **Intel QSV** | **Not tested**: Intel iGPU / Arc | `preset=veryfast`, `low_delay_brc=1`, `async_depth=1`, `rc_max_rate=bit_rate` | WGC-IPC NT shared handle (`0x802`) -> D3D11VA->QSV derived surface -> `hevc_qsv`/`h264_qsv` | **Not tested on hardware** (FFmpeg 7.1.1 `qsvenc.c` option names checked statically only) |

### Dual-GPU 500 FPS `avcodec_open2` + 60-Frame RAM Encode Probe (Tested Host)

Executed on the tested host (`RTX 2080 Ti 621.47` + `Ryzen 7 5700G Vega 31.0.21925.1001`) with auto-level at `1080p@500`, `1440p@500`, and `4K@500`:
- **`avcodec_open2` Initialization**: All 4 encoders (`h264_nvenc`, `hevc_nvenc`, `h264_amf`, `hevc_amf`) opened cleanly (`err=0`) across `1080p@500`, `2K@500`, and `4K@500` — confirming FFmpeg/driver level auto-selection accepts 500 FPS framerate metadata on these drivers.
- **60-Frame RAM-Path Peak Encode Throughput** *(RAM-upload benchmark; live VRAM zero-copy eliminates PCIe host upload overhead)*:
  - **RTX 2080 Ti (`hevc_nvenc`)**: **340.7 FPS** (1080p) / **225.1 FPS** (1440p) / **115.6 FPS** (4K; live LAN VRAM zero-copy sustained **120–121 FPS** at 4.98 ms NVENC encode time).
  - **Ryzen 7 5700G Vega (`h264_amf`)**: **240.5 FPS** (1080p) / **159.2 FPS** (1440p) / **74.7 FPS** (4K).

---

## 3. Target-Architecture Community Validation Runbook (LAN)

### A. AMD Discrete GPUs (Polaris / RDNA 1–4, RX 500 / 6000 / 7000 / 9000 Series)
1. **Verify AMF Runtime, 500 FPS Open & VRAM Probe**:
   - Confirm `RustDesk_hwcodec.toml` registers `vendor: AMF, driver: FFMPEG` with the live AMD `AdapterLuid` for both `H264` and `H265` (`vram_encode` & `vram_decode`).
   - Verify WGC-IPC shared texture transfer uses NT shared handles (`D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE`, `0x802`) and `gpu_fence_wait()` completes cleanly without tearing/artifacts.
   - Verify `avcodec_open2` at `1080p@500` / `2K@500` / `4K@500` with auto-level, and confirm mid-session `120 -> 240/300` FPS changes trigger clean V3.3.1 VBV encoder re-open.
2. **Benchmark AMF Preset Matrix at 4K (`3840x2160`), 2K (`2560x1440`) & 1080p**:
   - **V3.3.1 known caveat (`>= 90 FPS` only)**: Observed on the test host's `Ryzen 7 5700G Vega` iGPU (WDDM `31.0.21925.1001`, 2026-05-20) — under `usage=ultralowlatency`, the AMD driver defaults `RateControlSkipFrameEnable=true`, which can trigger frame skips/stalls and reduced text sharpness under low bitrates or complex frames (other AMD GPUs untested and may share this default; `< 90 FPS` uses default presets and is unaffected). Explicitly test `skip_frame=0` / `frame_skipping=0` and rate-control tuning for the follow-up release.
   - Compare `hevc_amf` and `h264_amf` under `usage=ultralowlatency + quality=speed + latency=1 + rc=cbr` vs `rc=vbr_latency` (check text sharpness, frame-size spikes, and whether `preanalysis=0` logs warnings).
   - Compare `quality=balanced` vs `quality=speed` on RDNA 3/4 at 4K 120–144 FPS to measure whether newer VCN engines sustain `> 140 FPS` at `balanced` (keeping `speed` for older Polaris/Vega).
   - On Polaris (`RX 500` series / `VCE 3.4`): confirm `usage=ultralowlatency` + `preanalysis=0` logs at most a non-fatal warning and never aborts `avcodec_open2`.
3. **Optional Future RDNA 3/4 Evaluation (AV1 VRAM)**:
   - Evaluate hardware `av1_amf` once upstream RustDesk adds VRAM AV1 negotiation.

### B. NVIDIA Discrete GPUs (Pascal GTX 10 / Ampere RTX 30 / Ada RTX 40 / Blackwell RTX 50)
1. **Benchmark Preset Matrix at 4K (120–144 FPS), 2K (240–300 FPS) & 1080p (360–500 FPS)**:
   - Measure single-session NVENC `averageFps` / `averageLatency` (`nvmlDeviceGetEncoderSessions`) for `p1`, `p2`, `p3`, `p4` with `tune=ull + multipass=disabled + zerolatency=1`.
   - Confirm mid-session `>= 2.0x` FPS shifts (e.g., `120 -> 240/300/500` and `500 -> 120`) re-open NVENC CBR cleanly with updated VBV budget while `120 <-> 144` does not rebuild.
   - If `p2` or `p3` sustains `<= 6.5 ms/frame` (`>= 150 FPS`) at 4K on Ampere/Ada/Blackwell, evaluate sharper 4K text presets without dropping below target refresh.
2. **Verify Pascal (GTX 10-Series — 6th Gen NVENC)**:
   - Confirm `preset=p1 + tune=ull + multipass=disabled + zerolatency=1` and 500 FPS auto-level open cleanly on Pascal drivers (`551+` / NVENC SDK 12.x) for both `h264_nvenc` and `hevc_nvenc` (`max_b_frames = 0`).

### C. Intel iGPU / Arc (Gen9+ / UHD / Xe / Arc — QSV)
1. **Verify `D3D11VA -> QSV` Derived Surface, 500 FPS Open & `low_delay_brc=1`**:
   - Test `hevc_qsv` and `h264_qsv` with `preset=veryfast + low_delay_brc=1 + async_depth=1` at `1080p/2K/4K` up to 500 FPS auto-level.
   - Evaluate `low_power=1` (VDENC fixed-function engine on Gen9+/Gen11+/Xe) empirically; older Gen9 drivers may return `MFX_ERR_UNSUPPORTED` and require automatic fallback to `low_power=0`.
2. **Verify Hybrid GPU (Intel iGPU + NVIDIA/AMD dGPU) Routing & Cold-Boot LUID Reprobe**:
   - Confirm V3.3.1's `REPROBED_MISSING_LUIDS` deduplication (with cold-boot in-flight probe protection and `H264|H265`-only empty-VRAM gating) prevents repeated `--check-hwcodec-config` spawns when one adapter lacks VRAM encode support and recovers cleanly after a physical cold reboot.

---

## 4. Reproducible Local LAN Benchmark Runbook

When running this plan on another GPU host over LAN:
1. **Capture throughput check (`--wgc-helper`, NT shared handle `0x802`)**:
   - Run an isolated Per-Monitor V2 DPI-aware `--wgc-helper` smoke probe against release `librustdesk.dll` + unpacked `rustdesk.exe` (10 cycles x 15 frames + 3s continuous stream).
   - Target metrics: 10/10 PASS, `+0` steady-state handle delta, clean exit `< 100 ms`, throughput matching monitor refresh rate.
2. **Encoder 500 FPS `avcodec_open2` + Live VRAM Telemetry Check**:
   - Run a 60-frame `avcodec_open2` probe across `1080p@500`, `2K@500`, and `4K@500` (auto-level) to confirm driver acceptance and measure RAM-path baseline ceiling.
   - For live LAN zero-copy streaming (with V3.3.1 installed on **both** host and viewer): tick FPS **More** + Bitrate **More** (300%–600%) in the session dialog (optionally set `RUSTDESK_FPS_PACER_MODE=direct` on clean LAN hosts only).
   - NVIDIA: Query NVML `nvmlDeviceGetEncoderSessions` (`averageFps`, `averageLatency` in `us`) and `nvmlDeviceGetEncoderUtilization`.
   - AMD / Intel: Check FFmpeg 7.1.1 D3D11 zero-copy probes + Windows Task Manager `Video Encode` / `3D` counters.
3. **Maintenance Note on `hwcodec` Patch (`--locked` Compatible)**:
   - Because `Cargo.toml` and `Cargo.lock` remain strictly untouched (`--locked`), the V3.1 C++ preset tuning lives in `cpp/common/util.cpp` inside the `hwcodec` Cargo git dependency and is distributed as standalone release asset `hwcodec_v31_high_fps_presets.patch` (`2,009` bytes, `SHA256 7eed519822dd3537281dfa4370d36a336a63b8999c8438b7bd2228ad0b0bf4fc`). Apply it inside your Cargo-cached `hwcodec` git checkout before rebuilding `librustdesk.dll` on a fresh machine.
