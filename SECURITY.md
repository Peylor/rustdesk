# 安全与供应链校验政策 / Security & Supply-Chain Verification Policy

*[English version below →](#english)*

本仓库分发 **Peylor远程 (`Peylor Remote`)**，由 **佩伊洛 ([@Peylor](https://github.com/Peylor))** 维护——基于官方 **RustDesk `1.5.4` (`244a2dc`)** 的独立 Windows WGC 零拷贝社区构建（**V3.3.1**，tag `v1.5.4-wgc-v3.3.1`，分支 `feat/wgc-dxgi-fix-1.5.4`，14 个代码提交：纯技术 `0001..0011` `328dff3..e883cac0` + 可选界面/图标/禁更新 `0012..0014` `52ce9d8..8376469`，另有仓库文档与模板提交），遵循 **GNU AGPL-3.0**（修改日期 **2026-12-12**）。

> **实测边界**：实机验证覆盖单一局域网 Windows 10 宿主机（`Win10 Enterprise LTSC 2021 Build 19044.1288`、`RTX 2080 Ti 621.47`、`Ryzen 7 5700G Vega`、`GameViewer 15.6.5.199` SDR——测试机原有虚拟屏，对第三方虚拟屏驱动零引用、零依赖；见 [`README_WGC_FIX_ZH.md`](README_WGC_FIX_ZH.md)）。未覆盖硬件、系统版本或非局域网链路不做保证。

### 1. 发布资产完整性校验（SHA256 与压缩包检查）

部署任何二进制前，均应先离线核对校验和。

#### 核对单个发布文件

与 GitHub Release 页面上的 `RELEASE_ASSETS_SHA256SUMS.txt` 逐一比对本地 SHA256：

```powershell
# PowerShell
Get-FileHash .\rustdesk-1.5.4-x86_64-wgc-fix.exe -Algorithm SHA256
Get-FileHash .\rustdesk-1.5.4-x86_64-wgc-fix-v3.3.1-bundle.zip -Algorithm SHA256
Get-FileHash .\librustdesk.dll -Algorithm SHA256
Get-FileHash .\app.so -Algorithm SHA256
Get-FileHash .\hwcodec_v31_high_fps_presets.patch -Algorithm SHA256
```

#### 核对热替换压缩包（零多余文件严格校验）

解压 `rustdesk-1.5.4-x86_64-wgc-fix-v3.3.1-bundle.zip`（32 项交付物 + `SHA256SUMS.txt` = 33 个纯 ASCII 路径文件）后，运行随包自带的纯 PowerShell 校验脚本：

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\verify_release_bundle.ps1 -BundleDir . -RequireNoExtraFiles
```

`verify_release_bundle.ps1` 强制检查：
- `SHA256SUMS.txt`（UTF-8 无 BOM、纯 LF）内全部文件的小写 SHA256 精确匹配；开启 `-RequireNoExtraFiles` 时禁止任何多余文件或重解析点（符号链接/联接点）。
- `librustdesk.dll` 的 PE32+（`x64`）结构、`>= 345` 命名导出与核心 RustDesk FFI 入口（`rustdesk_core_main_args`、`free_c_args`、`get_rustdesk_app_name`），以及**静态 CRT（`/MT`）**（常规导入表与延迟加载导入表均无动态 `vcruntime`/`msvcp`/`ucrtbase`）。
- 独立 `.exe` 的 PE32+（`x64` GUI）文件头合法性。
- 全部 `patches/*.patch`（`0001..0013` 覆盖全部 Windows 改动；分支 `0014` `8376469` 仅改动 `#[cfg(target_os = "macos")]` 与 `res/mac-tray-*.png`）：UTF-8 无 BOM、纯 LF、合法 `From <40-hex>` mbox 头、本地用户路径扫描，以及可选只读 git patch-id / apply 校验（`-GitRepoPath` 指向干净官方 `1.5.4` / `244a2dc` 检出）。
- 全部 `scripts/*.ps1`（纯 ASCII、纯 LF、0 PowerShell AST 语法错误）与 `*.md`（UTF-8 无 BOM、纯 LF、非空）。

#### 双文件热替换失败即中止校验（`deploy_librustdesk_safe.ps1`）

通过 `scripts/deploy_librustdesk_safe.ps1`（需 64 位 Python >= 3.8）热替换已安装的官方 1.5.4 时：
- **`librustdesk.dll`**：x64 PE32+ 校验、与已装官方 DLL 的 **345/345** 精确 1:1 导出一致、静态 CRT（常规 + 延迟加载）、以及隔离临时目录内的 `LoadLibrary` + `rustdesk.exe --version` 冒烟。
- 可选 **`-NewAppSoPath .\data\app.so`**：校验合法 **ELF64** Dart AOT 快照且其 Dart VM 快照哈希（`ccfc17e3575a1ecc23c0d7bf8ff6f6cc`）与已装 `flutter_windows.dll` 精确匹配；配套 120 秒双文件自动回滚看门狗（服务重启短暂断联，重连后 120 秒内执行终端打印的 `Set-Content` 确认命令，`.bak.<时间戳>` 备份位于 `%ProgramData%\rustdesk-deploy\`）。

#### 发布前独立二进制隐私审计

发布前已在非构建机上对全部二进制、补丁与脚本做 ASCII + UTF-16LE 双编码扫描：
- `librustdesk.dll`、独立 `.exe` 及全部 13 份 Windows 补丁均含 **0** 本地构建机路径或用户名泄露。
- Flutter AOT `data/app.so` 含 **0** 个人/用户名/IP/配置泄露，仅保留 1 条 `flutter build` 生成的中性构建沙箱注册 URI（`.../dart_plugin_registrant.dart`）。

### 2. 二进制签名、自动更新与安全更新说明

- **未签名二进制**：`rustdesk-1.5.4-x86_64-wgc-fix.exe`、重编 `librustdesk.dll`、重编 `data/app.so` 及替换图标的内嵌 `rustdesk.exe` / `desktop_multi_window_plugin.dll` **未做 Authenticode 商业代码签名**，首次运行可能触发 Windows SmartScreen 提示。
- **保留官方已签名运行库**：便携包内未改动的官方 RustDesk 1.5.4 `flutter_windows.dll`（保留原官方 RustDesk `Purslane Tech` 签名）及未改动插件 DLL 均保持原样。
- **零隐藏依赖**：`Cargo.toml` 与 `Cargo.lock` 零改动（**0 新增 Cargo crate**）。新增 Windows 采帧、跨进程通信与高精度定时代码均直接调用系统原生 API，不新增任何第三方依赖；运行时动态加载的系统库限定通过 `LOAD_LIBRARY_SEARCH_SYSTEM32` 从 `C:\Windows\System32` 加载。
- **禁用上游自动更新与安全更新权衡**：
  - 为保持配置兼容，本构建沿用底层 `APP_NAME`（`"RustDesk"`），因此在 Rust 与 Flutter 两端禁用上游自动更新检查与低版本升级提示，避免静默或误操作将补丁覆盖回原版。
  - **权衡**：禁用后**不会自动收到上游 RustDesk 的安全更新推送**（例如 `1.5.5+` 修复的 CVE）。请自行关注 [上游 RustDesk 安全公告](https://github.com/rustdesk/rustdesk/security/advisories) 与本仓库 [GitHub Releases](https://github.com/Peylor/rustdesk/releases)，若遇紧急上游安全修复，随时可用官方最新安装包直接覆盖。

### 3. 从官方源码审计构建

如安全策略禁止运行未签名第三方二进制，可直接基于官方 RustDesk 1.5.4 审计并自行构建*（受 MSVC/Flutter 工具链元数据影响，本地重编产物的 SHA256 不保证逐字节一致）*：

1. 从 `https://github.com/rustdesk/rustdesk` 检出官方标签 `1.5.4`（`244a2dc`）并执行 `git submodule update --init --recursive`。
2. 审阅并应用 11 份纯技术补丁（`patches/0001..0011`，`328dff3..e883cac0`），以及可选的界面/图标/禁更新补丁 `patches/0012..0013`（macOS 自编可选 `feat/wgc-dxgi-fix-1.5.4` 上的 `0014` `8376469`）。
3. 可选执行 `cargo fetch --locked` 后，在 `$CARGO_HOME/git/checkouts/hwcodec-*/<rev>/` 应用 `hwcodec_v31_high_fps_presets.patch`（`cpp/common/util.cpp`）以启用 `>= 90 FPS` 低延迟硬编预设——预编译包已内嵌该补丁；源码构建省略它（包括 `--locked` GitHub Actions CI 构建）不影响其余修复，仅保持默认硬编预设。
4. 按 [`.github/workflows/build-win-wgc-dll.yml`](.github/workflows/build-win-wgc-dll.yml) 配置 `vcpkg`、LLVM/Clang 并生成 Flutter-Rust 桥接，使用 `--locked --release` 与静态 CRT（`/MT`）构建*（`--features hwcodec,vram` 仅限 Windows x64）*，运行 Rust（`0001..0011` 68 项、`0001..0013` 71 项通过，另含 1 项需真机显卡的 `#[ignore]` 测试 `vram::repeat_tests`）与 Flutter（`0001..0011` 201/201、`0001..0013` 207/207）测试，并使用 `bundle.zip` 内的 `scripts/check_rustdesk_wgc_health.ps1` 巡检。

### 4. 安全漏洞负责任披露

- **本 WGC / IPC / 高刷补丁特有漏洞**（例如 `--wgc-helper` 命名管道 ACL/SDDL、NT 句柄复制、权限边界，或 `wgc.rs` / `wgc_ipc.rs` / `deploy_librustdesk_safe.ps1` 崩溃漏洞）：
  - **勿公开提交未修复漏洞利用详情的 Issue**。
  - 请通过本仓库 **Security → Report a vulnerability**（GitHub Security Advisories）私密上报，并附受影响的 Windows 版本、复现步骤与影响评估。
- **RustDesk 核心协议、加密、Flutter UI 框架或 `hbbs`/`hbbr` 服务端漏洞**：
  - 请直接按官方安全政策上报至上游 **[rustdesk/rustdesk](https://github.com/rustdesk/rustdesk/security/policy)**。

---

## English

This repository distributes **Peylor Remote (`Peylor远程`)**, maintained by **佩伊洛 ([@Peylor](https://github.com/Peylor))** — an independent Windows WGC zero-copy community build (**V3.3.1**, tag `v1.5.4-wgc-v3.3.1`, branch `feat/wgc-dxgi-fix-1.5.4`, 14 code commits: pure technical `0001..0011` `328dff3..e883cac0` + optional UI/icon/no-autoupdate `0012..0014` `52ce9d8..8376469`, plus repository docs/templates) based on official **RustDesk 1.5.4 (`244a2dc`)** under **GNU AGPL-3.0** (modified **2026-12-12**).

> **Testing Scope**: Live verification covers a single LAN Windows 10 host (`Win10 Enterprise LTSC 2021 Build 19044.1288`, `RTX 2080 Ti 621.47`, `Ryzen 7 5700G Vega`, `GameViewer 15.6.5.199` SDR — existing virtual display on the test host only; zero code references or dependency on third-party display drivers; see [`README_WGC_FIX.md`](README_WGC_FIX.md)). No warranty is made for untested hardware, OS builds, or non-LAN links.

### 1. Verifying Release Assets (SHA256 & Bundle Checks)

Verify checksums offline before deploying any binary.

#### Verify Individual Release Files

Compare local SHA256 hashes against `RELEASE_ASSETS_SHA256SUMS.txt` on the GitHub Release page:

```powershell
# PowerShell
Get-FileHash .\rustdesk-1.5.4-x86_64-wgc-fix.exe -Algorithm SHA256
Get-FileHash .\rustdesk-1.5.4-x86_64-wgc-fix-v3.3.1-bundle.zip -Algorithm SHA256
Get-FileHash .\librustdesk.dll -Algorithm SHA256
Get-FileHash .\app.so -Algorithm SHA256
Get-FileHash .\hwcodec_v31_high_fps_presets.patch -Algorithm SHA256
```

#### Verify the Drop-In Bundle (Strict Zero-Extra-Files Check)

After extracting `rustdesk-1.5.4-x86_64-wgc-fix-v3.3.1-bundle.zip` (32 deliverables + `SHA256SUMS.txt` = 33 pure-ASCII files), run the bundled PowerShell verifier:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\verify_release_bundle.ps1 -BundleDir . -RequireNoExtraFiles
```

Checks enforced by `verify_release_bundle.ps1`:
- Exact lowercase SHA256 match for every file in `SHA256SUMS.txt` (UTF-8 no-BOM, pure LF) with zero unexpected files or reparse points under `-RequireNoExtraFiles`.
- `librustdesk.dll` PE32+ (`x64`) structure, `>= 345` named exports plus core RustDesk FFI entrypoints (`rustdesk_core_main_args`, `free_c_args`, `get_rustdesk_app_name`), and **static CRT (`/MT`)** with 0 dynamic `vcruntime`/`msvcp`/`ucrtbase` imports (regular + delay-load).
- Standalone `.exe` PE32+ (`x64` GUI) header sanity.
- All `patches/*.patch` files (`0001..0013` covering all Windows-relevant changes; branch commit `0014` `8376469` touches only macOS menu-bar icons under `#[cfg(target_os = "macos")]` and `res/mac-tray-*.png`): UTF-8 no-BOM, pure LF, valid `From <40-hex>` mbox headers, local user path scan, and optional read-only git patch-id / apply check (`-GitRepoPath` pointing to a clean official `1.5.4` / `244a2dc` checkout).
- All `scripts/*.ps1` files (pure ASCII, pure LF, 0 PowerShell AST errors) and `*.md` files (UTF-8 no-BOM, pure LF, non-empty).

#### Fail-Closed Dual-File Deployment Checks (`deploy_librustdesk_safe.ps1`)

When deploying onto an existing official 1.5.4 installation via `scripts/deploy_librustdesk_safe.ps1` (requires 64-bit Python >= 3.8):
- **`librustdesk.dll`**: fail-closed x64 PE32+ check, exact **345/345** 1:1 export parity against the installed official DLL, static CRT (standard + delay-load imports), and isolated staging `LoadLibrary` + `rustdesk.exe --version` smoke execution.
- Optional **`-NewAppSoPath .\data\app.so`**: fail-closed **ELF64** Dart AOT snapshot check matching the Dart VM snapshot hash (`ccfc17e3575a1ecc23c0d7bf8ff6f6cc`) of the installed `flutter_windows.dll`, backed by a 120-second dual-file auto-rollback watchdog (brief disconnect during service restart; reconnect and run the printed `Set-Content` confirmation within 120s; `.bak.<timestamp>` backups live in `%ProgramData%\rustdesk-deploy\`).

#### Pre-Release Independent Binary Privacy Audit

Off-host ASCII + UTF-16LE scan across all release binaries, patches, and scripts:
- `librustdesk.dll`, standalone `.exe`, and all 13 Windows-release patches contain **0** local build-machine or user path leaks.
- Flutter AOT `data/app.so` contains **0** personal/username/IP/config leaks and 1 neutral build-sandbox Flutter registrant URI (`.../dart_plugin_registrant.dart`) emitted by `flutter build`.

### 2. Binary Signing, Auto-Update & Security Update Policy

- **Unsigned binaries**: `rustdesk-1.5.4-x86_64-wgc-fix.exe`, rebuilt `librustdesk.dll`, rebuilt `data/app.so`, and icon-updated inner `rustdesk.exe` / `desktop_multi_window_plugin.dll` are **not Authenticode-signed**. Windows SmartScreen may warn on first run.
- **Official signed runtime preserved**: Embedded official RustDesk 1.5.4 `flutter_windows.dll` (retaining its official RustDesk `Purslane Tech` signature) and unmodified plugin DLLs remain untouched.
- **Zero hidden dependencies**: `Cargo.toml` and `Cargo.lock` are unmodified (**0 new Cargo crates**). Added Windows capture, helper-bridge, and high-resolution timer code calls native Windows system APIs directly without adding new third-party crates, with runtime-loaded system DLLs restricted to `C:\Windows\System32` via `LOAD_LIBRARY_SEARCH_SYSTEM32`.
- **Disabled upstream auto-update & security update trade-off**:
  - Keeping the underlying `APP_NAME` (`"RustDesk"`) preserves config compatibility, so upstream auto-update checks and lower-version upgrade prompts are disabled across Rust & Flutter to prevent silent or accidental overwrites back to unpatched upstream.
  - **Trade-off**: You will not receive automatic security update notifications from upstream RustDesk (e.g., CVEs fixed in `1.5.5+`). Track [upstream RustDesk security advisories](https://github.com/rustdesk/rustdesk/security/advisories) and this fork's [GitHub Releases](https://github.com/Peylor/rustdesk/releases), and overwrite with the latest official installer anytime an upstream fix takes priority.

### 3. Building Equivalent Binaries from Source

Where security policy disallows unsigned third-party binaries, audit and build directly from official RustDesk 1.5.4 *(MSVC/Flutter builds are not guaranteed bit-for-bit identical in SHA256 due to toolchain metadata)*:

1. Check out official upstream tag `1.5.4` (`244a2dc`) from `https://github.com/rustdesk/rustdesk` and run `git submodule update --init --recursive`.
2. Inspect and apply pure technical patches `patches/0001..0011` (`328dff3..e883cac0`), plus optional UI/icon/no-autoupdate patches `patches/0012..0013` (and optional macOS tray commit `0014` `8376469` on `feat/wgc-dxgi-fix-1.5.4`).
3. Optionally run `cargo fetch --locked` and apply `hwcodec_v31_high_fps_presets.patch` (`cpp/common/util.cpp` in `$CARGO_HOME/git/checkouts/hwcodec-*/<rev>/`) for `>= 90 FPS` fast hardware encoder presets — already included in prebuilt binaries; omitting it in source builds (including the `--locked` GitHub Actions CI build) leaves all other fixes intact while keeping default encoder presets.
4. Set up `vcpkg`, LLVM/Clang, and generate the Flutter-Rust bridge per [`.github/workflows/build-win-wgc-dll.yml`](.github/workflows/build-win-wgc-dll.yml), build with `--locked --release` and static CRT (`/MT`) *(note: `--features hwcodec,vram` is Windows x64 only)*, run the Rust (68 passed on `0001..0011`, 71 passed with `0012..0013`, plus 1 GPU-only `#[ignore]` in `vram::repeat_tests`) and Flutter (201/201 on `0001..0011`, 207/207 with `0012..0013`) test suites, and validate with `scripts/check_rustdesk_wgc_health.ps1` (from `bundle.zip`).

### 4. Reporting Security Vulnerabilities

- **Issues specific to this WGC / IPC / high-FPS patchset** (e.g., `--wgc-helper` Named Pipe ACL/SDDL, NT handle duplication, privilege boundaries, or crash bugs in `wgc.rs` / `wgc_ipc.rs` / `deploy_librustdesk_safe.ps1`):
  - **Do not open a public issue** with an unpatched exploit.
  - Report privately via **GitHub Security Advisories** (**Security** tab → **Report a vulnerability**) in this repository.
  - Include Windows build, reproduction steps, and impact assessment.
- **Issues in core RustDesk protocol, encryption, Flutter UI framework, or `hbbs`/`hbbr` servers**:
  - Report directly to upstream **[rustdesk/rustdesk](https://github.com/rustdesk/rustdesk/security/policy)** per their security policy.
