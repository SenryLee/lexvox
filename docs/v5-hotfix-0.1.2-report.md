# LexVox v0.1.2 热键与权限缺陷根因排查与修复报告

- 日期：2026-12-30
- 分支：`feat/v0-scaffold`（仅本地提交，未 push）
- 版本：**`0.1.2`**（由根 `Cargo.toml` `[workspace.package]` 驱动，保留 `0.1.1` 与 `0.1.0` 产物作对照）
- 环境：macOS 27.3（Build `26C62`，Apple M1 Pro `arm64`），Rust 1.95.0（`--release`）

**结论先行：负责人真机反馈「按 Fn 无反应、麦克风权限未打开」并非单一「权限没开」，而是四项重叠根因（A、B、C、D）共同导致，其中包含一处致命代码缺陷（`CFRunLoopRunInMode` 误传伪模式 `kCFRunLoopCommonModes`，即使权限全开也会导致事件分发恒为 0）。** 本次 `v0.1.2` 已全部修复并重构权限请求、热键加固、麦克风电平表与 1 分钟诊断区，全工作区 **`cargo test --workspace` 80 项全绿（新增 9 项）**、`clippy -D warnings` 零警告、`x86_64-pc-windows-msvc` 交叉检查零警告、「待推出」检索零命中，并在 `dist/LexVox.app` 上完成 Finder 启动（`open -n`）、`tccutil` 定向重置触发真实麦克风授权回调、真实 CoreAudio 麦克风电平采集与合成 Fn 链路自测；真实物理 Fn 键与真人语音最后一跳留待负责人按 §6 复验脚本 1 分钟确认。

---

## 1. 逐项根因排查结论（A–E）

| 假设 | 结论 | 核心证据（代码行 / 本机命令 / 实机日志） |
|---|---|---|
| **A. 麦克风权限从未被应用主动请求** | **成立** | 1. 全仓检索 `requestAccessForMediaType\|CGRequestListenEventAccess\|AXIsProcessTrustedWithOptions` 返回 `ZERO_MATCHES`；`crates/lexvox-audio/src/mic.rs` 仅有 `authorizationStatusForMediaType:` 轮询，从未调用 `requestAccessForMediaType:completionHandler:`。<br>2. V4 为防未授权阻塞启动，在 `main.rs` 跳过 `NotDetermined` 态设备枚举；而 `CpalMicSource::start()` 仅在触发键成功进入录音时才会被调用。结果应用启动后从未弹出系统麦克风授权框，也未在系统设置中激活授权入口。 |
| **B. 输入监控 / 辅助功能权限双缺失 + 静默失效** | **成立** | 1. `CGEventTapCreate(..., kCGEventTapOptionListenOnly, ...)` 监听全局热键需要 macOS **输入监控（`Privacy_ListenEvent`，`CGPreflightListenEventAccess`/`CGRequestListenEventAccess`）**，`CGEventPost` 上屏需要 **辅助功能（`Privacy_Accessibility`，`AXIsProcessTrusted`/`AXIsProcessTrustedWithOptions`）**；0.1.1 代码既未查询输入监控，也未调用两者的官方提示 API。<br>2. 实机取证负责人 08:45 启动的存活 `v0.1.1` 进程（`PID 34030`，`sample 34030`）：线程列表中**完全没有 `lexvox-macos-hotkey` 线程**（创建失败后直接退出），`~/Library/Application Support/LexVox/logs/lexvox.log` 零条热键报错，悬浮窗仍显示正常「待机」，设置页「通用」无输入监控项且点击「刷新权限状态」也不会重试建立 `CGEventTap`。此外 `event_tap_callback` 收到系统禁用事件时仅调用 `CGEventTapEnable` 但不检查 `CGEventTapIsEnabled` 也不上报状态。 |
| **C. Fn 键本体事件路径致命缺陷** | **成立（致命代码 Bug）** | 1. **RunLoop 伪模式致命 Bug**：`crates/lexvox-hotkey/src/macos.rs:300` 调用 `CFRunLoopRunInMode(kCFRunLoopCommonModes, 0.1, false)`。本机 Swift 实测证实向 `CFRunLoopRunInMode` 传入伪模式 `kCFRunLoopCommonModes` 触发 CoreFoundation 报错 `invalid mode 'kCFRunLoopCommonModes' provided to CFRunLoopRunSpecific`，在 `0.001 s` 立即返回 `ret=1 (kCFRunLoopRunFinished)` 且 **`fired=0`（零事件分发）**；改为 `kCFRunLoopDefaultMode` 后实测 `ret=3, elapsed=0.102 s, fired=5`。该 Bug 会导致**即便三项权限全开，按 Fn 依然零反应**。<br>2. **FnLock 反转不兼容**：原解码硬编码 `fn_now = (flags & SecondaryFn) != 0` 且仅认 keycode 63，未兼容 FnLock 开启后静息位为 1 的反转语义及 Globe 键码 179。<br>3. **时钟源偏差**：`HotkeyController::started_at` 与 `PipelineRuntime::epoch` 各自 `Instant::now()`，存在单调时钟偏移；状态机 `TriggerStateMachine` 本身经审查与单测确认无卡死路径。 |
| **D. 应用身份、TCC 归属与 ad-hoc 签名漂移** | **成立** | 1. 终端/Orca 进程直接跑 Swift/二进制探测返回 `AVCaptureDevice(.audio) = 3 (Authorized)`、`AX = false`、`ListenEvent = false`，而 `open -n dist/LexVox.app` 启动后（`PPID=1`，responsible pid = `com.lexvox.app`）实测 `mic = NotDetermined`，证实终端直跑会继承父进程 TCC 归属污染测试结论。<br>2. `codesign -dvvv` 对比：`Identifier=com.lexvox.app` 稳定，但 `/Applications/LexVox.app`（残留旧版 `0.1.0`）`CDHash=5f4c42d5...`、`dist/LexVox.app`（`0.1.1`）`CDHash=090c47e6...`、`dist/LexVox.app`（`0.1.2`）`CDHash=74453ed4...`，全部为 `Signature=adhoc`、`TeamIdentifier=not set`。每次重打包 CDHash 变化会导致 macOS TCC 对旧签名的辅助功能/输入监控授权静默失效，且 `/Applications` 残留旧版会造成系统设置条目混淆。 |
| **E. 关窗即退 / 进程存活** | **排除（非无反应主因，已补齐托盘前置短板）** | 实机 `ps -p 34030` 与 `CGWindowListCopyWindowInfo` 证实 `v0.1.1` 进程持续存活（`PPID=1`），设置窗为独立子 viewport，关闭设置窗仅置 `settings_open = false`，悬浮窗、托盘与后台线程保持存活；另顺手修复了从托盘点「设置… / 权限与诊断…」时未调用 `NSApp.activateIgnoringOtherApps:` 导致后台窗口不前置的问题。 |

---

## 2. 本次修复清单（v0.1.2）

1. **三项权限请求、实时复检与官方深链接接真**：
   - `lexvox-audio`：新增 `request_microphone_permission_blocking()`，基于 Clang 静态 `_NSConcreteGlobalBlock` 调用官方 `+[AVCaptureDevice requestAccessForMediaType:@"soun" completionHandler:]`；`CpalMicSource::start()` 对 `NotDetermined` 显式返回 `AudioError::PermissionDenied`，杜绝静音全零吞错。
   - `lexvox-hotkey` / `lexvox-inject`：新增 `platform_input_monitoring_trusted()`（`CGPreflightListenEventAccess`）、`request_input_monitoring_permission()`（`CGRequestListenEventAccess`）与 `request_accessibility_permission()`（`AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})`）。
   - `lexvox-app`：正常交互启动时自动检测三项权限，未授权项调用对应官方系统提示路径并记入 `lexvox.log`；切回应用窗口或权限缺失态每 2 秒自动复检，获得麦克风权限后自动枚举设备，获得输入监控/辅助功能权限后自动重连热键 `CGEventTap`；补齐并核对 macOS 27.3 `SecurityPrivacyExtension` 三条深链接（`Privacy_Microphone`、`Privacy_ListenEvent`、`Privacy_Accessibility`）。
   - 悬浮窗与托盘：缺权限或热键未就绪时，悬浮窗显式呈现告警徽标与「打开系统设置 / 诊断」快捷按钮，托盘菜单顶部动态显示实时状态并提供「权限与诊断…」直达入口（附 `NSApp.activateIgnoringOtherApps:` 前置激活）。
2. **热键链路加固与合成 Fn 自测**：
   - 修复 `CFRunLoopRunInMode` 改传 `kCFRunLoopDefaultMode`，并周期性检测 `CGEventTapIsEnabled`、在被超时/用户输入禁用时自动重启用并计数上报。
   - 实测发现 macOS 27.3 下即便 `CGPreflightListenEventAccess() == false`，`CGEventTapCreate(..., ListenOnly)` 仍可能返回受限非空句柄；新增 `HotkeyDiagnostics::permission_granted` 与 `is_effectively_active()`，绝不将受限句柄误报为「已就绪」。
   - 新增跨平台可单测的 `MacKeyDecoder`：支持 `keycode 63 (Fn)` 与 `179 (Globe)`、自动适应 FnLock 反转态、过滤方向键附带 `SecondaryFn`、不卡键；统一 `PipelineRuntime` 与 `HotkeyController::started_at()` 单调时钟源。
   - 新增应用内合成 Fn `FlagsChanged` 自测（`HotkeyController::run_synthetic_fn_self_test`）：有权限时实测 `CGEventPost` 到自家 `CGEventTap` 的 OS 回环，无权限时诚实跳过并说明原因，同时将合成 `FlagsChanged(kc=63)` 经同款 `MacKeyDecoder` 注入真实热键通道驱动状态机与录音启动。
3. **麦克风链路分类与实时电平表**：
   - `lexvox-audio` 新增 `MicHealthStatus` / `classify_mic_health()`（UI 显式区分：无权限 / 无可用设备 / 设备启动失败 / 设备就绪）、`rms_to_dbfs()` 与 `MicLevelMonitor`。
   - 设置页「聆听」新增**麦克风链路状态**行与**实时输入电平表**（可一键开始/停止测音，展示 dBFS / RMS / Peak / 帧数及全零静音告警，开始听写时自动让出麦克风）。
4. **1 分钟集中诊断面板**：
   - 置于设置页「高级」顶部且托盘「权限与诊断…」一键直达：集中展示三项权限实时态、`CGEventTap` 状态与禁用/重启用计数、当前触发键/模式/FnLock 状态、最近一次触发键事件时间与解码结果（脱敏，绝不记录普通打字与录音内容）、麦克风健康态与电平、应用版本/Bundle ID/路径与 ad-hoc 签名重授权提示，支持「复制诊断摘要」与「导出脱敏诊断日志」。

---

## 3. 质量门禁与测试汇总（80 项全绿，新增 9 项）

| 检查项 | 命令 | 结果 |
|---|---|---|
| 全量测试 | `cargo test --workspace` | **80 passed, 0 failed, 0 ignored**（较 `0.1.1` 的 71 项新增 **9 项**：`lexvox-audio` +2、`lexvox-hotkey` +3、`lexvox-core` +2、`lexvox-app` +2） |
| Clippy | `cargo clippy --workspace --all-targets -- -D warnings` | **0 警告通过** |
| Windows 交叉检查 | `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc` | **0 警告通过**（仅编译期检查，不声称 Windows 可用） |
| 待推出占位检索 | `grep -rnEi '即将推出\|敬请期待\|coming[ _-]?soon\|placeholder\|upcoming\|待接入\|后续版本\|规划中\|规划默认' crates/lexvox-app/src/` | **`ZERO_MATCHES`** |

新增 9 项测试清单：
- `lexvox-audio`（4 → 6）：`mic_health_distinguishes_permission_no_device_stream_error_and_ready`、`rms_to_dbfs_maps_silence_and_full_scale_accurately`
- `lexvox-hotkey`（5 → 8）：`mac_key_decoder_handles_normal_fn_fnlock_inverted_and_ignores_arrow_secondary_fn`、`synthetic_fn_self_test_dispatches_decoded_events_into_controller_channel`、`hotkey_diagnostics_never_reports_active_without_listen_permission`
- `lexvox-core`（14 → 16）：`synthetic_fn_self_test_drives_decoder_state_machine_and_starts_audio_source`、`synthetic_fn_surfaces_explicit_error_when_mic_permission_denied`
- `lexvox-app`（11 → 13）：`floating_permission_warning_prioritizes_mic_then_hotkey_tap_then_accessibility`、`macos_system_settings_deep_links_match_verified_privacy_anchors`

---

## 4. 打包产物对照（保留 0.1.1 与 0.1.0）

| 版本 | 完整路径 | 精确字节数 | 签名说明 |
|---|---|---:|---|
| **v0.1.2（新）** | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox.app` | 目录（52 MB） | ad-hoc 深度签名校验通过（`CDHash=74453ed4...`，未 Developer ID 公证） |
| **v0.1.2（新）** | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.2-macos-arm64.dmg` | `49,588,155` | 含内置 `tinyasr-zh` 4 文件（复制前后 SHA-256 一致） |
| **v0.1.2（新）** | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.2-macos-arm64.zip` | `48,124,178` | 同上 |
| v0.1.1（旧·保留） | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.1-macos-arm64.dmg` | `49,523,210` | 完整保留作对照 |
| v0.1.1（旧·保留） | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.1-macos-arm64.zip` | `48,060,817` | 完整保留作对照 |
| v0.1.0（旧·保留） | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.0-macos-arm64.dmg` | `3,490,900` | 完整保留作对照 |
| v0.1.0（旧·保留） | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.0-macos-arm64.zip` | `2,910,523` | 完整保留作对照 |

---

## 5. 本机打包应用实测边界与实录

1. **Finder 方式启动与权限弹窗实测**：
   - 先执行 `tccutil reset Microphone com.lexvox.app`（严格限定 `com.lexvox.app`，不影响其他任何应用），随后执行 `open -n dist/LexVox.app --args --data-dir <tmp> --tab advanced`（`PID 39707`, `PPID 1`, responsible pid = `com.lexvox.app`）。
   - `lexvox.log` 实录：启动测得 `mic=NotDetermined`，立即在后台调用 `AVCaptureDevice.requestAccessForMediaType:`，同时调用 `CGRequestListenEventAccess` 与 `AXIsProcessTrustedWithOptions(Prompt=true)`；3.3 秒后收到系统回调 `麦克风授权回调结果：Authorized`。悬浮窗自动展开至 `468×128` 显式提示缺权限。
   - **重要边界**：本机未人工点击授予 `com.lexvox.app` 的输入监控与辅助功能（保留给负责人按 §6 授权），因此 `CGPreflightListenEventAccess=false`、`AXIsProcessTrusted=false`，且应用在诊断区如实标注 `缺输入监控权限（受限句柄）`。
2. **关设置窗进程/托盘/热键线程存活实测**：
   - `open -n dist/LexVox.app --args --data-dir <tmp> --no-settings --no-permission-prompt`（`PID 40727` / `40821`，`PPID 1`）：仅悬浮窗 `468×128` 在屏，无设置窗；`sample 40727` 证实 `lexvox-macos-hotkey`、`lexvox-pipeline`、`model-scan` 线程全部存活，测试结束后已清理且 `pgrep -fl lexvox-app` 返回 `NO_LINGERING_PROCESSES`。
3. **合成 Fn 事件链路自测（打包应用内）**：
   - 执行 `dist/LexVox.app/Contents/MacOS/lexvox-app --no-permission-prompt --no-settings --mic-probe-ms 1500 --self-test --exit-after-ms 3500`：
   - 解码器实测：`正常Fn=true`、`FnLock反转=true`、`通道注入=true`；经真实 `HotkeyController` 通道驱动 `TriggerStateMachine` → `PipelineRuntime` → `CpalMicSource::start()` 成功进入 `final_phase=Listening, final_error=None`。
   - 系统级 `CGEventPost` Tap 回环：因本机 `AXIsProcessTrusted=false`，如实报告 `尝试=false, 收到=false（跳过：当前未授辅助功能权限）`，不作假设。
4. **真实 CoreAudio 麦克风输入电平实测**：
   - 信号源：MacBook Pro 内置麦克风环境底噪 + 系统轻提示音（`afplay -v 0.25 /System/Library/Sounds/Tink.aiff`）。
   - 实测结果：`device="MacBook Pro麦克风"`, `frames=119`, `non_zero=119`（另一轮 `frames=95, non_zero=95`）, `rms=0.001506–0.003437`, `peak=0.003562–0.006928`, `dbfs=-56.4 ~ -49.3`（100% 非零有效帧）。
5. **仍需负责人真机完成的最后一跳**：
   - 在系统设置勾选 `LexVox v0.1.2` 的三项权限后，实测**实体物理 Fn / Globe 键**（及系统表情面板/FnLock 表现）、**备用键 Option + Space**、**真人语音说话→实时电平表跳动→TextEdit 逐句键入上屏**，以及**密码框安全输入拦截**。

---

## 6. 负责人 1 分钟真机复验脚本

1. **安装新版（替换 `/Applications` 中残留的旧版 `0.1.0`）**：
   - 先从顶部菜单栏托盘退出正在运行的旧 LexVox。
   - 双击 `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.2-macos-arm64.dmg`，把 `LexVox.app` 拖入「应用程序」并选择**替换**（因 ad-hoc 签名更新后 CDHash 变化，勿保留多个旧副本）。
   - 从「应用程序」右键 →「打开」启动 `LexVox.app`。
2. **核对并开启 3 项系统权限（预期画面）**：
   - 首次启动若弹出系统「麦克风」对话框，点**允许**；顶部菜单栏应出现 LexVox 图标，设置窗打开，悬浮窗在未全授权时会显示黄色/红色权限提示条。
   - 打开设置窗「**通用**」页（或托盘点「**权限与诊断…**」），依次核对以下 3 项：
     1. **麦克风**（点「打开系统设置」→ 隐私与安全性 → 麦克风）：开启 `LexVox`。
     2. **输入监控**（点「打开系统设置」→ 隐私与安全性 → 输入监控）：若列表已有旧 `LexVox`，先选中点 **`−`** 移除，再点 **`+`** 选 `/Applications/LexVox.app` 并开启（确保按 Fn 有反应）。
     3. **辅助功能**（点「打开系统设置」→ 隐私与安全性 → 辅助功能）：同样先 **`−`** 移除旧条目再 **`+`** 勾选 `/Applications/LexVox.app`（确保自动键入上屏）。
   - 从托盘点「退出 LexVox」后重新打开，回到「通用」页确认**三项全部绿色「已授权」**、热键状态为**「已建立且运行中」**、悬浮窗恢复简洁「`LexVox | 待机`」。
3. **1 分钟实测（电平表 + Fn + 备用键）**：
   - 切到设置窗「**聆听**」页，点「**开始测音**」对着电脑说一句「测试一二三」→ 预期电平条随声音跳动、dBFS 明显抬升；点「停止测音」。
   - 打开「**文本编辑（TextEdit）**」新建纯文本文稿，光标放正文：
     - **测 Fn**：按住实体 **Fn / Globe** 键（或短按一下进入锁定再按停）说「根据民法典第三百五十六条的规定」，预期悬浮窗声波跳动出流式预览 → 松手/停顿后「根据《民法典》第三百五十六条的规定」直接键入 TextEdit。
     - **测备用键**：按一下 **Option + Space** 说「这是一句备用键测试」，预期同样进入聆听并上屏。
4. **若仍无反应，请回传哪一页**：
   - 点菜单栏托盘 →「**权限与诊断…**」（即设置窗「**高级**」页顶部绿色/灰色诊断框），点一下「**合成 Fn 自测**」后**截图该诊断框**（或点「复制诊断摘要」直接粘贴发回，摘要不含任何录音或转写内容）。
