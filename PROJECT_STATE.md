# LexVox 项目状态（PROJECT_STATE）

> 跨对话事实源：任何新对话/新会话动手前先读本文件，再读 `docs/spec.md`（定稿 v1.0）。两文件口径一致，如有冲突以 spec 定稿为准并立即修正本文件。

- 最后更新：2026-12-30
- 应用版本：**`0.1.3`**（workspace 单一来源，见 `Cargo.toml` 与 `CHANGELOG.md`）
- 当前阶段：**v0.1.3 第 2 轮 Fn 排障与原始键盘事件诊断版已完成打包与打包应用边界实测（不宣称物理 Fn 已修好，等待负责人按最短脚本覆盖安装并清旧 TCC CDHash 后采集 3 项物理按键计数）**。经 `/usr/bin/log show`（`tccd`）取证查明：负责人 0.1.2 复验失败系实际运行仓库 `dist/LexVox.app`（`v0.1.2`，与 `/Applications/LexVox.app` 双副本并存）且 macOS 27.3 TCC 仍绑定 `v0.1.1` 旧 ad-hoc `CDHash=090c47e6...`，致 `ListenEvent` 与 `Accessibility` 连续 5 次被系统拒放；本机仅连接内置 `Apple Internal Keyboard / Trackpad`（`AppleFnUsageType=0`），尚无键盘不送 Fn 的实证，故暂留 `Fn / Globe` 为主键（同时监听 `Option + Space`），新增 `Right Option` 单键预设与自动切换告警。`v0.1.3` 已将 `event_tap_callback` 改为无锁原子计数 + 有界通道、统一 RunLoop 为 `kCFRunLoopDefaultMode`、落地 `0600` 原始按键日志 `logs/hotkey-events.log`、在诊断页展示 3 项核心计数 / `CDHash` / 多副本警告 / 一键复制诊断与 TCC 重置命令。全工作区 **82 项测试全绿（+2）**、`clippy -D warnings` 与 `x86_64-pc-windows-msvc` 交叉检查零警告、「待推出」检索零命中；产出 `dist/LexVox-0.1.3-macos-arm64.dmg`（49.61 MB）与 `.zip`（48.15 MB，ad-hoc 签名，`CDHash=63227ca2...`，保留 `0.1.2`/`0.1.1`/`0.1.0`）。详见 [v0.1.3 第 2 轮排障报告](docs/v5-hotfix-0.1.3-report.md) 及 [v0.1.2 报告](docs/v5-hotfix-0.1.2-report.md)。
- 仓库：远程 `lexvox`（GitHub 公开仓），当前分支 `feat/v0-scaffold`（仅本地提交，未 push），基于 `main` 的 `a0a5632`。

## 1. 项目概览

法锤语音输入法（LexVox）：Rust 实现、macOS 与 Windows 双平台、**全本地**的实时语音输入工具。不走云端识别；按压/按住触发键说话，悬浮窗实时预览、逐句上屏到当前应用。首版面向法律从业者：集成自有词库 chinese-legal-terms（23,762 词，CC BY 4.0）+ 用户自建词表，法律术语优先识别；支持普通话（内置默认包，断网零下载可用）、粤语、英语（单语种会话经模型文件夹热拔插启用）。

核心口径（定稿，勿在无负责人拍板时更改）：

- 引擎：TinyASR（Rust crate 直连，INT4 模型，锁 rev `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`，API v10）。
- 形态：「悬浮窗预览流式 + 逐句上屏、已上屏不回改」；中文包每批约 640ms，步进体感。
- **首版不支持句内中英混杂**；兜底只有句边界语种切换（单活动模型串行换包）与已登记英文专名别名纠错层。未登记句内英文不支持，文案明示。
- 模型热拔插：用户模型文件夹放模型 → 自动发现 → 校验 → 可启用；默认中文模型随安装包封装；来源优先级遵 spec §4.4 / §4.5.1 为 **用户目录有效模型 > 内置模型**，无效或缺失用户包不阻挡内置回退。
- 内存极小为核心目标：单活动模型常驻，空闲 RSS 目标 ≤80MB（Tier 1 实测中位 38.90 MB），识别中 ≤220MB（Tier 1 文件音频稳态 156.9–185.9 MB）。

## 2. 功能完成度与验证状态矩阵（V5 收口态）

状态口径严格区分三类：**已实现并实测** / **代码就绪未真机验** / **待负责人在早上补验**。

| 模块 / 功能 | 状态 | 依据与说明 |
|---|---|---|
| 9-crate Rust workspace 与平台抽象（`v0.1.3`） | **已实现并实测** | 82 项测试全绿、`clippy -D warnings` 零警告、`x86_64-pc-windows-msvc` 交叉检查零警告 |
| 模型加载器、清单校验、9 原因码、慢拷贝稳定等待与回滚（`lexvox-models`） | **已实现并实测** | 14 项夹具与内置测试通过 + 隔离 HOME 单字节篡改实机拒绝不崩溃（`docs/v5-tampered-builtin-models.png`） |
| TinyASR API v10 直连与中文流式识别（`lexvox-asr`） | **已实现并实测** | Apple M1 Pro `low_cpu=true` 流式 RTF `0.1189–0.2040`，L1 `656–659 ms`（TTS 法律句基准与冒烟） |
| 内置中文模型打包进 `LexVox.app` + 干净环境开箱加载（V5） | **已实现并实测** | `scripts/package-macos.sh` 前后 SHA-256 核验、缺模型 fail-fast；拷贝 `.app` 与 `.dmg` 解包双场景隔离 HOME 加载 `builtin=true`（`docs/v5-clean-home-models.png`） |
| 法律词库（23,762 词 / 17 板块）、32 短语偏置、同音/别名纠错与条号还原（`lexvox-lexicon`） | **已实现并实测** | 7 项集成测试 + 文件音频端到端冒烟实测「赠予→赠与」「第356条→第三百五十六条」与日常句零误改 |
| 持久化存储、损坏配置恢复、五维缓存清理、审计四文本与脱敏日志（`lexvox-store`） | **已实现并实测** | 7 项集成测试覆盖全页配置、V3→V4 迁移、四类缓存清理、TXT/JSON 行级导入报错与脱敏导出 |
| 设置窗口九页 37 项全接真、五态悬浮窗与原生托盘（`lexvox-app`） | **已实现并实测** | 「即将推出」零命中；V4 四页实机截图 + V5 干净环境模型页/悬浮窗截图；未授权启动零阻塞 |
| 无权限降级写剪贴板与悬浮窗队列重试（`lexvox-inject` + `lexvox-core`） | **已实现并实测** | `AXIsProcessTrusted()==false` 下实测写入系统剪贴板（`pbpaste` 逐字一致）、报错留队列与审计落盘 |
| 录音软上限 120s 自动续段、静音兜底与本地转写脚本（`lexvox-core`） | **已实现并实测** | 14 项管线单测覆盖 120s 模拟续段、1.6s 静音成句、Esc 取消与 hook 超时回退（真人长时收音见下） |
| **macOS 授权态 `CGEventPost` 直键入 TextEdit（及合成 `Cmd+V` 粘贴恢复）** | **待负责人在早上补验** | 代码与 `MockInjector` 测试就绪；本机未授辅助功能权限，须授权后在 TextEdit 真机实测 |
| **macOS 密码框拦截行为（`IsSecureEventInputEnabled`）** | **待负责人在早上补验** | Carbon FFI 拦截已接入 `PlatformInjector`，待真实系统密码框焦点下实测 |
| **macOS 真实物理 Fn / Option+Space 按键拦截与首次探测** | **待负责人在早上补验** | `CGEventTap` 与 `KeyboardProbe` 已接通并通过状态机单测，待实体苹果/第三方键盘真机实测 |
| **真实人声麦克风采集与长时录音测试** | **待负责人在早上补验** | `CpalMicSource` CoreAudio 采集与权限守卫已落地，待真人收音、120s 长时口述、蓝牙切换及 §14.2 正式 CER 采样 |
| **macOS 登录重启触发 LaunchAgent 开机启动** | **待负责人在早上补验** | `~/Library/LaunchAgents/com.lexvox.app.plist` 写删回读已通过单测，待真实登录重启触发验证 |
| **Windows 真机运行与安装（WASAPI / `WH_KEYBOARD_LL` / `SendInput` / UIPI / HKCU Run）** | **代码就绪未真机验** | 仅通过 `x86_64-pc-windows-msvc` 交叉编译检查（零警告），尚未在 Windows 真机链接、打包与运行，**不声称 Windows 可用** |
| Apple Developer ID 正式签名与公证 / 粤语与英语包真机热拔插 | **代码就绪未真机验** | 当前仅本地 ad-hoc 签名；热拔插加载器已过 14 项夹具测，真实 `yue`/`en-es-it-pt` 包未下载联调 |

## 3. 当前版本与产物

| 产物 | 状态 |
|---|---|
| `docs/spec.md` | **v1.0 定稿**（D1–D10 已拍板，V5 未修改） |
| `PROJECT_STATE.md` | 本文件，已更新至 `v0.1.3` 排障与诊断闭环态 |
| `CHANGELOG.md` | 按 SemVer 归纳 `0.1.0`–`0.1.3` 完成能力、根因更正与已知限制 |
| `.gitignore` | 已排除 Cargo `/target/`、`dist/` 打包目录及四类压缩模型权重（`*.tzf.gz`/`*.onnx.gz`/`*.bin.gz`/`*.tpar.gz`） |
| `assets/design/` | 美术资产与图标（未修改） |
| `assets/lexicon/` | `chinese-legal-terms@37352d17` 编译产物（23,762 词 / 17 板块 / CC BY 4.0 `LICENSE` & `NOTICE`） |
| 代码 / Cargo 工程 | 9 个 crate 统一升至 `v0.1.3`，82 项测试全绿，零 clippy/交叉编译警告 |
| 本机开发模型缓存（未进 git） | `~/Library/Application Support/LexVox/models/tinyasr-zh/`（HF `TelegramMessenger/TinyASR@0b8ad96c`，4 文件 43.78 MB），作为 `scripts/package-macos.sh` 默认输入源 |
| `docs/v0–v5` 与热修复验证报告 | `v0-verification.md`、`v1-benchmark.md`、`v2-pipeline-report.md`、`v3-inject-lexicon-report.md`、`v4-settings-report.md`、`v5-release-report.md`、`v5-hotfix-0.1.2-report.md`、`v5-hotfix-0.1.3-report.md` |
| macOS `v0.1.3` 最新产物（`dist/`，未进 git） | `dist/LexVox.app`（`CDHash=63227ca2...`）、`dist/LexVox-0.1.3-macos-arm64.dmg`（49.61 MB）、`dist/LexVox-0.1.3-macos-arm64.zip`（48.15 MB）——**含内置中文模型、无锁热键 Tap + 原始按键事件日志与诊断面板、`Right Option` 预设与多副本/CDHash 告警，仅 ad-hoc 本地签名** |
| macOS 旧版产物（`dist/`，保留未覆盖） | `0.1.2`（49.59 / 48.12 MB）、`0.1.1`（49.52 / 48.06 MB）与 `0.1.0`（3.49 / 2.91 MB）完整保留作对照 |

## 4. 决策记录摘要（全文见 spec §16）

| # | 决策 | 定稿 |
|---|---|---|
| D1 | 混说 | 首版不支持句内中英混杂；兜底仅句边界切换 + 已登记专名别名纠错 |
| D2 | 触发键 | mac 默认 Fn + 备用键（Option+Space），Win 默认 Right Ctrl；首启键盘检测，不可用一键改键 |
| D3 | 模型驻留 | 单活动模型常驻，默认中文包；切换走校验→加载→冒烟→原子切换→卸载，失败回滚 |
| D4+D9 | 上屏 | 预览流式 + 逐句上屏、已上屏不回改；明示 640ms 步进体感 |
| D5 | 润色 | 不接大模型；仅规则润色 + 可选本地 hook（默认关）；法律条号还原中文数字，日常/金额/日期/案号保原貌 |
| D6 | GUI | egui 首版（G1 空壳中位 RSS 38.90 MB 达标） |
| D7 | 缓存 | 录音缓存默认关；自开后支持自定义目录与五维清理规则 |
| D8 | 时长 | 单次软上限 120 秒、默认自动续段，设置可改 |
| D10 | 模型分发 | 安装包内置默认中文全套零下载可用；其他模型走热拔插文件夹（用户目录有效模型 > 内置模型） |

## 5. 构建、打包与测试入口

在工作区根目录执行：

- 全量测试：`cargo test --workspace`（82 项全绿）
- 静态与 Windows 交叉检查：`cargo clippy --workspace --all-targets -- -D warnings`、`cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`
- macOS 打包（自动读 `Cargo.toml` 版本并嵌入校验 `tinyasr-zh`）：`./scripts/package-macos.sh`（支持 `LEXVOX_BUILTIN_MODEL_DIR=/path/to/tinyasr-zh` 或 `--model-dir` 覆盖；缺模型或校验和不符即失败退出）
- 同步法律词库：`python3 scripts/sync-legal-terms.py --commit 37352d1779674a19acf97bac227286ad1d35d42f`
- 干净环境文件音频冒烟：`HOME="$(mktemp -d)" dist/LexVox.app/Contents/MacOS/lexvox-app --audio-file <16k.wav> --auto-trigger --no-settings --simulated-hotkey --exit-after-done-ms 2500`
- V1 流式基准：`cargo run --release -p lexvox-asr --example bench_zh -- --threads 8 --low-cpu --repeats 5`

## 6. 未真机验证项全清单与下一步

未真机验证项（与 `docs/v5-release-report.md` §6 一致）：
1. macOS 授权态 `CGEventPost` 直键入 TextEdit（及合成 `Cmd+V` 粘贴恢复）；
2. macOS 密码框拦截行为（`IsSecureEventInputEnabled`）；
3. 真实物理 Fn / Option+Space 硬件按键拦截与首次键盘探测；
4. 真实人声麦克风长时测试（含 120s 续段、蓝牙麦克风与 §14.2 正式 CER 样本集）；
5. 登录重启触发 LaunchAgent 开机启动；
6. Windows 真机运行、安装与 Tier 2 性能采样（当前仅交叉编译检查通过，不声称 Windows 可用）。

## 7. 负责人最短真机复验脚本（v0.1.3，约 1 分钟）

1. **覆盖安装（切勿直接双击 `dist/LexVox.app`）**：先退出所有 LexVox；双击 `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.3-macos-arm64.dmg`，将 `LexVox.app` 拖入「应用程序」并**替换**；仅从 **`/Applications/LexVox.app`** 启动（右键 → 打开）。
2. **清空旧版 CDHash 并开启 3 项权限**：
   - 在终端执行（仅清 LexVox 自身，不影响其他应用）：`tccutil reset ListenEvent com.lexvox.app && tccutil reset Accessibility com.lexvox.app`（或在「系统设置 → 隐私与安全性 → 输入监控 / 辅助功能」先把旧 `LexVox` 点 **`−`** 删掉再点 **`+`** 选 `/Applications/LexVox.app`）；
   - 开启 **麦克风 / 输入监控 / 辅助功能** 3 项后，退出并重开 `/Applications/LexVox.app`。
3. **打开诊断页看 3 个计数**：菜单栏托盘 → **「权限与诊断…」**（设置窗「高级」页顶部），确认显示 **`v0.1.3`**、无多副本告警、三项权限全绿、Tap「已建立且运行中」。
4. **物理按键实测（各按 5 次）**：
   - 观察 **`原始事件`**、**`物理 Fn 计数`**、**`备用键计数`** 3 个数字；
   - 连按 **Fn / Globe** 5 次，再连按 **Option + Space** 5 次：
     - 理想态：`原始事件 >= 20`、`物理 Fn 计数 >= 10`、`备用键计数 >= 5`，按下即进入「聆听」；
     - 若 `原始事件 > 0`、`备用键计数 >= 5` 而 `物理 Fn 计数 == 0`：本机键盘路径不送 Fn，直接点界面提示的 **「切到 Option + Space」** 或 **「切到 Right Option」**；
     - 若 `原始事件 == 0`：输入监控仍未绑定 `v0.1.3`（`CDHash=63227ca2...`）。
5. **发回什么**：点 **「一键复制诊断文本」** 粘贴发回（不含录音与转写内容），附一张 3 个计数卡片截图即可。

下一步：负责人按上述最短脚本完成 `v0.1.3` 物理 Fn 与备用键计数复验及真人语音测试；对外分发前补齐 Apple Developer ID 签名公证、Windows 真机打包验收及 `tinyasr` 仓库 vendor 化。
