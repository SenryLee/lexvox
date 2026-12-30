# LexVox V1 引擎接入与流式基准报告

- 日期：2026-12-29
- 分支：`feat/v0-scaffold`
- 测试机：macOS（Apple M1 Pro，`hw.perflevel0.physicalcpu = 8`，`hw.ncpu = 10`，arm64），Rust 1.95.0（`--release`）
- 运行命令：
  - `cargo run --release -p lexvox-asr --example bench_zh -- --threads 8 --repeats 3`
  - `cargo run --release -p lexvox-asr --example bench_zh -- --threads 8 --low-cpu --repeats 5 --skip-paced`
  - `cargo run --release -p lexvox-asr --example bench_zh -- --threads 1 --low-cpu --repeats 3 --skip-paced`
  - `cargo run --release -p lexvox-asr --example bench_zh -- --threads 4 --repeats 5 --skip-paced`

**结论先行：真实 TinyASR（API v10，Rust crate 直连）已接入 `lexvox-asr` 并在本机加载真实 `zh` 模型全链跑通。** 推荐档（`low_cpu=true`，1–8 线程）流式 RTF 为 **0.1189–0.2040（4.9–8.4× 实时）**、驻留稳态 RSS 为 **115.70–164.97 MB**，均优于 `docs/spec.md` §13 Tier 1 预算（RTF ≤0.30、识别中 RSS ≤220 MB）；实时推送 L1 首字延迟在默认 `low_cpu=false` 下为 **P50 370.4 ms / P95 377.1 ms**（`low_cpu=true` 时首字音频位置为 650 ms、纯解码 16–18 ms，合计约 666–668 ms，同样低于 P50 ≤800 ms / P95 ≤1000 ms 目标）。

> 局限声明：本基准音频全部由 macOS `say -v Tingting` 合成，仅用于引擎接通冒烟与性能基准，**不代表真人发音的正式 CER**；正式准确率验收按 `docs/spec.md` §14.2 留待真人法律样本集任务。

## 1. 锁定引擎与模型来源

### 1.1 上游引擎锁定

- 仓库：`https://github.com/dkaraush/tinyasr.git`
- 锁定提交（`Cargo.toml` `rev`）：`c2e03f26442ab2e4b9e14c3919a85eede2f86d84`
- Crate 版本：`tinyasr v0.1.0`，运行时 `tinyasr::version() == 10`（API v10，单语种会话）
- 许可证：Apache-2.0（零第三方依赖，`#![deny(unsafe_code)]`）
- 工程提醒：上游 git 仓库因历史包含二进制模型，完整 fetch 约 1.9 GB（`~/.cargo/git/db/tinyasr-*`）。后续 CI 与发布建议按 `docs/spec.md` §16 落地本地 vendor 或精简源码镜像。

### 1.2 中文模型包与校验

- 下载来源：`https://huggingface.co/TelegramMessenger/TinyASR`
- 锁定修订（HF commit）：`0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239`（单文件 URL 为 `https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models/<文件名>`）
- 本机开发目录：`~/Library/Application Support/LexVox/models/tinyasr-zh/`（遵循 `docs/spec.md` §4.5.1 用户模型目录，未入 git；已附合规 `manifest.json` 与 `SHA256SUMS`，可被 `lexvox-models` `Scanner` 校验并经 `ModelSlot::switch` 热切换）
- 许可证与署名要求（摘自 HF `README.md` 与 `LICENSE`）：
  - `tinyasr` 代码、`models/` 量化模型与 `checkpoints/` 权重：**Apache-2.0**
  - 训练语料：**YODAS v3**（ESPnet，**CC BY 3.0**，分发须保留署名）
  - 端点检测组件：**Silero VAD**（**MIT**）

| 文件 | 压缩大小 (bytes) | 解压大小 (bytes) | SHA-256（压缩文件） |
|---|---:|---:|---|
| `zh.tzf.gz` | 37,248,428 | 49,852,403 | `533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59` |
| `silero_vad.onnx.gz` | 1,936,861 | 2,204,103 | `4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13` |
| `tinylid.bin.gz` | 3,877,996 | 4,443,098 | `40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876` |
| `tinypar.tpar.gz` | 714,826 | 809,036 | `cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50` |
| **合计** | **43,778,111** (43.78 MB / 41.75 MiB) | **57,308,640** (57.31 MB / 54.65 MiB) | — |

### 1.3 `zh.tzf` 模型内部核查（对应 spec §6.6 / §15 V1）

- 格式与结构：`TZF6`，6 栈 Zipformer2，`chunk=32`（`chunk_ms = 640 ms`），支持 `zh-Hans` / `zh-Hant` 两变体。
- 参数量：795 个张量，总计 **74,564,284（74.56M）** 参数（INT4 56,160,000 + INT8 18,213,832 + F32 190,452）。
- EOU 头部核查：`zh.tzf` **不含 `eou_head.*` 张量**，因此流式会话中不产出 `AsrEvent::Eou`，句末提交依赖 1.6s 静音兜底、标点后多听 1.5s（`SURE`）或 `finish()`。
- 词表 ASCII 核查（spec §6.6 前提）：总词表 14,368（`shared=32` + `zh-Hans=7168` + `zh-Hant=7168`），其中 `zh-Hans` 槽位含 **178 个拉丁/ASCII BPE 子词**（如 `▁t`、`he`、`▁a`、`in`、`▁the`）与 6,941 个汉字词元，并非零拉丁词元；但是否能稳定解码句内英文专名仍须以 §14.2 真实录音样本验证，不推翻 D1 边界。

## 2. 性能基准实测

### 2.1 测量方法

- 测试音频：4 条由 `say -v Tingting` 生成并经 `afconvert -f WAVE -d LEI16@16000 -c 1` 转码的 16 kHz 单声道普通话法律句（时长 13.59s / 10.25s / 12.36s / 11.01s，合计 47.21s），去前导静音后按 spec §3.4 规格每帧 200 样本（12.5 ms）喂入，末尾附加 1.2s 静音触发停顿全上下文重解码，最后调用 `finish()` 定稿。
- 首字延迟（L1）：
  - **实时节流法**：按单调时钟每 12.5 ms 推送一帧，记录从第 0 帧开始到首次收到含 `Word` 的 `Partial`/`Commit` 事件的 wall-clock 耗时（每句 3 次，共 12 次）。
  - **非节流法**：无 sleep 连续推送，记录纯计算首字耗时与首次产出 `Word` 时已喂入的音频毫秒位置（每句 3–5 次，共 12–20 次）。
- RTF：严格按 `docs/spec.md` §13 与附录 C 定义 `RTF = 解码处理耗时 ÷ 音频时长`（`< 1` 为快于实时），并同时列出倒数（实时倍数 `音频时长 ÷ 解码耗时`）。另测离线全上下文二遍（`tinyasr::Transcription`，`beam=4`）作为对照。
- 稳态内存：通过 `/bin/ps -p <pid> -o rss=`（与 `docs/v0-verification.md` 一致，按 `KiB × 1024 ÷ 1,000,000` 折算 MB 并附 MiB）分别在加载前、加载后驻留、推理完成后每 1 秒连续采 5 点，并用 `/usr/bin/footprint -p <pid> -f bytes` 交叉核验 `phys_footprint`。

### 2.2 汇总数据（Apple M1 Pro，release）

- 模型加载耗时（流式解压 `.tzf.gz` 到临时文件 + `Models::load_file` + `tinypar`）：**349.4–383.7 ms**；1 秒静音预热：**61.1–85.7 ms**。
- 空进程基线 RSS：**1.85–1.88 MB**；模型加载驻留（未推理）RSS：**85.02–88.08 MB**（81.08–84.00 MiB）。

| 配置 | 首字音频位置 | 非节流首字解码 P50 / P95 | 实时节流 L1 首字 P50 / P95 (n) | 流式 RTF (`proc/audio`) | 实时倍数 (`audio/proc`) | 离线二遍 RTF | 推理后稳态 RSS 中位 / 峰值 | `phys_footprint` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `threads=8, low_cpu=true`（推荐） | 650 ms | 16.2 / 19.1 ms | ~666 ms（估算） | **0.1189** | **8.4×** | 0.0200 (50.0×) | 164.97 / 178.96 MB | 91.03 MB |
| `threads=1, low_cpu=true` | 650 ms | 17.8 / 18.1 ms | ~668 ms（估算） | **0.2040** | **4.9×** | 0.0334 (29.9×) | **115.70 / 144.97 MB** | 101.50 MB |
| `threads=8, low_cpu=false` | 325 ms | 26.6 / 35.5 ms | **370.4 / 377.1 ms** (12) | 0.3962（实时态 0.4174） | 2.5×（实时态 2.4×） | 0.0262 (38.2×) | 166.13 / 192.76 MB | 127.96 MB |
| `threads=4, low_cpu=false` | 325 ms | 18.8 / 34.6 ms | 未测 | 0.3427 | 2.9× | 未测 | 127.65 / 143.75 MB | 142.97 MB |
| `threads=1, low_cpu=false` | 325 ms | 20.9 / 26.4 ms | 未测 | 0.4330 | 2.3× | 未测 | 未采 | 未采 |

> 说明：`low_cpu=false` 下流式 RTF 超过 §13 Tier 1 的 `≤0.30` 目标，原因是 `zh.tzf` 无 EOU 头导致 10–13.6s 连续长句在 `REFRESH=320ms` 下触发 30–37 次全上下文重解码（O(N²) 累积）；开启 `low_cpu=true` 将周期重解码间隔拉至 640 ms 后，流式 RTF 降至 0.1189（8 核）/ 0.2040（单核），且定稿文本与 `low_cpu=false` 完全一致。基准进程为纯 CLI，不含 egui；叠加 V0/G1 空壳 RSS（中位 38.90 MB）后，单核至 4 核稳态预计约 155–170 MB，仍低于 220 MB 上限，实际合体数值待 V3/V4 联调复测。

## 3. 中文法律句转写对照（macOS `say -v Tingting` 冒烟）

| 编号 | 原文 | 流式首批（`low_cpu=false` / `low_cpu=true`） | 流式定稿（`finish` Commit） | 离线二遍（`Transcription`） |
|---|---|---|---|---|
| L1 | 根据中华人民共和国民法典第三百五十六条的规定，建设用地使用权转让、互换、出资或者赠与的，附着于该土地上的建筑物应当一并处分。 | 根据。 / 根据中华民族。 | 根据《中华人民共和国民法典》第356条的规定，建设用地使用权转让、互换、出资或者赠予的附着于该土地上的建筑物，应当一并处分。 | 与流式定稿逐字一致 |
| L2 | 被告应当于本判决生效之日起十日内，向原告支付违约金人民币五万元整，并承担本案全部诉讼费用。 | 被告知。 / 被告应该是。 | 被告应当与本判决生效之日起十日内，向原告支付违约金人民币5万元整，并承担本案全部诉讼费用。 | 与流式定稿逐字一致 |
| L3 | 当事人对已经发生法律效力的判决、裁定，认为有错误的，可以向上一级人民法院申请再审，但不停止判决、裁定的执行。 | 当时。 / 当事人提醒他。 | 当事人对已经发生法律效力的判决，裁定认为有错误的，可以向上一级人民法院申请再审，但不停止判决裁定的执行。 | 与流式定稿逐字一致 |
| L4 | 原告提交的证据不足以证明双方存在书面借款合同关系，依照民事诉讼法的相关规定，驳回原告的诉讼请求。 | 原告。 / 原告提前提醒。 | 原告提交的证据不足，已证明双方存在书面借款合同关系，依照民事诉讼法的相关规定，驳回原告的诉讼请求。 | 与流式定稿逐字一致 |

## 4. 简报与 Spec 口径差异及关键实证发现

1. **RTF 公式口径冲突（简报 vs spec）**：简报括号写作「处理音频时长/实际耗时」（实为实时倍数，越大越快），而 `docs/spec.md` §13 与附录 C 明确定义 `RTF = 处理时长 ÷ 音频时长`（`<1` 快于实时，Tier 1 ≤0.30）。本报告以 spec 为准并同时标注实时倍数。
2. **首字 640 ms 物理下限细节（spec §3.3）**：`zh.tzf` 的流式 chunk 确实是 640 ms（`chunk=32`），但 `tinyasr` v10 `Session` 在 `low_cpu=false` 下因 `REFRESH=5120`（320 ms）周期重解码会在 **325 ms** 音频处先产出 `Partial.open`（首批多为试探性 2–3 字，如「被告知」「当时」）；开启 `low_cpu=true` 后才对齐 650 ms。
3. **中文数字原貌假设与模型实际行为（spec §5.3 / §16 D5）**：spec 假设关闭数字归一后可保留「第三百五十六条」「五万元整」汉字原貌；实测 `zh.tzf` 模型本体直接输出阿拉伯数字「第356条」「人民币5万元整」（仅「十日内」保留汉字）。后续 V6 若需强制法律中文数字格式，须增加反向中文数字规则而非仅关 ITN。
4. **`zh.tzf` 无 EOU 头（spec §3.2）**：实测该包不含 `eou_head.*`，句中不会触发 EOU 事件；后续 V3/V7 切句需以 1.6s 静音兜底与 `finish()` 为主路径。
5. **同音误识样本特征**：TTS 冒烟已暴露「赠与→赠予」「于本判决→与本判决」「不足以证明→不足，已证明」与顿号丢失，直接对应 V2/V6 法律词表偏置与同音纠错目标。
6. **未完成与后续范围**：本棒未下载 `yue`/`en-es-it-pt` 包（按约束不下载无关模型），故 §15 V1 中的三包载入对比与真人样本流式 vs 二遍正式 CER 差距留待后续对应切片与 §14.2 样本集任务。
