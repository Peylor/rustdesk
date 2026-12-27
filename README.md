<p align="center">
  <img src="assets/logo/peylor-logo.svg" alt="Peylor Remote" width="96" height="96">
</p>

<p align="center">
  <img src="assets/logo/peylor-logo.svg" alt="Peylor Remote" width="160" /><br>
  <strong>中文</strong> | <a href="README_WGC_FIX.md">English</a> | <a href="DESIGN_NOTES.md">设计说明与取舍</a> | <a href="SECURITY.md">安全校验</a> | <a href="https://github.com/Peylor/rustdesk/releases">Releases 下载</a>
</p>

# Peylor远程 (`Peylor Remote`) — RustDesk 1.5.4 Windows WGC / DXGI 零拷贝与高帧率社区版本（V3.3.1）

[![Base](https://img.shields.io/badge/RustDesk-1.5.4%20%28244a2dc%29-blue?style=flat-square)](https://github.com/rustdesk/rustdesk/releases/tag/1.5.4)
[![Release](https://img.shields.io/badge/Release-v1.5.4--wgc--v3.3.1-9B7BFF?style=flat-square)](https://github.com/Peylor/rustdesk/releases/tag/v1.5.4-wgc-v3.3.1)
[![License](https://img.shields.io/badge/License-GNU%20AGPL--3.0-green?style=flat-square)](LICENCE)
[![CRT](https://img.shields.io/badge/CRT-Static%20%2FMT%20%280%20Dynamic%29-brightgreen?style=flat-square)](#实测验收结果)
[![ABI](https://img.shields.io/badge/DLL%20ABI%20Parity-345%2F345%20Exact-brightgreen?style=flat-square)](#实测验收结果)
[![Deps](https://img.shields.io/badge/New%20Cargo%20Deps-0%20%28Lockfile%20Untouched%29-brightgreen?style=flat-square)](#从官方源码复现构建)

**Peylor远程 (`Peylor Remote`)** 是基于官方 **[RustDesk](https://github.com/rustdesk/rustdesk) `1.5.4` (`244a2dc`)** 的独立非官方社区版本（修改日期 **2026-12-12**，**GNU AGPL-3.0**，见 [`LICENCE`](LICENCE)）。感谢上游团队与贡献者提供的跨平台基础。

本分支面向 **Windows `NT AUTHORITY\SYSTEM` 系统服务采帧（物理屏与虚拟屏均适用）与局域网高刷（120–500 Hz）**，保持三条硬约束：
- **协议兼容**：不动 `hbb_common`，与官方 1.5.4 客户端及自建 `hbbs`/`hbbr` 在 5–120 FPS 直接互通（`> 120 FPS` 需双端均为本版本）。
- **零新增依赖**：`Cargo.toml` / `Cargo.lock` 零改动，全部 WGC / D3D11 / IPC 逻辑直接调用 `System32` 原生系统库。
- **提交解耦**：纯技术补丁（`0001..0011`）与可选外观/图标/禁更新（`0012..0014`）硬拆分，可按需单独摘取。

工程取舍见 [`DESIGN_NOTES.md`](DESIGN_NOTES.md)，供应链校验见 [`SECURITY.md`](SECURITY.md)，商标声明与 SIL OFL-1.1 字体署名见 [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md)。

> **技术交流与反馈**：涉及 WGC 采帧、共享显存零拷贝、冷重启 LUID、UAC 或高刷调优的讨论与硬件实测，直接发至本仓库 [Issues](https://github.com/Peylor/rustdesk/issues) 或 Discussions（中英文均可）。平时工作较忙，不会常看邮件和通知，有空会看并回复；未回复就是还没看邮箱。

> [!IMPORTANT]
> **实测边界**
>
> 实机验证覆盖**局域网单一 Windows 10 宿主机**（`Win10 Enterprise LTSC 2021 Build 19044.1288`、`RTX 2080 Ti` 驱动 `621.47`、`Ryzen 7 5700G Vega` WDDM `31.0.21925.1001`、`GameViewer Virtual Display Adapter 15.6.5.199` SDR——测试机原有虚拟屏，本软件对第三方虚拟屏驱动零引用、零依赖），另含一次跨公网 P2P 直连实测（HEVC 硬解，实测延迟约 5 ms，常规 60 FPS / 动态峰值 120–126 FPS，目标码率 3.75 Mbps，静态 0.08–2 Mbps）。
>
> 通用公网/中继/高抖动无线、其他显卡与驱动、物理 HDR10 显示器及 Windows 11 未做系统化多环境测试；异常时可通过环境变量切回 `dxgi` 或退回官方 1.5.4。

---

## 选包与快速上手

*当前仅提供 Windows x64 预编译版本；macOS 可直接用官方 RustDesk 1.5.4 连接本 Windows 宿主机（协议上限 120 FPS），或从本仓库源码自行编译。*

| 方案 | 适用场景 | 文件 | 操作概览 |
| :--- | :--- | :--- | :--- |
| **[方案 1 — 独立安装包（推荐）](#方案-1--独立安装包便携或全新安装)** | 本机新装、便携运行，或未装 Python 的官方 1.5.4 迁移 | `rustdesk-1.5.4-x86_64-wgc-fix.exe` | 核对 SHA256；直接运行为便携模式，界面内点**「安装」**注册 `SYSTEM` 服务。迁移官版需在本机备份配置并卸载官版后再安装。 |
| **[方案 2 — 官方 1.5.4 安全热替换](#方案-2--官方-154-安全热替换需-64-位-python-38)** | 远程原子热替换（120 秒看门狗自动回滚），或仅替换 DLL 保留官方 Flutter 界面 | `rustdesk-1.5.4-x86_64-wgc-fix-v3.3.1-bundle.zip` | 解压后在管理员 PowerShell 运行 `verify_release_bundle.ps1` 与 `deploy_librustdesk_safe.ps1`。 |
| **[方案 3 — 从官方源码复现构建](#从官方源码复现构建)** | 安全审计、纯技术原版外观构建（仅 `0001..0011`）或 macOS 自编 | `patches/0001..0013`（Windows 相关 13 份）+ 分支 `0014`（仅 macOS 托盘）+ 可选 `hwcodec_v31_high_fps_presets.patch` | 基于官方 `1.5.4` (`244a2dc`) 打补丁、同步子模块、生成桥接并 `--locked --release` 编译测试。 |

### 方案 1 — 独立安装包（便携或全新安装）

1. 从 [GitHub Releases](https://github.com/Peylor/rustdesk/releases/tag/v1.5.4-wgc-v3.3.1) 下载 `rustdesk-1.5.4-x86_64-wgc-fix.exe`，核对 `RELEASE_ASSETS_SHA256SUMS.txt`（`Get-FileHash .\rustdesk-1.5.4-x86_64-wgc-fix.exe -Algorithm SHA256`，详见 [`SECURITY.md`](SECURITY.md)）。
2. **未签名提示**：未购置商业代码签名，首次运行可能触发 SmartScreen“未知发布者”提示，核对 SHA256 后点**「更多信息 → 仍要运行」**。
3. **便携 vs 服务**：直接启动为便携模式（交互会话，无 UAC 提权界面）；常驻被控端在界面内点**「安装」**注册 `SYSTEM` 服务。
4. **从官方 1.5.4 迁移（无 Python）**：**勿在当前 RustDesk 远控会话中执行卸载**（移除服务会立即断联），需在本机或经 RDP/SSH 操作；纯 RustDesk 远程升级改用下方方案 2。操作前先备份 `%AppData%\RustDesk` 与 `%SystemRoot%\ServiceProfiles\LocalService\AppData\Roaming\RustDesk`，卸载官方 1.5.4（默认保留这两处目录，但会卸载自带打印机/虚拟屏驱动，且卸载前服务同步失败时可能吊销本地「已信任设备」列表）及 `.msi` 安装包（如有），随后运行 `.exe` 点**「安装」**即可沿用原有 ID、密码与服务器配置。

### 方案 2 — 官方 1.5.4 安全热替换（需 64 位 Python 3.8+）

*本机操作直接用方案 1 即可，无需 Python；方案 2 用于远程热替换（支持 120 秒看门狗自动回滚），或仅替换 `librustdesk.dll` 保留官方 Flutter 主界面。*

解压 `rustdesk-1.5.4-x86_64-wgc-fix-v3.3.1-bundle.zip`（29 项交付物 + `SHA256SUMS.txt` = 30 个纯 ASCII 路径文件），在解压目录内以**管理员身份**运行 PowerShell（`verify_release_bundle.ps1` 零外部依赖；`deploy_librustdesk_safe.ps1` 需要 `PATH` 中有 64 位 Python >= 3.8）：

```powershell
# 1. 离线完整性校验（内置 PowerShell 5.1，零外部依赖）
powershell -ExecutionPolicy Bypass -File .\scripts\verify_release_bundle.ps1 -BundleDir . -RequireNoExtraFiles

# 2A. 双文件热替换（WGC + 500 FPS UI + 250 Hz 相对鼠标 + Peylor 主题 + 禁用自动更新）
#     切换期间服务重启会断开数秒；重连后 120 秒内执行终端打印的 Set-Content 确认命令，
#     超时看门狗自动回滚双文件。原文件 .bak.<时间戳> 备份位于 %ProgramData%\rustdesk-deploy\
powershell -ExecutionPolicy Bypass -File .\scripts\deploy_librustdesk_safe.ps1 `
    -NewDllPath .\librustdesk.dll `
    -NewAppSoPath .\data\app.so `
    -ConfirmTimeoutSec 120

# 2B. 省略 -NewAppSoPath 仅替换 DLL（保留官方 1.5.4 Flutter 主界面；托盘图标与禁用自动更新随 DLL 生效）
powershell -ExecutionPolicy Bypass -File .\scripts\deploy_librustdesk_safe.ps1 `
    -NewDllPath .\librustdesk.dll `
    -ConfirmTimeoutSec 120
```

### 开启 > 120 FPS

1. **双端均需运行 Peylor Remote**（官方未打补丁的 1.5.4 服务端会静默忽略 `> 120` 帧率请求；实际帧率取决于双方显卡编解码余量、显示器刷新率与网络带宽；当前系统化实测覆盖双端 Windows 10）。
2. 连接后在顶部工具栏打开 **「显示设置」→「画质」→「自定义」**（英文：**Display Settings → Image Quality → Custom**），勾选 **`帧率 ☑ 更多`** 并设定目标帧率（5–500 FPS，1 FPS 步进；默认保持上游 5–120 FPS 与慢启动保护）。
3. **勾选 `码率 ☑ 更多` 并在局域网下调至 300%–600%**（RustDesk 基础码率按分辨率而非帧率计算）。

---

## 架构与核心改动

分支含 **14 个代码提交**（另有仓库文档与模板提交），`Cargo.toml` / `Cargo.lock` 零改动，纯技术修复与可选界面改动严格分层：

### 1. 纯技术补丁集（`0001..0011`，`328dff3..e883cac`）

- **双模式零依赖 WGC（`0001..0004`）**：解决虚拟屏每 ~5 秒 `DXGI_ERROR_ACCESS_LOST` 断流与约 2:1 句柄增长（[rustdesk#17169](https://github.com/rustdesk/rustdesk/discussions/17169)），并修复上游 DXGI `release_frame()` 释放顺序与多显卡空适配器枚举。
  - **模式 1（便携 / 交互会话）**：进程内调用 `Windows.Graphics.Capture` 并即时释放帧。
  - **模式 2（Windows `SYSTEM` 服务）**：跳过在 `NT AUTHORITY\SYSTEM` 下不可用的进程内 WGC，拉起用户会话 `--wgc-helper`，经 D3D11 共享显存 NT 句柄（`D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE`，`0x802`）+ `OpenSharedResource1` + 同步 `CMD_HANDLES_OPENED` 双端即时 `CloseHandle` 传递纹理。命名管道启用 `PIPE_REJECT_REMOTE_CLIENTS`、用户 SID SDDL 与 PID 校验，子进程绑定 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，附 `CaptureService_*` 预检、按屏指数退避（30/60/120/300s）、双缓冲 `HdrToSdr` + `HdrStateWatcher` 及 KMT / DXGI / GDI 回退。
- **零拷贝直通、冷重启 LUID 自愈与高刷硬编切换（`0005..0006`、`0010`）**：
  - 消费端直接将共享 ping-pong 纹理送入 D3D11 `VideoProcessorBlt` → 硬编（`release_acquired_slot()`），省去消费端二次显存拷贝，无 CPU/PCIe 像素回读。
  - 加载 `RustDesk_hwcodec.toml` 时比对实时 `Display::all()` 的 `AdapterLuid`，失效时清理过期项并触发单次去重重探（防冷启动并发竞态、拒收畸形 JSON、仅针对未禁用的 `H264|H265` 触发），完成后自动恢复零拷贝 VRAM。
  - 有效帧率（`30..=500`）跨越 **90 FPS** 或变化 `>= 2.0x` 时重开 CBR 硬编以更新 VBV 参数（忽略 `<= 30 FPS` 拥塞降帧）；配套外部 `hwcodec_v31_high_fps_presets.patch`（已内嵌于预编译包）在 `>= 90 FPS` 切入低延迟预设，`< 90 FPS` 保留默认高画质预设。
- **Win10 卸载钉住、UAC 防循环与 GPU 围栏（`0007..0008`）**：
  - 激活 WGC 后以 `GetModuleHandleExW(FROM_ADDRESS | PIN)` 钉住 `GraphicsCapture.dll`，消除 Win10 `RoUninitialize()` 在回调返回前卸载模块导致的 `0xc0000005` 崩溃。
  - 在 `video_service::run()` 入口先对齐输入桌面，并将清除 `fallback_gdi` 延后至收到首个非 GDI 帧后执行（`try_gdi > 0 && !c.is_gdi()`），阻断 UAC 安全桌面下的 `DXGI -> VRAM -> GDI -> SWITCH` 循环；`GPU_FENCE_TIMEOUT_MS` 放宽至 1000 ms（超过 4 ms 自动 flush 命令缓冲，低于 Windows 2 秒 TDR）。
- **单调定速、可选 500 FPS、250 Hz 相对鼠标与收口（`0009..0011`）**：
  - 30–60 FPS 下上游的逐帧 `#[tokio::main]` 等待与相对补睡 `sleep(spf - elapsed)` 误差极小（+0.42 ms 唤醒过冲在 30 FPS 下仅约 0.3 FPS），但在 120–500 FPS 下会被放大（120 FPS 掉至约 114–115 FPS，理论约 114.3 FPS）。改为 `Condvar` + Windows 高精度可等待定时器 + **单调截止时钟**（`next_deadline += spf`），遇阻塞**立刻重锚到 `now`**，不累积补帧欠账。
  - 默认保留 5–120 FPS 与慢启动保护；会话内 **`帧率 ☑ 更多`** 解锁 5–500 FPS（2.00 ms/帧为 1 ms 整数 PTS 时间基留出约 1 ms 余量，配 1 ms 单调 PTS 递增保护与可选局域网变量 `RUSTDESK_FPS_PACER_MODE=direct`）。
  - 客户端 `fps_calculate` 改用微秒精度（`>= 250 ms` / `<= 120` 帧）、按 `min(custom_fps, min_decode_fps) / 60`（钳位 `1..=8`）动态缩放 `queue_burst_slack`、满队 `force_push` `refresh_video` 加 2 秒冷却；相对鼠标升级为串行化 4 ms（250 Hz）带 250 ms 抗时间跳变归中保护；静默 1 Hz 无用 VRAM 轮询日志、保留便携模式 `>= 8 ms` 的 GDI 轮询间隔下限，并补全 Linux DRM `u8::MAX` 显式钳位。

### 2. 可选 Peylor Remote 主题、图标与禁用自动更新（`0012..0014`，`52ce9d8..8376469`）

位于 `0011` 之后（`0014` `8376469` 仅调整 macOS 菜单栏托盘图标，对 Windows 产物无影响，故 Windows `bundle.zip` 仅打包 `0001..0013` 共 13 份补丁）：
- 默认深炭灰（`#141416`/`#1A1A1D`/`#1C1C1F`）+ 淡紫（`#9B7BFF`/`#8B6CE8`）主题与暗色便携启动页，保留浅色/深色/跟随系统切换及工具栏红色关闭按钮。
- 黑白手写体图标（使用 `Pinyon Script` 排版）替换 Windows / macOS / Linux 原蓝图标（`0014` 统一 macOS 菜单栏黑白徽章；主图标 `assets/logo/peylor-logo.{png,ico,svg}` 随包附带，仓库 `assets/logo/` 另存 4 套 SIL OFL-1.1 归档方案）。
- 居中「关于」页保留上游 RustDesk GNU AGPL-3.0 版权署名、2026-12-12 修改日期与协议链接，静态文字图形以纯代码矢量轮廓绘制（零字体文件打包，署名见 [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md)）。
- 在 Rust 与 Flutter 两端禁用上游自动更新检查与低版本升级提示，避免静默或误操作覆盖回原版（保留首次「安装」按钮及底层 `APP_NAME = "RustDesk"` 配置布局；安全更新责任见 [`SECURITY.md`](SECURITY.md)）。

---

## 实测环境与范围声明

| 组件 | 实测型号 | 精确版本 | 驱动日期 | 实测覆盖 |
| :--- | :--- | :--- | :--- | :--- |
| **网络（核心）** | 局域网（LAN） | 局域网直连 | — | 高刷推流、长时稳定性、UAC 与冷重启测试 |
| **网络（个案）** | 跨公网 P2P 直连 | HEVC 硬解（实测延迟约 5 ms） | — | 常规 60 FPS / 动态峰值 120–126 FPS，目标码率 3.75 Mbps（静态 0.08–2 Mbps）；单次直连观察 |
| **操作系统** | Windows 10 Enterprise LTSC 2021 (`21H2`, `x64`) | `Build 19044.1288` (`GraphicsCapture.dll 10.0.19041.488`) | — | `SYSTEM` 服务（`--wgc-helper`）、便携进程内 WGC、UAC（`Winlogon`）、物理冷重启 |
| **NVIDIA 独显** | `NVIDIA GeForce RTX 2080 Ti` (`DEV_1E07`) | 驱动 `621.47` / WDDM `32.0.16.2147` | 2026-11-28 | 局域网 4K 零拷贝 NVENC 稳态 120–121 FPS（NVENC 编码耗时 4.98 ms/帧）；冷重启 LUID 自愈 |
| **AMD 核显** | `AMD Radeon(TM) Graphics` (Ryzen 7 5700G Vega, `DEV_1638`) | WDDM `31.0.21925.1001` | 2026-05-20 | NT 共享句柄 + `VideoProcessorBlt`、冷重启 LUID 轮换、`avcodec_open2` 至 `4K@500` |
| **虚拟显示器** | `GameViewer Virtual Display Adapter` (`ROOT\DISPLAY\0000`) | `15.6.5.199` | 2026-02-28 | SDR `3840x2160` 与 `3440x1440 @144Hz` WGC 采帧，无 ~5 秒 `ACCESS_LOST` |
| **未系统化验证** | 通用公网/跨区/中继/高抖动无线；Intel QSV；其他 NVIDIA/AMD 显卡及驱动；物理 HDR10；Windows 11；V3.3.1 多小时稳定性测试进行中 | — | — | 仅使用公开 API 与非致命回退路径；欢迎提交实测数据 |

---

## 实测验收结果

| 验收维度 | 条件 | 实测结果 |
| :--- | :--- | :--- |
| **4K 零拷贝推流与双文件热切换** | `3840x2160` 局域网，`RTX 2080 Ti` (`621.47`) | 稳态 **120–121 FPS**（NVENC 编码耗时 **4.98 ms/帧**），0 崩溃；10 轮隔离冷启采帧冒烟 10/10 通过（最小/平均/最大周期 `81.3 / 82.6 / 84.2 ms`，句柄 `311 -> 311`） |
| **物理冷重启 LUID 自愈（2026-12-11）** | 单一局域网 Win10 宿主机，零人工删缓存 | 重启后 LUID 轮换（`RTX 2080 Ti` `67754:0 -> 67212:0`，`5700G Vega` `73429:0 -> 72437:0`）；首连自动刷新 `RustDesk_hwcodec.toml` → 恢复 4K 零拷贝 VRAM NVENC，6 秒采样窗口稳态 **120 FPS**（**4.98 ms/帧**），**PCIe TX 4.3–7.0 MB/s**（仅压缩码流；4K@120 未压缩 BGRA 内存回读约 3,980 MB/s），健康巡检 `exit=0`，30 秒窗口 `rustdesk.exe` 净句柄变化 `-16`（无持续增长），Windows 事件日志崩溃 0 |
| **实机 UAC（`Winlogon`）与长时稳定性** | `3840x2160` 零拷贝 NVENC *（V3.3.1 多小时测试进行中）* | 远端可见 UAC 弹窗，关闭后单次切回 4K 零拷贝 NVENC（0 循环、0 崩溃），附 V3.2 50.5 分钟连续运行记录 |
| **双卡 `avcodec_open2` 与 60 帧 RAM 探针** | `h264_nvenc` / `hevc_nvenc` / `h264_amf` / `hevc_amf` 至 `4K@500` | 4 个编码器均成功打开（`err = 0`）；RAM 上传峰值（1080p / 1440p / 4K）：RTX 2080 Ti `hevc_nvenc` **340.7 / 225.1 / 115.6 FPS**；5700G Vega `h264_amf` **240.5 / 159.2 / 74.7 FPS** |
| **Rust 单元测试（`--locked --release`）** | `scrap` + 根 crate | **71 项通过**（`scrap` 15 项 + 1 项需真机显卡的 `#[ignore]` 测试 `vram::repeat_tests`；根 crate 56 项；仅 `0001..0011` 为 **68 项**） |
| **Flutter 测试** | 全量上游 + 新增单测 | **207/207 通过**（197 上游 + 4 `More` FPS + 6 Peylor UI/主题/图标/禁更新；仅 `0001..0011` 为 **201/201**） |
| **ABI、静态运行库与完整性校验** | `librustdesk.dll`、`data/app.so`、`.exe`、`patches/0001..0013` | **345/345** DLL 导出一致、静态 `/MT`（0 动态 CRT）、0 新增 Cargo 依赖、离线校验与二进制字符串审计通过（见 [`SECURITY.md`](SECURITY.md)） |

---

## 常见问题（FAQ）

### 1. 为什么从 120 FPS 降到 60 FPS，任务管理器的「Video Encode」占用没降？

**预期行为。** 硬件编码器预设以 **90 FPS** 为分界切换：`>= 90 FPS` 使用低延迟极速档（NVENC `p1 + ull`），`< 90 FPS`（含 30–60 FPS）重开编码器切回默认高画质档（NVENC `p4`）以提高 4K 文字锐度。

| 目标帧率 | NVML 实测输出 | 生效预设 | NVENC 单帧耗时 | 理论占用（≈ 任务管理器） |
| :--- | ---: | :--- | ---: | :--- |
| **120 FPS**（`>= 90`） | 120 FPS | 低延迟极速档（`p1 + ull`） | 4.98 ms/帧 | 597.6 ms/s（约 59.8%） |
| **60 FPS**（`< 90`） | 60 FPS | 默认高画质档（`p4`） | 9.92–9.98 ms/帧 | 597.0 ms/s（约 59.7%，任务管理器约 59%–60%） |

降到 60 FPS 后输出帧率、客户端解码与发包频率均已减半，空闲出的编码预算投入了 `p4` 压缩画质；画面完全静止后编码暂停，占用与功耗随之回落。

### 2. 测试环境中的 `GameViewer Virtual Display Adapter` 是依赖项吗？

**不是，零依赖。**

- 全部补丁对 `GameViewer`（如 UU 远程附带的虚拟屏驱动）及任何第三方虚拟屏驱动零引用；WGC 仅以 `LOAD_LIBRARY_SEARCH_SYSTEM32` 加载 `C:\Windows\System32` 原生系统库，直接采集任意活跃 `HMONITOR`（异常时回退 DXGI / GDI）。
- 测试机列出该驱动，仅因该机原本已挂有该 4K 144 Hz 虚拟屏（上游 `#17169` 的 ~5 秒 `ACCESS_LOST` 问题复现于此；RustDesk 仅在 0 活跃显示器时才挂载自带 60 Hz `Amyuni` 虚拟屏）。
- **无头主机与虚拟屏说明**：本版本不内置或捆绑任何第三方虚拟显示驱动。有物理显示器时直接使用；无头主机日常 60 Hz 远控直接沿用官方 RustDesk 1.5.4 自带的 `Amyuni` 虚拟屏；如需无头跑 **120 / 144 Hz** 等高刷，可插物理 HDMI/DP 显卡欺骗器，或按需自行安装开源虚拟屏驱动（如 [Virtual-Display-Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver)；在 Windows 10 的 IddCx 1.5 环境下建议选用 [`24.12.24`](https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/tag/24.12.24)）。挂起任意活跃显示器后，本版本会自动接管高刷采帧。
- 除双模式 WGC 外，DXGI `release_frame()` 与多卡枚举修复、冷重启 `AdapterLuid` 自愈、UAC 防循环、单调定速、硬编切换及 250 Hz 相对鼠标均不绑定特定显示器。

### 3. 为什么沿用底层 `APP_NAME`（`"RustDesk"`）并禁用自动更新？为何无预编译 macOS `.dmg`？

- **`APP_NAME` 与禁用自动更新**：沿用 `"RustDesk"` 目录与服务名，热替换可直接继承既有设备 ID、固定密码、通信录与 `hbbs`/`hbbr` 配置，且随时可恢复备份或重装官版。由于共享底层目录，必须在 Rust/Flutter 两端禁用上游自动更新与低版本升级提示以防覆盖补丁（首次「安装」按钮保留）。代价是不会自动收到上游安全更新推送，需自行跟踪上游安全公告与本仓库 [Releases](https://github.com/Peylor/rustdesk/releases)（见 [`SECURITY.md`](SECURITY.md)）。
- **不提供预编译 macOS `.dmg`**：（1）核心修复在 Windows 被控端，官方 macOS 1.5.4 可直接连接本宿主机（协议上限 120 FPS）；（2）未做 Apple Developer ID 公证的 `.dmg` 会触发 Gatekeeper 拦截（需 `xattr -cr`）且每次更新重置 TCC 权限；（3）macOS 被控端（ScreenCaptureKit / VideoToolbox）未做实机验证。源码与跨平台图标（`0014`）保持完整，需要 `> 120 FPS` Mac 主控可按上游步骤自编。

---

## 从官方源码复现构建

> **前置环境**：官方 RustDesk 1.5.4 (`244a2dc`) 未提交生成的 Flutter-Rust 桥接文件（`src/bridge_generated*.rs`、`flutter/lib/generated_bridge.dart`）。构建或运行测试前，按 [`.github/workflows/build-win-wgc-dll.yml`](.github/workflows/build-win-wgc-dll.yml) 配置 `vcpkg`、LLVM/Clang、Rust `1.75` 并运行 `flutter_rust_bridge_codegen`。CI 仅做零改动 `Cargo.lock` 下的编译、单测与 ABI 门禁，不自动打入可选 `hwcodec_v31_high_fps_presets.patch`（Release 预编译包已内嵌）。

```bash
git clone --recursive https://github.com/rustdesk/rustdesk.git
cd rustdesk
git checkout 244a2dc  # 官方 1.5.4 标签
git submodule update --init --recursive

# 1. 纯技术补丁集（0001..0011 — 无品牌/外观改动）
git am /path/to/patches/0001-*.patch /path/to/patches/0002-*.patch /path/to/patches/0003-*.patch \
       /path/to/patches/0004-*.patch /path/to/patches/0005-*.patch /path/to/patches/0006-*.patch \
       /path/to/patches/0007-*.patch /path/to/patches/0008-*.patch /path/to/patches/0009-*.patch \
       /path/to/patches/0010-*.patch /path/to/patches/0011-*.patch

# 2. 可选：Peylor Remote 主题、黑白图标、「关于」页与禁用上游自动更新（0012..0013）
git am /path/to/patches/0012-*.patch /path/to/patches/0013-*.patch
# macOS 自编可另从 feat/wgc-dxgi-fix-1.5.4 cherry-pick 0014 (8376469) 统一菜单栏托盘徽章。

# 3. 源码自编可选（预编译成品已内嵌）：先 `cargo fetch --locked`，再在 $CARGO_HOME/git/checkouts/hwcodec-*/<rev>/
#    应用 hwcodec_v31_high_fps_presets.patch（仅改 cpp/common/util.cpp，保持 Cargo.lock 零改动）。
#    主仓库负责跨 90 FPS 重开硬编，该补丁负责切入 >= 90 FPS 低延迟预设（省略则保持默认预设，其余修复照常生效）。

# 4. 生成桥接文件后运行测试（--features hwcodec,vram 仅限 Windows x64；macOS 自编按上游说明不启用 vram）：
#    scrap：15 项通过（+1 项需真机显卡的 #[ignore] 测试 vram::repeat_tests）
cargo test --locked --release -p scrap --lib --features hwcodec,vram -- dxgi::wgc hwcodec::tests vram::repeat_tests --test-threads=1

#    根 crate：0001..0013 共 56 项通过（仅 0001..0011 为 53 项，末尾 3 个 auto_update 测试属于 0013）
cargo test --locked --release --lib --features hwcodec,vram,flutter -- video_qos static_refresh video_service::tests fps_calculate high_fps_queue_burst_slack check_software_update_clears_update_url is_installed_lower_version_always_disabled auto_update_entrypoints_are_disabled_noops

#    Flutter：0001..0013 共 207/207 通过（仅 0001..0011 为 201/201）
cd flutter && flutter test
```

---

## 环境变量、健康巡检与回退

| 环境变量 | 取值 | 行为 |
| :--- | :--- | :--- |
| `RUSTDESK_WIN_CAPTURE_BACKEND` | `auto` *（默认）* | 优先 WGC（模式 1 进程内或模式 2 `SYSTEM` `--wgc-helper`），异常自动回退 DXGI / GDI 并尝试自愈。 |
| `RUSTDESK_WIN_CAPTURE_BACKEND` | `wgc` | 显式优先 WGC（UAC 安全桌面下回退 DXGI / GDI）。 |
| `RUSTDESK_WIN_CAPTURE_BACKEND` | `dxgi` | 停用 WGC、使用 DXGI 桌面复制（Win10 物理屏无黄框）。 |
| `RUSTDESK_WIN_CAPTURE_BACKEND` | `gdi` | 强制 GDI 采集（诊断 / 应急回退）。 |
| `RUSTDESK_FPS_PACER_MODE` | *未设置（默认）* | 保留上游慢启动爬坡与拥塞保护并配合单调定速。 |
| `RUSTDESK_FPS_PACER_MODE` | `direct` | 可选**仅限局域网**模式：跳过慢启动爬坡，直接按目标自定义帧率定速。 |

```powershell
# 只读健康巡检（在 bundle.zip 解压目录内运行；内置 PowerShell 5.1，零外部依赖）
powershell -ExecutionPolicy Bypass -File .\scripts\check_rustdesk_wgc_health.ps1 `
    -SampleSeconds 30 `
    -ExpectedDllSha256 "c650714406ef86610c5a7eeda5f85dbb59f1ba868524e39300690bcacd5864b3"

# 停用 WGC 切回 DXGI（管理员 PowerShell；重启服务会短暂断联；便携模式彻底退出重开 .exe 即可）
[Environment]::SetEnvironmentVariable("RUSTDESK_WIN_CAPTURE_BACKEND", "dxgi", "Machine")
Restart-Service RustDesk

# 清除环境变量恢复默认 auto（WGC 优先）
[Environment]::SetEnvironmentVariable("RUSTDESK_WIN_CAPTURE_BACKEND", $null, "Machine")
Restart-Service RustDesk
```

退回官方 1.5.4：方案 2 热替换用户在管理员 PowerShell 中执行 `Stop-Service RustDesk`，将 `%ProgramData%\rustdesk-deploy\` 下的 `.bak.<时间戳>` 备份去掉后缀覆盖回安装目录再 `Start-Service RustDesk`；或在本机（勿在当前 RustDesk 远控会话中）备份配置目录后卸载并重装官方 `rustdesk-1.5.4-x86_64.exe`。

---

## 已知限制

1. **`> 120 FPS` 条件**：需双端均为 Peylor Remote（当前仅提供 Windows x64 预编译版，系统化实测环境为双端 Windows 10；官方未打补丁的 1.5.4 服务端忽略 `> 120`），且受限于双方编解码余量、显示器刷新率与网络带宽。
2. **AMD AMF `>= 90 FPS` 已知局限**：在测试机 `Ryzen 7 5700G Vega` 核显（驱动 WDDM `31.0.21925.1001`，2026-05-20）上排查发现，AMD AMF 在 `< 90 FPS` 保持默认预设，但在手动开启 `>= 90 FPS` 切入 `usage=ultralowlatency` 时，该驱动默认启用 `RateControlSkipFrameEnable`，偏低码率或高复杂度画面下可能触发跳帧停顿或文字清晰度下降（其余 AMD 显卡未实测，但同样可能受驱动默认行为影响；NVIDIA 与 Intel 不受影响）。V3.3.1 建议同步拉高码率或使用 `< 90 FPS`，后续版本将通过关闭 `skip_frame` 与调整 AMF 码控处理。
3. **传输协议**：沿用上游 TCP/KCP 保持互通；高丢包跨网云游戏串流应使用 **Sunshine + Moonlight**。
4. **持续验证**：V3.3.1 多小时连续稳定性测试以及未覆盖显卡、物理 HDR10、Windows 11 验证仍在进行中。
5. **Win10 本地黄框**：Win10（19041–19045）无隐藏 WGC 黄色边框的公开 API（由 Windows 本地合成器绘制，仅宿主机本地可见，不包含在 WGC 采集画面中；不使用未公开 DWM Hook），物理屏如需去除可设 `RUSTDESK_WIN_CAPTURE_BACKEND=dxgi`。
6. **未签名构建**：`.exe`、重编 `librustdesk.dll`、`data/app.so` 与更新图标的内嵌程序均未签名（未改动的官方 `flutter_windows.dll` 保留 RustDesk 官方 `Purslane Tech` 签名）；离线核对 SHA256 或源码自编见 [`SECURITY.md`](SECURITY.md)。

---

## 开源协议与署名

- **作者与维护者**：**佩伊洛 ([@Peylor](https://github.com/Peylor))**（开发过程中使用 AI 模型辅助）。
- **GNU AGPL-3.0 §5(a)**：**Peylor远程 (`Peylor Remote`)** 是基于官方 [RustDesk](https://github.com/rustdesk/rustdesk)（`1.5.4`，`244a2dc`）的独立非官方社区版本，修改日期 **2026-12-12**，遵循 **GNU AGPL-3.0** 协议（仓库 [`LICENCE`](LICENCE) / 发布包 `LICENSE`）。
- **商标与品牌边界（GNU AGPL-3.0 §7(e)）**：
  - `RustDesk` 是上游 RustDesk 项目（Purslane Tech Pte. Ltd.）的名称与商标；本项目与上游无隶属或背书关系，文中及文件名提及 `RustDesk` 仅用于说明基线与兼容性。
  - `Peylor`、`Peylor Remote`、`Peylor远程` 名称及对应 Logo / 应用图标（`assets/logo/peylor-logo.*` 与内嵌图标）为维护者 **佩伊洛 ([@Peylor](https://github.com/Peylor))** 区分本社区版本的项目标识。源码与资源文件依 GNU AGPL-3.0 开放许可，但依据 **GNU AGPL-3.0 §7(e)**，该协议不授予商标法意义上的商号、商标或标识使用权；第三方对外分发修改版本（尤其预编译二进制或安装包）应更换名称与图标，或仅应用不含品牌资产的纯技术补丁 `0001..0011`。
- **第三方字体署名（SIL OFL-1.1）**：Logo 图标与「关于」页静态文字图形均使用 **SIL OFL-1.1** 开源字体（`Pinyon Script`、`Zhuque Fangsong` 及 `assets/logo/` 归档方案）排版并转为静态矢量轮廓生成，未打包或修改任何字体软件（`.ttf`/`.otf`）；完整版权声明与 SIL OFL-1.1 原文见 [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md)。
