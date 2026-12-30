# 第三方许可与归属声明 / Third-Party Notices & Attributions

法锤语音输入法（LexVox）本体源码以 [Apache License 2.0](../LICENSE) 发布。本项目构建与安装包内包含或依赖以下第三方引擎、语音模型、训练语料署名、开源法律词库与 Rust 依赖库，特此逐项归属声明。

---

## 1. 语音识别引擎与模型（TinyASR & 关联组件）

### 1.1 TinyASR 识别引擎（Rust crate）
- **作者 / 维护方**：dkaraush / TelegramMessenger
- **源码仓库**：https://github.com/dkaraush/tinyasr
- **锁定提交（rev）**：`c2e03f26442ab2e4b9e14c3919a85eede2f86d84`（`tinyasr v0.1.0`，API v10）
- **许可证**：**Apache-2.0**（原文核查自上游仓库 `LICENSE`）

### 1.2 TinyASR 中文量化模型包（`tinyasr-zh`）
- **发布方**：TelegramMessenger / dkaraush
- **模型仓库**：https://huggingface.co/TelegramMessenger/TinyASR
- **锁定修订（rev）**：`0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239`
- **随安装包分发的校验文件**（合计 43,778,111 字节）：
  - `zh.tzf.gz`（SHA-256: `533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59`）
  - `silero_vad.onnx.gz`（SHA-256: `4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13`）
  - `tinylid.bin.gz`（SHA-256: `40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876`）
  - `tinypar.tpar.gz`（SHA-256: `cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50`）
- **许可证**：**Apache-2.0**（上游 HF `LICENSE` 与 `README.md` 明确声明 `models/` 量化模型与 `checkpoints/` 权重均采用 Apache-2.0，允许随安装包再分发，须保留许可与语料署名）

### 1.3 声学模型训练语料署名（YODAS v3）
- **来源**：ESPnet / YODAS v3（https://huggingface.co/datasets/espnet/yodas3）
- **许可证**：**CC BY 3.0**（https://creativecommons.org/licenses/by/3.0/）
- **说明**：TinyASR 声学模型主要基于 YODAS v3 语料训练，依上游要求保留本归属声明。

### 1.4 语音活动检测组件（Silero VAD）
- **来源**：https://github.com/snakers4/silero-vad（对应模型文件 `silero_vad.onnx.gz`）
- **许可证**：**MIT**

---

## 2. 内置法律词库（CC BY 4.0 必须署名）

### 中国法律词条集 · `chinese-legal-terms`
- **作者**：**SenryLee**（https://github.com/SenryLee）
- **来源仓库**：https://github.com/SenryLee/chinese-legal-terms
- **锁定提交（commit）**：`37352d1779674a19acf97bac227286ad1d35d42f`
- **词条规模**：23,762 条法律专业词汇，覆盖 17 个法律板块
- **许可证**：**Creative Commons Attribution 4.0 International (CC BY 4.0)**
  - 完整许可正文见仓库内 [`assets/lexicon/LICENSE`](../assets/lexicon/LICENSE)
  - 原作者署名声明见 [`assets/lexicon/NOTICE`](../assets/lexicon/NOTICE)
- **本项目所作修改说明（依 CC BY 4.0 要求明示）**：
  - 构建期通过 `scripts/sync-legal-terms.py` 对上游词条去重并编译为紧凑索引 [`assets/lexicon/legal-terms.tsv`](../assets/lexicon/legal-terms.tsv)；
  - 运行期在词表之上叠加可审计的法定规范词形纠错与法律条号数字还原规则（例如法律语境下「赠予 → 赠与」、「第356条 → 第三百五十六条」），用户可在设置页单独关闭或通过禁用词黑名单覆盖。

---

## 3. 直接 Rust 依赖清单（依据 `Cargo.lock` 与各 crate `Cargo.toml` 核实）

| Crate | 锁定版本 | 许可证 | 用途说明 | 上游链接 |
|---|---:|---|---|---|
| `tinyasr` | `0.1.0` (`c2e03f2`) | Apache-2.0 | 全本地流式语音识别引擎（API v10） | https://github.com/dkaraush/tinyasr |
| `pinyin` | `0.11.0` | MIT | 汉字转拼音（法律词表同音/近音索引构建） | https://github.com/mozillazg/rust-pinyin |
| `eframe` | `0.33.3` | MIT OR Apache-2.0 | 跨平台原生桌面窗口与 `egui` 渲染宿主 | https://github.com/emilk/egui |
| `cpal` | `0.15.3` | Apache-2.0 | 跨平台音频采集（CoreAudio / WASAPI） | https://github.com/RustAudio/cpal |
| `tray-icon` | `0.21.3` | MIT OR Apache-2.0 | 系统菜单栏 / 任务栏常驻托盘图标与菜单 | https://github.com/tauri-apps/tray-icon |
| `serde` | `1.0.230` | MIT OR Apache-2.0 | 配置、模型清单与审计记录序列化框架 | https://github.com/serde-rs/serde |
| `serde_json` | `1.0.157` | MIT OR Apache-2.0 | JSON 配置与 `manifest.json` 读写 | https://github.com/serde-rs/json |
| `sha2` | `0.10.9` | MIT OR Apache-2.0 | 模型包文件 SHA-256 完整性校验 | https://github.com/RustCrypto/hashes |
| `flate2` | `1.2.0` | MIT OR Apache-2.0 | `.gz` 模型包流式解压与读取 | https://github.com/rust-lang/flate2-rs |
| `memmap2` | `0.9.12` | MIT OR Apache-2.0 | macOS 系统字体零拷贝内存映射 | https://github.com/RazrFalcon/memmap2-rs |
| `png` | `0.17.16` | MIT OR Apache-2.0 | 托盘与品牌 PNG 像素图标解码 | https://github.com/image-rs/image-png |
| `semver` | `1.0.28` | MIT OR Apache-2.0 | 模型 `engine_version_range` 语义化版本校验 | https://github.com/dtolnay/semver |
| `walkdir` | `2.5.1` | Unlicense OR MIT | 用户模型目录递归扫描与安全检查 | https://github.com/BurntSushi/walkdir |
| `tempfile` | `3.27.0` | MIT OR Apache-2.0 | 临时解压文件与测试夹具隔离 | https://github.com/Stebalien/tempfile |

> 主要基础框架说明：本项目界面与图形渲染基于 `egui` / `eframe`（MIT OR Apache-2.0），跨平台麦克风音频采集基于 `cpal`（Apache-2.0），系统托盘基于 `tray-icon`（MIT OR Apache-2.0）。完整传递依赖树详见根目录 [`Cargo.lock`](../Cargo.lock)。
