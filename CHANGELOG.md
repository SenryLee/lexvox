# Changelog

本文件按 SemVer 记录法锤语音输入法（LexVox）各阶段已完成交付与已知限制，口径与 `docs/spec.md`、`PROJECT_STATE.md` 及各验证报告（`docs/v0-verification.md`–`docs/v5-hotfix-0.1.5-report.md`）一致，不夸大未真机验证项。

## [0.1.5] - 2026-12-30

### 2026-12-30 最新形态口径、P1–P6 抛光与常驻极致省电优化
- **最新形态口径纠正（取代原 P3 光标跟随，不动 `docs/spec.md` 正文）**：
  - 彻底删除 `CaretChangeWatcher`、`AXObserver` 光标监听线程与一切光标跟随轮询；
  - 机器人指示窗改为**仅在说话时段（聆听 / 处理中 / 完成气泡 1.2s / 出错）于开始聆听时聚焦显示器的屏幕下方居中避让 Dock（距底边 `96px`）显示**，单次会话内坐标绝对稳定不漂移，空闲时 `ViewportCommand::Visible(false)` 彻底隐藏不占视觉。
- **P1 授权流程简化与打包纪律**：
  - 设置页「聆听」整合为一页「系统权限清单（三步一次就绪）」（麦克风 → 辅助功能 → 输入监控），展示实时状态、官方深链接、被拒具体影响，以及自动换行的旧版 `CDHash` 残留 3 步移除再添加指引；
  - 最终 `dist/LexVox.app`（`CDHash=9591d931...`）与 `.dmg`/`.zip` 原样打包，实测后不再无谓重签；报告附 Apple Developer ID 签名公证决策备忘与 `0.1.5` 一页授权清单。
- **P2 设置窗与提示窗防截断防压顶**：
  - 设置窗默认 `960×660`、最小 `800×540`，按屏幕分辨率自动预留顶部 `36px` 菜单栏 + 底部 `108px` Dock 避让区并持久化几何尺寸（`WindowGeometry`），9 页纵向可滚、四角完整清晰位于 Dock 上方；
  - 设置窗在前台时，错误与权限告警全部路由至设置页顶部内联横幅（自动换行、含 `× 关闭`），绝不再弹浮窗压顶遮挡控件。
- **P4 红白像素法槌机器人五态形象与贴身「完成」气泡**：
  - 以 `assets/design/logo/a-mascot.svg` 为母本重绘 `44×44` 五态像素机器人（待机眨眼 / 聆听声波律动 / 处理中思考 / 完成 `^ ^` 欢呼 / 错误 `× ×` 警示）；
  - 删除独立「已完成」窗口，改为紧贴机器人弹出的「完成」气泡，约 `1.2s`（实测 `1208 ms`）自动收起并整窗隐退。
- **P5 首响应提速与最小差量节流流式上屏**：
  - 预创建隐藏浮窗 + 缓存 32 短语偏置列表，热机按触发键到进入聆听首帧实测 **`7.5–7.9 ms`**；
  - 修复冻结 `0.1.4` 在 `SessionSpanTracker::verify_live_target` 因异步 HID 滞后造成的中途误停 Bug，并落地 `140ms` 合批节流、`2` 字不稳定尾缓冲（`260ms` 稳定）与防整段退格重打守卫；在诊断页新增 `streaming_retyped_chars` 与 `hotkey_to_listening_ms` 统计。
- **P6 保守型三档口语整理加强**：
  - `lexvox-lexicon` 新增三档口语整理（关闭 / **轻度（推荐）** / 标准），设置页「词表」顶部可一键切换；清理边界填充词、高频单字口吃与紧邻重复短语，保护法律词条与条号并修复 `经济补偿 → 经济部偿` 误伤；
  - 自建 `spoken_bench` 实测：默认「轻度」档在 14 句口语集上将填充/口吃清除率提至 **`92.0%`（23/25）**、CER 从 `13.60%` 降至 **`1.19%`**，40 句高风险法律干净句误改率 **`0/40（0.00%）`**（`cer_bench` 60 句守卫集同样 **`0/60（0.00%）`**）。
- **常驻内存与耗电极致优化**：
  - `lexvox-core` 调度循环改为 `20ms → 100ms → 300ms → 1000ms` 自适应退避；`lexvox-hotkey` RunLoop 周期拉长至 `2.0s`；模型目录扫描改为阻塞事件驱动；删除光标跟随轮询与空闲 GPU 重绘；新增 `>30s` 帧间隔休眠唤醒安全收尾；内存审计缓存上限封顶 100 条；
  - 60 秒连续静置实测（vs 冻结 `0.1.4`）：CPU 时间增量 **`+2.11s → +0.16s`（`-92.4%`，均值 `0.26%`）**，`IDLEW` **`8/s → 0/s`**，`CSW` **`+27,007 → +1,510`（`-94.4%`）**，`pmset` 零防休眠断言；热待机 `phys_footprint` **`119 MB`**（`RSS 71.3 MB`），聆听峰值 **`156–159 MB`**（远低于 `spec §13` `220 MB` 预算）。
- **测试、公开发布与产物**：
  - 全工作区测试增至 **95 项全绿**（较 91 基线 +4 项），`clippy -D warnings` 与 `x86_64-pc-windows-msvc` 交叉检查零警告，UI 占位词/光标轮询/电源断言检索零命中；
  - 新增根目录 `LICENSE`（Apache-2.0，与 TinyASR 引擎及模型协议对齐）、`docs/THIRD_PARTY_NOTICES.md`（完整归属 TinyASR、YODAS v3、Silero VAD、`SenryLee/chinese-legal-terms` CC BY 4.0 与全部直接 Rust 依赖）、中英双语 `README.md` / `README.en.md` 以及 `.github/workflows/release.yml`（macOS + Windows 双平台构建，Run `#52757945284` 双绿通过）；
  - 正式发布 GitHub Release **`v0.1.5`**：https://github.com/SenryLee/lexvox/releases/tag/v0.1.5
    - `LexVox-0.1.5-macos-arm64.dmg`（49.68 MB，`CDHash=9591d931...`，ad-hoc 签名可日常试用）
    - `LexVox-0.1.5-macos-arm64.zip`（48.21 MB，与上同源）
    - `LexVox-0.1.5-windows-x64.zip`（47.89 MB，GitHub Actions `windows-latest` 实验构建，未经实体 Windows 真机验证）
  - 详见 `docs/v5-hotfix-0.1.5-report.md` 与 `docs/v0.1.5-release-publish-report.md`。

---

## [0.1.4] - 2026-12-30

### 授权态基线修复、内置模型冷启动修复、流式直入初版与识别精度加强
- **根治「尚未加载可用识别模型」冷启动误报与精准错误明细**：
  - 查明 `0.1.3` 截图报错主因为冷启动后台解压内置 `tinyasr-zh` 期间（~0.6s）触发键抢跑命中空模型槽；新增 `model_loading` 感知与最长 8 秒冷启动自动等待，失败时经 `switch_detailed()` 精确报告失败步骤与具体文件名/字节偏差，并在干净环境零配置自动启用内置中文模型。
- **错误浮窗可关闭与诊断留痕**：
  - 错误态、完成态与告警态提供明确可点 `×` 关闭按钮（聆听态隐藏防误关），关闭后错误信息转入设置页诊断区留痕不丢失。
- **初版光标流式直入（已在授权态实测 TextEdit 读回）**：
  - 按负责人 2026-12-30 指令将「浮窗预览 → 整句上屏」改造为光标处直接流式输入与区间内原位定稿纠错；在授权 `/Applications/LexVox.app`（冻结 `0.1.4`，`CDHash=5ad24fa3...`）实测 `CGEventPost` Unicode 中文直入 TextEdit 读回原文无前后文错乱，同时如实暴露并记录了中途误停、整段刷新与 3.4% 闲置 CPU 占用的基线缺陷（于 `0.1.5` 全部根治）。
- **识别精度消融与落地（28 句多音色法律 WAV）**：
  - 落地二遍定稿 `beam_size=8` 与 `StreamingAgc` 流式自动增益归一化，补齐法律规范纠错与防误伤规则；轻声 `-20dB` 场景整句 CER 由 `24.72%` 降至 **`19.21%`（`-5.51%`）**，60 句法律干净句误改率由 `1.67%` 降至 **`0.00%`（0/60）**；产出 10 句真人朗读稿 `docs/human-cer-reading-script.md`。
- **测试与产物**：
  - 全工作区增至 91 项测试全绿，产出冻结 `dist/LexVox-0.1.4-macos-arm64.dmg`（47 MB）与 `.zip`（46 MB，已完整保留作对照）。

---

## [0.1.3] - 2026-12-30

### 第 2 轮 Fn 排障根因与原始事件诊断闭环
- **查明负责人 0.1.2 复验失败根因（不宣称物理 Fn 已修好）**：经 `tccd` 系统日志取证，负责人实际启动了仓库 `dist/LexVox.app`（`v0.1.2`，`CDHash=74453ed4...`，与 `/Applications/LexVox.app` 双副本并存），而 macOS 27.3 TCC 数据库内仍残留 `v0.1.1` 的 `CDHash=090c47e6...`，导致 `kTCCServiceListenEvent` 与 `kTCCServiceAccessibility` 在全部 5 次运行中均被 `tccd` 拒放（仅拨动系统设置开关不会刷新 ad-hoc CDHash）。本机仅连接内置 `Apple Internal Keyboard / Trackpad`（`AppleFnUsageType=0`），在 TCC 真正放行前尚无硬件不送 Fn 的证据，故暂保留 `Fn / Globe` 为主键（同时监听 `Option + Space` 备用键），并新增单键预设 `Right Option`（`keycode 61`）与自动切换告警。
- **更正并加固 `lexvox-hotkey` 事件层与原始事件诊断**：
  - `event_tap_callback` 全面去锁、去磁盘 I/O（改为无锁 `AtomicU64` + 有界 `try_send(256)`），消除高负载下被系统 `kCGEventTapDisabledByTimeout` 禁用的风险；
  - 统一 `CFRunLoopAddSource` 与 `CFRunLoopRunInMode` 为 `kCFRunLoopDefaultMode`，并补齐 `kCGHIDEventTap → kCGSessionEventTap` 回退；
  - 默认开启脱敏原始键盘事件日志 `logs/hotkey-events.log`（`0600` 权限、256 KiB 自动轮转，不含录音与转写内容），记录每次 `FlagsChanged`/`KeyDown`/`TapDisabled` 的类型、keycode、修饰键位标志与 `[SM_TRANSITION]` 状态机迁移原因；合成自测明确与物理计数隔离，不污染 `fn_event_count`。
- **诊断页增强与防错位机制（`lexvox-app`）**：
  - 设置页「高级」顶部（托盘「权限与诊断…」直达）新增三项核心计数卡片（`原始事件`、`物理 Fn 计数`、`备用键计数`）、`Tap 被禁次数`、最近原始事件与最近状态机迁移及原因、`CDHash` 与非 `/Applications/LexVox.app` 多副本启动告警；
  - 内置「其他键 > 0 且物理 Fn = 0」自动判定横幅（一键切换至 `Option + Space` 或 `Right Option`），并新增「一键复制诊断文本」「复制 TCC 重置命令」「打开日志目录」按钮。
- **测试与打包**：
  - 全工作区测试由 80 项增至 **82 项全绿**（+2 项），`clippy -D warnings`、`x86_64-pc-windows-msvc` 交叉检查零警告，「待推出」检索零命中；
  - 产出 `dist/LexVox-0.1.3-macos-arm64.dmg`（49.61 MB）与 `.zip`（48.15 MB，ad-hoc 签名，`CDHash=63227ca2...`，保留 `0.1.2`/`0.1.1`/`0.1.0` 产物），并已在 `open -n dist/LexVox.app` Finder 启动与打包 `--self-test` 上验证线程存活、`0600` 事件日志、合成 Fn→`Listening(Locked)` 及真实 CoreAudio 非零电平帧。
  - **仍待负责人物理真机验证**：覆盖安装到 `/Applications/LexVox.app` 并执行 `tccutil reset` 重授三项权限后的物理 Fn ×5 / Option+Space ×5 原始事件计数、真人语音直键入 TextEdit、密码框拦截及 Windows 真机。

---

## [0.1.2] - 2026-12-30

### 缺陷根因与修复（macOS 热键无反应与权限请求闭环）
- **修复致命 `CGEventTap` RunLoop 伪模式 Bug（根因 C）**：`crates/lexvox-hotkey/src/macos.rs` 原调用 `CFRunLoopRunInMode(kCFRunLoopCommonModes, ...)` 导致 CoreFoundation 立即返回 `kCFRunLoopRunFinished(1)` 且永不分发键盘事件；改为具体模式 `kCFRunLoopDefaultMode`，并新增跨平台可单测的 `MacKeyDecoder` 兼容 `keycode 63 (Fn)` / `179 (Globe)` 与 FnLock 反转态，同时统一 `PipelineRuntime` 与 `HotkeyController` 单调时钟源。
- **接通三项系统权限官方请求与自动复检（根因 A & B）**：
  - `lexvox-audio` 新增 `AVCaptureDevice.requestAccessForMediaType:completionHandler:` 主动请求麦克风权限，`CpalMicSource::start()` 对 `NotDetermined` 显式报错不静默吞错；
  - `lexvox-hotkey` / `lexvox-inject` 新增 `CGPreflightListenEventAccess` / `CGRequestListenEventAccess`（输入监控）与 `AXIsProcessTrustedWithOptions(Prompt=true)`（辅助功能）；
  - 应用启动自动检测并按需调用三项官方授权路径，窗口切回或权限缺失态每 2 秒自动复检并自动重连热键 `CGEventTap`；核对并接入三条 macOS 27.3 系统设置深链接（`Privacy_Microphone`、`Privacy_ListenEvent`、`Privacy_Accessibility`）。
- **杜绝热键与权限静默失效**：识别 macOS 27.3 无输入监控权限时 `CGEventTapCreate` 返回的受限句柄，绝不误报就绪；`CGEventTap` 被系统超时/用户输入禁用时自动重启用并计数上报；悬浮窗、托盘菜单与设置页通用/聆听/输入页均显式呈现缺权限告警与直达按钮（托盘打开设置自动前置激活窗口）。
- **麦克风链路分类与实时电平表**：设置页「聆听」显式区分无权限 / 无可用设备 / 设备启动失败 / 就绪四态，并新增真实 `CpalMicSource` 实时输入电平表（dBFS / RMS / Peak / 帧数 / 全零告警）。
- **1 分钟诊断面板与合成 Fn 自测**：设置页「高级」顶部（托盘「权限与诊断…」直达）集中展示权限三态、Tap 与 RunLoop 状态、触发键/模式/FnLock、最近触发键事件解码摘要、麦克风电平、Bundle ID 与 ad-hoc 签名重授权提示（不含录音与转写内容），并内置合成 Fn `FlagsChanged` 链路自测。
- **测试、打包与实机边界**：
  - 全工作区测试由 71 项增至 **80 项全绿**（+9 项覆盖 FnLock 解码、受限 Tap 判定、麦克风健康分类、dBFS、深链接、悬浮窗告警优先级与合成 Fn 驱动管线），`clippy -D warnings` 与 Windows 交叉检查零警告，「待推出」检索零命中；
  - 产出 `dist/LexVox-0.1.2-macos-arm64.dmg`（49.59 MB）与 `.zip`（48.12 MB，ad-hoc 签名，保留 `0.1.1` / `0.1.0` 产物作对照）；已在打包 `.app` 上实测 `open -n` Finder 启动、`tccutil reset Microphone com.lexvox.app` 触发真实授权回调、关设置窗后进程/热键线程存活、合成 Fn 驱动进入 `Listening` 及真实 CoreAudio 非零电平帧采集。
  - **仍待负责人真机验证**：授权三项权限后的物理 Fn / Globe 键、备用键 `Option + Space`、真人说话直键入 TextEdit、密码框拦截及 Windows 真机。

---

## [0.1.1] - 2026-12-30

### 新增与变更（V5：内置模型打包与最终验收）
- **内置默认中文模型进包（spec §4.5.1 / §4.5.6）**：将 V1 已锁定并校验的 `tinyasr-zh` 全套 4 个文件（`zh.tzf.gz`、`silero_vad.onnx.gz`、`tinylid.bin.gz`、`tinypar.tpar.gz`，合计 43,778,111 字节 / 43.78 MB）连同 `manifest.json` 与 `SHA256SUMS` 打入 `LexVox.app/Contents/Resources/models/builtin/`。
- **可重复 macOS 打包脚本（`scripts/package-macos.sh`）**：
  - 版本号改为从根 `Cargo.toml` `[workspace.package]` 单一来源读取，`Info.plist`、构建清单与 `.dmg`/`.zip` 文件名同步为 `0.1.1`；
  - 支持 `LEXVOX_BUILTIN_MODEL_DIR` 环境变量与 `--model-dir` 参数覆盖源模型目录，缺目录、缺文件或校验和不符时立即失败退出，绝不产出缺模型安装包；
  - 复制前后逐文件核对字节大小与 SHA-256，校验无执行位权限，并写入 `Contents/Resources/build-manifest.json`（绑定应用版本、TinyASR API v10 与锁定 rev、词库 commit、模型 HF rev 与文件哈希）及 `Contents/Resources/licenses/` 第三方许可署名文件；
  - 为 `Info.plist` 补充 `NSMicrophoneUsageDescription` 与 `NSAppleEventsUsageDescription` 隐私用途说明；
  - 在全部模型与资源落位后执行 `codesign --force --deep --sign -` ad-hoc 签名并经 `codesign --verify --deep --strict` 校验，生成 `dist/LexVox-0.1.1-macos-arm64.dmg`（49.52 MB）与 `dist/LexVox-0.1.1-macos-arm64.zip`（48.06 MB），旧版 `0.1.0` 产物保留未覆盖。
- **测试与干净环境验收**：
  - `lexvox-models` 新增 2 项内置模型测试（空用户目录加载与重扫稳定性、单字节篡改拒绝），全工作区测试增至 **71 项全绿**；
  - 完成隔离 `HOME` 下独立拷贝 `.app`、从 `0.1.1` `.dmg` 解包启动、以及单字节篡改内置文件拒绝不崩溃三组实机验证；复跑 V2/V3 法律句文件音频端到端冒烟无回归（内置模型冷加载 `559 ms`，L1 首字预览延迟 `658.0 ms`）。

### 已知限制与未真机验证项
- **macOS 签名与公证**：当前仅本地 ad-hoc 签名，未经 Apple Developer ID 签名与公证，跨机分发前需正规签名公证。
- **macOS 真机硬件/权限项待负责人补验**：授权态 `CGEventPost` 直键入 TextEdit、密码框（`IsSecureEventInputEnabled`）拦截、真实物理 Fn / Option+Space 键拦截与首次检测、真实人声麦克风长时录音与正式 CER 评估、登录重启触发 LaunchAgent。
- **Windows 平台**：仅通过 `x86_64-pc-windows-msvc` 交叉编译检查（零警告），尚未在 Windows 真机链接、打包与运行，**不声称 Windows 当前可用**。
- **首版产品边界（spec D1）**：不支持句内中英混说；粤语与英语模型包需经用户模型文件夹热拔插放入，未内置。

---

## [0.1.0] - 2026-12-29 ~ 2026-12-30

### V0（M0 骨架、L1 模型加载器与 G1 内存门禁）
- 建立 9 个 workspace crate 骨架（`lexvox-{core,asr,models,audio,hotkey,inject,lexicon,store,app}`）与 `.gitignore`（排除 `dist/`、`/target/` 与四类压缩模型权重）。
- 落地 `lexvox-models`（L1）：内置/用户双目录扫描、散包模板复用、`manifest.json` 校验、9 个原因码及中文文案、1 秒稳定等待防慢拷贝误载、`ModelSlot` 五步切换回滚（12 项夹具测试通过）。
- 落地 `lexvox-app` 原生托盘、五态悬浮窗与设置窗基础壳层，完成 G1 空闲稳态 RSS 采样（中位 `38.90 MB`，低于 Tier 1 `≤80 MB` 目标），并落地初版 `scripts/package-macos.sh`（无内置模型）。

### V1（TinyASR 引擎接入与中文流式基准）
- `lexvox-asr` 直连锁定提交 `c2e03f26442ab2e4b9e14c3919a85eede2f86d84` 的 `tinyasr`（API v10，Apache-2.0），保留 `AsrEngine` / `EngineKind` 非 TinyASR 隔离位。
- 下载并校验 HF `TelegramMessenger/TinyASR@0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239` 中文包（74.56M 参数，无 `eou_head.*`），完成 Apple M1 Pro 流式基准（推荐 `low_cpu=true`：RTF `0.1189–0.2040`，稳态 RSS `115.70–164.97 MB`，L1 约 `666 ms`）。

### V2（音频采集、热键状态机与悬浮窗流式预览管线）
- `lexvox-audio` 落地 `AudioSource` 统一抽象、`CpalMicSource`（CoreAudio/WASAPI）、重采样、10 秒环形缓冲与可替换 `WavFileSource`；
- `lexvox-hotkey` 落地 `HoldOrToggle`（300 ms）/ `PushToTalk` / `Toggle` 状态机、防抖宽限、`KeyboardProbe`、`SimulatedTrigger` 与 macOS `CGEventTap` / Windows `WH_KEYBOARD_LL`；
- `lexvox-core` 落地双通道 VAD 端点（EOU + 1.6s 静音兜底）、120s 软上限自动续段与待上屏 FIFO 队列；悬浮窗明确区分「预览中」与「已定稿待上屏」，实测 L1 `656.0 ms`、稳态 RSS 中位 `171.95 MB`。

### V3（法律词库、32 短语偏置、纠错润色、平台上屏与存储）
- `scripts/sync-legal-terms.py` 同步 `chinese-legal-terms@37352d17`（23,762 词 / 17 板块，CC BY 4.0）并编译为 `assets/lexicon/legal-terms.tsv`；
- `lexvox-lexicon` 落地 32 短语分层解码偏置（严守 `MAX_PHRASES=32`）、基于 `pinyin`（MIT）的同音/受控近音法律纠错、英文专名别名四防线（spec §6.6）、法律条号数字还原（保日期/案号/金额/日常量词原貌）；
- `lexvox-inject` 落地 macOS `CGEventPost` + 密码框拦截 + 无权限剪贴板降级，以及 Windows `SendInput` + UIPI / 剪贴板实现（交叉编译通过）；
- `lexvox-store` 落地配置、用户词表、黑名单与审计四文本 JSONL 存储；文件音频实测「赠予」→「赠与」、「第356条」→「第三百五十六条」及无权限剪贴板降级与审计落盘。

### V4（设置窗口九页 37 项设置全接真）
- 设置窗口全部九页（通用、聆听、识别与模型、词表、输入与上屏、录音时长、缓存与历史、高级、关于）共 37 项控件全部接入真实持久化存储与运行时热更新路径；
- 新增配置损坏自动备份回落默认值、五维录音缓存清理规则、脱敏诊断日志导出、本地转写脚本（transcription hook）、macOS LaunchAgent / Windows HKCU Run 开机启动及完整开源许可署名；
- 修复 macOS 未授麦克风权限前 `cpal` 枚举阻塞启动的问题；`crates/lexvox-app/src/` 「即将推出」占位清零（零命中），测试增至 69 项全绿。
