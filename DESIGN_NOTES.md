# Design Notes & Trade-offs / 设计说明与技术取舍

- **作者 / 维护者**：佩伊洛 ([@Peylor](https://github.com/Peylor))（开发过程中使用 AI 模型辅助）
- **基线**：Peylor Remote (`Peylor远程`) — 基于官方 [RustDesk](https://github.com/rustdesk/rustdesk) `1.5.4` (`244a2dc`) · 修改日期 **2026-12-12** · 分支 `feat/wgc-dxgi-fix-1.5.4`（14 个代码提交 `0001..0014`，另有仓库文档与模板提交）· **GNU AGPL-3.0**

本文记录本分支的核心约束与工程取舍：为什么改、为什么不改，供补丁审阅与复用参考。

---

## 1. 三条硬约束（先界定不做什么）

1. **不动传输协议，保持官方 1.5.4 互通**
   - 沿用上游 TCP/KCP，不改为 UDP+FEC，不动共享的 `hbb_common` 协议定义，与官方多端客户端和自建 `hbbs`/`hbbr` 在 5–120 FPS 直接兼容（`> 120 FPS` 需双端均为本版本）。
   - 理由：高丢包跨网云游戏已有成熟的 **Sunshine + Moonlight**，在 RustDesk 内另造一套不兼容协议得不偿失。本分支只解决 **Windows `SYSTEM` 无人值守服务采帧（物理屏与虚拟屏均适用）+ 局域网高刷**。
2. **`Cargo.toml` / `Cargo.lock` 零改动（0 新增外部依赖）**
   - WGC、D3D11、NT 共享句柄、高精度可等待定时器和命名管道 IPC 全部直接调标准 Win32 / WinRT 系统 API。
   - 理由：零新增第三方 crate 审计成本，基于官方 1.5.4 源码打 `0001..0011` 即可直接 `--locked --release` 复现，也便于上游摘取。
3. **`librustdesk.dll` 保持 345/345 导出一致 + 静态 `/MT` CRT**
   - 保证官方 1.5.4 安装环境可做原子热替换与自动回滚，且核心 DLL 不强依赖外部 VC++ 运行库。

---

## 2. 提交拆分：`0001..0011`（纯技术）vs `0012..0014`（可选外观与禁更新）

底层修复与界面/品牌改动混在一起会直接破坏补丁可审阅性，因此按提交顺序硬拆：

- **`0001..0011`（`328dff3..e883cac0`）**：纯技术修复与 CI，不含任何 Peylor 名称、图标或配色。需要完整官方原版外观（含系统托盘图标）时，仅应用 `0001..0011` 源码构建；预编译单换 `librustdesk.dll` 仅保留官方 Flutter 主界面（托盘图标与禁用自动更新随 DLL 生效）。
- **`0012..0014`（`52ce9d8..8376469`）**：可选炭黑-薰衣草主题、黑白手写体图标（使用 `Pinyon Script` 排版）、「关于」页整理与禁用上游自动更新（`0014` 仅调整 macOS 菜单栏托盘徽章，不影响 Windows 产物）。
  - **独立构建命名原因（GNU AGPL-3.0 §7(e)）**：对外分发已修改、未签名且禁用上游自动更新的预编译包时，不应继续使用官方 `RustDesk` 商标或默认图标以免误导用户与增加上游排查负担，因此使用 `Peylor Remote` 作为区分标识；纯技术补丁（`0001..0011`）不含任何品牌改动。
  - **保留浅/深色切换与红色关闭按钮**：不牺牲原有交互习惯与关闭按钮辨识度。
  - **「关于」页零字体打包**：静态文字图形以纯代码矢量轮廓（`Path`）绘制，不打包 `.ttf`/`.otf` 二进制；保留 GNU AGPL-3.0 §5(a)/(d) 声明，SIL OFL-1.1 署名与协议原文归档于 `THIRD_PARTY_LICENSES.md`。
  - **沿用底层 `APP_NAME`（`"RustDesk"`）并禁用上游自动更新**：更换底层服务名和配置目录会破坏既有设备 ID、固定密码、通信录与自建服务器配置；沿用原布局可直接继承既有配置并随时退回官方 1.5.4（卸载切换前需备份，官方卸载在同步失败时可能吊销本地信任设备）。共享目录前提下，禁用自动更新与低版本升级提示用于防止后台更新或误操作覆盖补丁（保留首次「安装」按钮；安全更新需自行关注上游公告，见 `SECURITY.md`）。
  - **不发预编译 macOS `.dmg`**：核心修复在 Windows 被控端，官方 macOS 1.5.4 可直接连接（协议上限 120 FPS）；未公证 `.dmg` 会触发 Gatekeeper 拦截并在每次更新后重置 TCC 权限，且 macOS 被控端未做实机验证。源码与跨平台图标保持完整，需要 `> 120 FPS` Mac 主控可自行编译。

---

## 3. 核心技术取舍

### 3.1 虚拟屏与 `SYSTEM` 服务：双模式 WGC + 共享显存 NT 句柄（`0x802`）

<p align="center">
  <img src="assets/screenshots/wgc-zerocopy-arch-zh.svg" alt="Windows SYSTEM 服务 WGC 零拷贝显存直通架构" width="920" />
</p>

- **问题**：在测试机虚拟屏（`GameViewer Virtual Display Adapter 15.6.5.199`）上，DXGI Desktop Duplication 每 ~5 秒返回 `DXGI_ERROR_ACCESS_LOST`，重建伴随 `rustdesk.exe` / `dwm.exe` 约 2:1 句柄增长；同时 WGC 无法直接在 `NT AUTHORITY\SYSTEM` 会话中创建采集器。
- **双模式而非一刀切**：交互会话/便携模式直接走进程内 WGC，避免多余跨进程开销；`SYSTEM` 服务跳过在该上下文中不可用的进程内 WGC，拉起用户会话 `--wgc-helper` 跨进程采集。全部 WGC 代码仅通过 `LOAD_LIBRARY_SEARCH_SYSTEM32` 加载 Windows 原生系统库，直接绑定 `HMONITOR`，对物理屏、`Amyuni` 或第三方虚拟屏均零引用、零依赖（测试机出现 `GameViewer` 仅因开机已有该活跃高刷虚拟屏，RustDesk 仅在 0 显示器时挂载自带 60 Hz 虚拟屏），同时修复上游 DXGI `release_frame()` 顺序与多卡空适配器枚举。
- **避免 CPU 内存回读**：`3840x2160 @120Hz` 未压缩 BGRA 走内存回读需约 3,980 MB/s PCIe 带宽；改用 `--wgc-helper` + D3D11 共享显存 NT 句柄（`D3D11_RESOURCE_MISC_SHARED | D3D11_RESOURCE_MISC_SHARED_NTHANDLE`，`0x802`），消费端直接将共享纹理送入 D3D11 `VideoProcessorBlt` → 硬编，省去二次 `CopyResource`，全程留在显存内，实测 PCIe TX 仅 **4.3–7.0 MB/s**（仅压缩码流）；旧驱动不支持时自动退回 KMT / DXGI / GDI。
- **跨进程句柄、权限边界与防雪崩**：
  - 增加同步 `CMD_HANDLES_OPENED` 握手，消费端 `OpenSharedResource1` 成功后**双端立即 `CloseHandle`**，避免异步清理导致句柄堆积。
  - 命名管道启用 `PIPE_REJECT_REMOTE_CLIENTS`、用户 SID SDDL 与 PID 校验，`--wgc-helper` 绑定 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，主服务退出时自动回收子进程。
  - 启动前预检 `CaptureService_*` 是否处于 `SERVICE_STOP_PENDING`，异常时按屏指数退避（30/60/120/300s），避免服务抖动时无限拉起子进程；GPU 围栏超时设为 1000 ms（超过 4 ms 自动 flush 命令缓冲，低于 Windows 2 秒 TDR）。
- **不隐藏 Win10 黄色采集边框**：Win10（19041–19045）无隐藏黄框的公开 API；未公开 DWM Hook 易在系统更新后崩溃或触发杀软拦截。黄框由本地合成器绘制、不包含在 WGC 输出帧中，物理屏如需关闭可设 `RUSTDESK_WIN_CAPTURE_BACKEND=dxgi`。

### 3.2 单调定速与 500 FPS 上限设计

- **问题**：上游逐帧 `#[tokio::main]`、Windows 默认 15.6 ms 定时器粒度与相对补睡 `sleep(spf - elapsed)` 在 30–60 FPS（16.7–33.3 ms/帧）下偏差极小（+0.42 ms 唤醒过冲在 30 FPS 仅约 0.3 FPS），但在 120–500 FPS（2.0–8.3 ms/帧）下固定过冲占比被放大，实测 120 FPS 被拖至约 114–115 FPS（理论约 114.3 FPS）。
- **单调截止时钟 + 阻塞重锚**：改为 `Condvar` + Windows 高精度可等待定时器 + `next_deadline += spf` 消除亚毫秒过冲；编码或网络阻塞超时时**立刻重锚到 `now`**，防止定速器累积补帧欠账。
- **为何作为上限限速器且卡在 500 FPS**：
  - 编码主要由独立硬件单元（NVENC / AMF / QSV）承担，但 240–500 FPS 或 4K 下 D3D11 色彩转换、显存带宽与网络发送仍受显卡和 CPU 制约，实际帧率由硬件与链路决定。
  - RustDesk 协议与 `hwcodec` 采用 1 ms 整数 PTS 时间基（`1/1000 s`）。在不改 1.5.4 协议的前提下，500 FPS（2.00 ms/帧）为 1 ms 时间基留出约 1 ms 余量，配合 1 ms 单调 PTS 递增保护，可在常规亚毫秒调度抖动下保持 PTS 严格递增而不长期超前墙钟。
- **为何放进会话内弹窗而非全局默认设置**：改全局默认帧率上限需动共享子模块 `hbb_common`，破坏协议零改动约束；放在会话内画质自定义（与 `码率 ☑ 更多` 对称）直接写入单设备 `PeerConfig` 整数，既不改变默认 5–120 FPS 与慢启动，也不碰 `hbb_common`。

### 3.3 边缘问题修复记录（`0005`–`0007`、`0009`–`0011`）

- **冷重启 `AdapterLuid` 轮换（`0005`、`0010`）**：Windows 重启会分配新的临时 LUID，但静态 GPU 签名哈希不变，导致旧 VRAM 缓存静默失效掉回 `HWRAM`。加入启动时与实时 `Display::all()` LUID 比对、原子并发锁（`CHECK_IN_PROGRESS`）、畸形 JSON 拒收及 `H264|H265` 精准触发条件，重启首连即恢复零拷贝。
- **Win10 模块卸载竞态与 UAC 循环（`0007`）**：激活 WGC 后以 `GetModuleHandleExW(FROM_ADDRESS | PIN)` 钉住 `GraphicsCapture.dll` 防回调前卸载崩溃；在 `video_service::run()` 入口对齐输入桌面，并将清除 `fallback_gdi` 延后至收到首个非 GDI 帧后执行（`try_gdi > 0 && !c.is_gdi()`），阻断 UAC 弹窗下的 `DXGI -> VRAM -> GDI -> SWITCH` 循环。
- **大跨度调帧重开硬编（`0006`、`0010` + 外部 `hwcodec` 补丁）**：FFmpeg NVENC/AMF 运行期忽略 `c_->framerate` 修改，直接从 120 拉到 300/500 FPS 会导致 CBR VBV 失配。改为有效帧率（`30..=500`）跨越 90 FPS 或变化 `>= 2.0x` 时重开编码器，忽略 `<= 30 FPS` 拥塞降帧与小幅抖动。为保持 `Cargo.lock` 零改动、不额外 fork 依赖仓库，预设切换解耦为两层：主仓库 `video_service.rs` 负责跨 90 FPS 触发重开，外部 `hwcodec/cpp/common/util.cpp` 补丁（`hwcodec_v31_high_fps_presets.patch`，预编译包已内嵌，源码自编省略时仅保持默认预设、不影响其余修复）负责切入 `>= 90 FPS` 低延迟预设。该机制已在 `RTX 2080 Ti`（4K `hevc_nvenc`）通过 NVML 验证：120 FPS（`p1 + ull`）单帧 4.98 ms（约 59.8%），热切回 60 FPS（默认 `p4`）单帧 9.92–9.98 ms（约 59.7%，任务管理器约 59%–60%），帧率与客户端解码开销减半，空闲出的编码预算转为更高压缩画质。
- **高刷副作用收口（`0005`、`0009`–`0011`）**：将 `MAX_FPS` 提至 500 后同步处理五处副作用——① `portable_service.rs` 显式保留 `>= 8 ms`（~120 FPS）下限，防止便携共享内存 GDI 轮询空转（`0011`）；② 客户端 `fps_calculate` 改用微秒精度与 `>= 250 ms` 平均窗、动态放宽 `queue_burst_slack` 并给满队重刷加 2 秒冷却（`0009`–`0011`）；③ 相对鼠标从 16 ms 提至串行化 4 ms（250 Hz）并防归中双跳（`0009`–`0010`）；④ 静默 1 Hz VRAM 轮询日志（改 `log::trace!`，`0011`）；⑤ `CapturerGDI` 改用负高度 `biHeight` 消除每帧 CPU 上下翻转拷贝（`0005`）。

---

## 4. 验证边界与反馈

1. **实机配置**：留痕的推流、长时稳定性、UAC 与冷重启测试均在单一局域网 Windows 10 宿主机（`RTX 2080 Ti 621.47` + `Ryzen 7 5700G Vega` + `GameViewer 15.6.5.199` SDR）完成，另含一次跨公网 P2P 直连实测（HEVC 硬解，实测延迟约 5 ms）；其他显卡与驱动、物理 HDR10、Windows 11 及通用公网未做系统化多环境测试。
2. **发布前复核**：构建与实测完成后，已独立完成干净补丁重放校验、SHA256 核对与二进制字符串扫描（见 `SECURITY.md`；仅提供 Windows x64 预编译包）。
3. **硬件反馈**：其他显卡、驱动或 Windows 11 的实测数据与日志请提交至 [Issues](https://github.com/Peylor/rustdesk/issues)。
