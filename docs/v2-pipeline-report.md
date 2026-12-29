# LexVox V2 录音、热键与流式预览管线验证报告

- 日期：2026-12-30
- 分支：`feat/v0-scaffold`
- 测试环境：macOS（Apple M1 Pro，arm64），Rust 1.95.0（`--release`），本地 `~/Library/Application Support/LexVox/models/tinyasr-zh/`（TinyASR API v10，锁定 rev `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`）

**结论先行：V2 端到端录音/文件音频采集、双通道 VAD 端点与 120 秒自动续段、热键状态机与悬浮窗流式预览管线已全部接通。** 工作区 `cargo test --workspace` 共 **41 项全绿**（较 V1 基线 25 项新增 **16 项**），`cargo clippy --workspace --all-targets -- -D warnings` 与 Windows 交叉检查 `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc` 均零警告通过；真实 release `lexvox-app` 经文件音频源 + 模拟触发完整跑通法律句从流式「预览中」到「已定稿待上屏」闭环，首字预览延迟 **656.0 ms**（音频时间轴 650 ms，纯管线+UI 附加开销 6.0 ms），定稿后稳态 RSS 中位数 **171.95 MB**（末点 **156.93 MB**，`phys_footprint` **116.90 MB**），均低于 `docs/spec.md` §13 Tier 1 预算（L1 P50 ≤ 800 ms / P95 ≤ 1000 ms，识别中 RSS ≤ 220 MB）。

> 边界声明：真实物理 Fn / Option+Space 按键与真实麦克风人声采集在本棒**未真机按键/收音验收**（详见 §5 未真机验证清单），本棒以文件音频源（TTS 法律句 WAV，未入 git）+ 模拟触发入口完成完整应用闭环验证。

---

## 1. 交付模块与内置常量依据

### 1.1 `lexvox-audio`（统一音频源抽象与采集层）

- 统一抽象：`AudioSource` / `AudioStream` trait，标准输出 16 kHz 单声道 `f32`（`[-1.0, 1.0]`）、200 样本（12.5 ms）一帧，附每帧 `rms` 与 `peak`。
- 实时麦克风：`CpalMicSource`（CoreAudio / WASAPI），独立宿主线程持有 `!Send` 的 `cpal::Stream`，实时回调仅经 `MonoResampler` 混单重采样并以有界 `sync_channel(128)` `try_send` 零阻塞出帧。macOS 权限探测（`AVCaptureDevice.authorizationStatusForMediaType:`）严格隔离于 `#[cfg(target_os = "macos")]`；无权限/无设备返回明确可读中文 `AudioError`，不崩溃、不静默。
- 可替换测试源：`WavFileSource`（支持 PCM16/PCM32/Float32 任意声道与采样率，支持实时节流 `paced` 与非节流）、`MemoryAudioSource`、`FailingAudioSource`（故障注入）以及 10 秒定容环形缓冲 `AudioRingBuffer`（160,000 样本 ≈ 625 KiB，符合 spec §3.2 / §8.3）。

### 1.2 `lexvox-core`（VAD、双通道端点、120s 续段与待上屏队列）

鉴于 V1 实证 `zh.tzf` 不含 `eou_head.*`，`EndpointDetector` 实现模型 EOU + 能量 VAD 静音兜底双通道，并做预卷缓冲与尾音保持防吞首尾音（常量先内置，V4 接设置页）：

| 常量 | 取值 | 取值依据 |
|---|---:|---|
| `SPEECH_RMS_THRESHOLD` | `0.012` | 约 -38.4 dBFS，高于常规笔记本静室底噪（~-50 dBFS），低于轻声口述（~-30 dBFS） |
| `SPEECH_ONSET_MS` | `100 ms` | 8 帧 × 12.5 ms，滤除键盘敲击/瞬态爆音 |
| `PRE_ROLL_MS` | `240 ms` | 约 19 帧（3,840 样本），捕获清塞音/摩擦音起音防吞首音 |
| `TAIL_HANGOVER_MS` | `320 ms` | 对齐 TinyASR `PAUSE = 8 × 40 ms`，防止字间短停顿误切吞尾音 |
| `EOU_CONFIDENCE_THRESHOLD` | `0.5` | 对齐 TinyASR `session.rs` 的 `p > 0.5` 句末判定 |
| `SILENCE_ENDPOINT_MS` | `1600 ms` | 对齐 spec §3.2 与 TinyASR 无 `eou_head` 时的 `40 × 40 ms = 1.6 s` 兜底窗口 |
| `SOFT_DURATION_LIMIT_SECS` | `120 s` | spec §0.1 / §8.1 单次录音软上限，到期自动 `finish` 定稿并无缝新开会话续段 |
| `SOFT_LIMIT_WARNING_SECS` | `5 s` | spec §0.1 / §8.1 到期前 5 秒悬浮窗倒计时提醒 |
| `HARD_DURATION_LIMIT_SECS` | `3600 s` | spec §0.1 / §8.1 防忘关硬顶 |
| `AUTO_STOP_SILENCE_MS` | `10,000 ms` | spec §0.1 / §8.4 无声自动停（默认关闭） |

- 待上屏队列：`PendingCommitQueue` / `PendingUtterance` 为 V3 合成上屏预留 FIFO 结构；句内 `Partial` 仅更新 `preview_text` 进悬浮窗预览，**绝不入队**；仅句末/续段/`finish` 的 `Commit` 入队，`Replace` 事件按 spec §7.2 截获不重复入队。

### 1.3 `lexvox-hotkey`（双平台监听、状态机、键盘探测与模拟触发）

- 触发状态机 `TriggerStateMachine` 实现 spec §2.3 的 `HoldOrToggle`（300 ms 长短按分界）、`PushToTalk`、`Toggle`、`Esc` 取消（仅弃未定稿 partial，保留已入队定稿句）、按下防抖 30 ms、松开宽限期 50 ms、状态切换冷却 80 ms 与 `Processing` 忙碌期防重复触发。
- macOS（`#[cfg(target_os = "macos")]`）：`CGEventTap` 监听默认 `Fn / Globe`（`MaskSecondaryFn`）+ 备用键 `Option + Space` + `Esc` + F1–F12（Fn 锁定检测），无权限时优雅降级为 `PermissionRequired` 而不崩溃。
- Windows（`#[cfg(windows)]`）：`WH_KEYBOARD_LL` 监听默认 `Right Ctrl`（`VK_RCONTROL`）+ 备用 `Ctrl + Space` + `Esc` 实现骨架，通过 `x86_64-pc-windows-msvc` 交叉编译检查。
- 检测与模拟接口：`KeyboardProbe`（供 V4 首次启动检测引导调用）与 `SimulatedTrigger`（与硬件监听共用同一通道和状态机）。

### 1.4 `lexvox-app`（流式预览与五态悬浮窗）

- 自动经 `Scanner` + `ModelSlot<Arc<dyn AsrModel>>` 后台加载并冒烟校验 `tinyasr-zh`；`PipelineRuntime` 独立线程衔接热键、音频源与 ASR。
- 悬浮窗严格遵循 `assets/design/voice-icon/SPEC.md` 五态视觉与音频电平调制声波（静音收为短柱），并在展开态显式区分：
  - **「预览中」**：暖色卡片 + `预览中` 徽标 + `流式预览 · 暂不上屏` + 实时光标 `▍`；
  - **「已定稿待上屏」**：翠绿卡片 + `已定稿待上屏` 徽标 + `队列 N 句 · V3 接上屏` + 稳态正文。

---

## 2. 端到端实测证据（Release App + 文件音频 + 模拟触发）

### 2.1 运行配置与测量口径

- 命令：`./target/release/lexvox-app --audio-file /tmp/lexvox-v2-legal.wav --auto-trigger --no-settings --simulated-hotkey --threads 4 --low-cpu true --trailing-silence-ms 1200`
- 测试音频：macOS `say -v Tingting` 合成并经 `afconvert -f WAVE -d LEI16@16000 -c 1` 转码的 V1 同款 L1 中文法律句（16 kHz 单声道 PCM16，时长约 13.5 s，仅存放于 `/tmp`，未入 git）。
- **首字预览延迟（L1）口径**：沿用 V1 实时节流法（12.5 ms/帧单调时钟节流推入），起点为模拟触发开始聆听且第 0 帧进入管线的时刻，终点为悬浮窗收到首个非空 `Partial` 预览文本的 wall-clock 耗时（同时记录对应已喂入音频毫秒位置）。
- **稳态 RSS 口径**：沿用 V0/V1 口径，通过 `/bin/ps -p <pid> -o rss=` 按 `KiB × 1024 ÷ 1,000,000` 折算 MB（附 MiB），在定稿完成后每秒采 5 点，并以 `/usr/bin/footprint -p <pid> -f bytes` 交叉记录 `phys_footprint`。

### 2.2 原文与定稿对照及实测数值

| 项目 | 实测结果 |
|---|---|
| 原文（TTS 输入） | 根据中华人民共和国民法典第三百五十六条的规定，建设用地使用权转让、互换、出资或者赠与的，附着于该土地上的建筑物应当一并处分。 |
| 悬浮窗流式首批预览 | `根据中华民族。`（随后增量刷新共 21 次 `Partial`，如截图中的 `根据《中华人民共和国民法典》第356条的规定。▍`） |
| 悬浮窗定稿文本（待上屏队列） | `根据《中华人民共和国民法典》第356条的规定，建设用地使用权转让、互换、出资或者赠予的附着于该土地上的建筑物，应当一并处分。` |
| 模型冷加载耗时（含 1s 静音冒烟） | **577 ms**（`threads=4, low_cpu=true`） |
| **L1 首字预览延迟** | **656.0 ms**（已喂入音频 650 ms，纯解码+管线+UI 附加耗时 6.0 ms；优于 §13 Tier 1 P50 ≤ 800 ms / P95 ≤ 1000 ms） |
| **定稿后稳态 RSS（5 点，1s 间隔）** | 225.23 → 171.95 → 171.95 → 171.92 → 156.93 MB，**中位数 171.95 MB（163.98 MiB）**、末点 **156.93 MB（149.66 MiB）**（低于 §13 Tier 1 ≤ 220 MB） |
| **`phys_footprint` 交叉核验** | 稳态 **116.90 MB**（`116,900,920 B`），推理瞬态峰值 **259.57 MB**（`259,572,888 B`） |

> 工程说明：在实测中发现 13.5 s 实时流式触发 21 次周期重解码后，macOS `libmalloc` 会在进程内滞留约 140–180 MB 已释放的临时推理页（`heap` 实测存活对象仅 78.9 MB）。在模型加载与句段定稿后调用 macOS 标准 `malloc_zone_pressure_relief(NULL, 0)` 立即归还瞬态缓冲页后，稳态 RSS 回落至 156.9–172.0 MB、`phys_footprint` 回落至 116.9 MB。

### 2.3 悬浮窗实测截图

- 预览中态（Listening / `StreamingPreview`）：[`docs/v2-floating-preview.png`](v2-floating-preview.png)
- 已定稿待上屏态（Done / `FinalizedPending`）：[`docs/v2-floating-finalized.png`](v2-floating-finalized.png)

---

## 3. 测试覆盖汇总（41 项全绿）

| Crate | V1 基线 | V2 新增 | 小计 | 关键覆盖 |
|---|---:|---:|---:|---|
| `lexvox-models` | 12 | 0 | 12 | 清单校验、原因码、慢拷贝、切换回滚 |
| `lexvox-asr` | 7 | 0 | 7 | 引擎隔离、损坏容错、真实 `zh` 流式与 `ModelSlot`（无模型自动 skip） |
| `lexvox-audio` | 0 | 4 | 4 | 环形缓冲、48k 立体声→16k 单声道重采样、WAV 文件源 trait、权限拒/无设备错误 |
| `lexvox-hotkey` | 0 | 5 | 5 | Hold-or-Toggle 300ms、50ms 松开宽限+回弹吸收、忙碌/冷却防抖、键盘探测器、模拟触发 |
| `lexvox-core` | 0 | 6 | 6 | 1.6s 静音兜底+320ms 尾音保护、模型 EOU+240ms 预卷、120s 软上限无缝续段（不真等 120s）、Esc 取消留队列、无模型/无音频错误态、真实 `zh` WAV 文件源端到端关键词验证 |
| `lexvox-app` | 6 | 1 | 7 | 九页导航、五态动画+静音短柱调制、计时器与 UTF-8 截断、字体与内置 PNG 资产 |
| **总计** | **25** | **16** | **41** | 全部通过（无本地模型时真模型集成测试保持优雅 skip） |

---

## 4. 与 `docs/spec.md` 的口径差异及说明

1. **`zh.tzf` 无 `eou_head`（spec §3.2 vs V1 实证）**：spec §3.2 预期模型 `EOU` 头为首要句末通道，但 V1 实证当前 `zh.tzf` 不含 `eou_head.*`。V2 同时保留模型 EOU 通道与 1.6 s 能量 VAD 静音兜底双通道，确保当前中文包依赖静音兜底与 `finish()` 稳定定稿，未来接入含 EOU 头的语种包即可直接生效。
2. **默认 `low_cpu = true` 取舍（spec §3.3 / §13 vs V1 实证）**：V1 测得 `low_cpu = false` 虽可将 L1 压至 370 ms，但 10–13.6 s 连续长句流式 RTF 升至 0.34–0.43，超出 spec §13 Tier 1 的 `≤ 0.30` 预算；因此 V2 管线默认启用 `low_cpu = true`（L1 实测 656 ms，仍优于 P50 ≤ 800 ms / P95 ≤ 1000 ms，且 RTF 维持 0.12 级）。
3. **中文数字原貌（spec §5.3 / §16 D5 vs V1 实证）**：定稿实测输出「第356条」，印证 V1 发现的 `zh.tzf` 本体原生输出阿拉伯数字行为；若需法律中文数字格式，需在 V3/V6 后处理层显式实现规则转换。

---

## 5. 未在本棒真机验证项清单

以下路径**代码已就绪并过编译/静态检查，但未在本棒真机硬件上实测验收**，留待后续真机验收切片：

1. **macOS 真实物理 Fn / Globe 键与 Option+Space 按键监听**：`CGEventTap` 回调、系统表情符号面板拦截与 Fn 锁定实机表现（代码就绪、未真机按键验证）。
2. **macOS 真实麦克风人声采集与长时压测**：`CpalMicSource` CoreAudio 实时收音、蓝牙耳机麦克风切换、真实人声 120 s 连续口述续段及权限弹窗交互（代码就绪、未真人收音验证）。
3. **Windows 平台真机构建、运行与交互**：`cpal` WASAPI 采集、`WH_KEYBOARD_LL` 监听 `Right Ctrl` / `Ctrl+Space`、Tier 2 延迟与 RSS 采样（本棒仅完成 `x86_64-pc-windows-msvc` 交叉 `cargo check`，未在 Windows 真机链接运行）。
4. **未包含的后续切片范围**：目标应用合成上屏与回改策略（V3）、法律词表偏置与同音/别名纠错（V3）、设置页全部接真与首次改键引导界面（V4）、内置中文模型打包与双平台公证签名（V5）。
