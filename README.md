<div align="center">

<img src="assets/design/logo/a-mascot-512.png" alt="LexVox 法锤语音输入法" width="96" />

# 法锤语音输入法 · LexVox

**本地离线、面向法律场景的实时语音输入**

**简体中文** | [English](README.en.md)

[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)
[![Release](https://img.shields.io/badge/Release-v0.1.5-crimson.svg)](https://github.com/SenryLee/lexvox/releases/tag/v0.1.5)
[![Platform](https://img.shields.io/badge/macOS-arm64%20%E5%8F%AF%E8%AF%95%E7%94%A8-success.svg)](#安装)
[![Windows](https://img.shields.io/badge/Windows-x64%20%E5%AE%9E%E9%AA%8C%E6%9E%84%E5%BB%BA-orange.svg)](#安装)

</div>

> [!NOTE]
> **版本状态说明（v0.1.5 初期探索版）**：**macOS（Apple Silicon）已可日常试用**；**Windows 版为 GitHub Actions 云端实验构建，尚未在 Windows 真机验证**。本项目仍在早期迭代阶段，后续将持续改进识别准确率、双平台正规签名公证与更多语种支持（详见[路线图](#路线图)）。

---

## 界面预览

| 像素法槌品牌形象 | 设置页（聆听与触发键） | 识别与模型（开箱即用内置中文包） |
| :---: | :---: | :---: |
| ![品牌形象](assets/design/logo/preview.png) | ![设置页总览](docs/v4-settings-overview.png) | ![内置模型开箱加载](docs/v5-clean-home-models.png) |

---

## 核心功能

- **全局快捷键触发**：macOS 默认 `Fn / Globe`（同时监听备用键 `Option + Space`，可选单键 `Right Option`），Windows 实验默认 `Right Ctrl` / `Ctrl + Space`；支持短按锁定、长按松手停（300 ms 判定）与单模式切换。
- **说话时段底部机器人动画**：基于红白像素法槌机器人五态动画（待机 / 聆听声波律动 / 处理中 / 开心完成 / 错误警示），**仅在说话时段于屏幕下方居中（避让 Dock）出现**；完成气泡约 1.2 秒后自动收起并整窗隐藏，空闲时画面零常驻图标。
- **光标处直接流式输入**：取消大预览浮窗，识别结果经最小差量合批直接写入当前聚焦输入框光标处；定稿后在本会话区间内原位完成纠错替换，切窗或手工移动光标时立即熔断保护不串扰。
- **法律专业词库纠错与条号还原**：内置 23,762 条法律专业词汇（17 个板块），支持 32 短语解码偏置、同音/近音法律词纠错（如「赠予 → 赠与」）与法定条号还原（「第356条 → 第三百五十六条」），金额/日期/案号保持原貌；内置保守型三档口语整理（关闭 / 轻度推荐 / 标准）自动清理「嗯/呃/那个」与口吃叠字。
- **自定义词表与英文专名别名**：支持新增/导入/导出个人自定义词条（优先级高于内置词库）、禁用词黑名单及已登记英文专名别名还原。
- **模型热拔插**：安装包内置中文普通话模型（`tinyasr-zh`），断网零下载开箱即用；将粤语、英语等 TinyASR 兼容模型包放入用户模型目录，1 秒稳定校验后即可免重装、免重启热切换。
- **隐私优先与可控缓存**：录音缓存默认关闭（不落盘、不上传）；自主开启后可自定义存储目录与按天数/容量/条数/退出清理规则，所有纠错变更均保留四阶段本地审计记录。
- **九页原生设置中心**：通用、聆听（含一页三步权限清单）、识别与模型、词表、输入与上屏、录音时长、缓存与历史、高级（含热键原始事件诊断面板）、关于全部接通持久化。

---

## 实测优势

> 以下实测数据均采集自 **Apple M1 Pro（macOS arm64，release 构建）**，详细过程见 [v1-benchmark.md](docs/v1-benchmark.md) 与 [v5-hotfix-0.1.5-report.md](docs/v5-hotfix-0.1.5-report.md)。

- **100% 全本地离线隐私**：语音采集、声学解码、法律词表纠错与审计全部在本机完成，无任何云端 API 请求。
- **常驻内存极低**：模型热加载静置 60 秒物理内存 `phys_footprint` 约 **119 MB**（`RSS 71.3 MB`）；纯待机（未加载模型）约 **60 MB**；聆听与流式识别峰值 **156–159 MB**（低于 220 MB 预算）。
- **静置耗电趋近于零**：全链路事件驱动、取消光标轮询并隐藏空闲窗口；实测连续静置 60 秒 CPU 时间增量仅 **0.16 秒**（均值 **0.26% CPU**，空闲唤醒 `IDLEW = 0/s`，`pmset` 零防休眠断言）。
- **按键响应与流式延迟低**：热机待机按键到进入聆听首帧实测约 **7.5–7.9 ms**；流式首字输出约 **0.37–0.66 秒**（`low_cpu=false` 基准约 `370 ms`，默认省电档 `low_cpu=true` 按 640 ms 帧步进实测 `654–659 ms`，RTF `0.10–0.14`）。
- **可审计的法律纠错与零误伤**：轻声 `-20 dB` 评测集 CER 由 `24.72%` 降至 `19.21%`（神经音色 `Tingting` 去标 `1.25%`）；推荐「轻度」口语整理清除率 **92.0%**，同时 60 句 + 40 句干净法律对照组误改率均为 **0.00%**。
- **Rust 单二进制原生实现**：无 Python / Electron / Docker 运行时依赖，启动即用。

---

## 当前限制与已知不足

为避免误导，以下限制均按实情列出：

1. **初期探索版本**：`v0.1.5` 处于早期打磨阶段，尚未经历大规模跨机型长期稳定性验证。
2. **不支持句内中英混说**：首版采用单语种会话模型；已登记在「英文专名别名」表的专名（如框架/产品名）可在定稿时还原，未登记的句内英文可能被音译成汉字，需手动修改。
3. **内置仅含普通话**：安装包默认内置普通话模型（简/繁）；粤语、英语需自行获取对应 TinyASR 模型包放入用户模型目录热加载，且不同语种模型的准确率口径存在差异。
4. **macOS 未正规签名公证**：当前为本地 `ad-hoc` 签名，未接入 Apple Developer ID 与公证。**首次打开可能需右键 → 打开绕过 Gatekeeper，且每次升级新版本因二进制签名哈希（CDHash）变化，需在系统设置重勾一次权限**（根治需接入 Apple Developer Program，已列入路线图）。
5. **Windows 版未经真机验证**：Windows 构建由 GitHub Actions 云端编译生成，键位钩子（`WH_KEYBOARD_LL`）、文本注入（`SendInput`）与音频采集路径均属**实验实现**，尚未在实体 Windows 机器上运行测试。
6. **未接入大语言模型润色**：当前口语清理（填充词/口吃去重）与法律纠错均为保守型规则引擎实现（另提供本地自定义 hook 脚本入口，默认关闭），不具备 LLM 级语篇重写能力。
7. **部分第三方键盘 Fn 兼容性**：个别外接键盘在 macOS 上不会向系统发送标准 `Fn` 键事件；内置「高级 → 权限与诊断」面板可实时查看物理按键原始计数，并支持一键切换至 `Option + Space` 或 `Right Option`。
8. **远场噪声与方言口音衰减**：74M INT4 轻量模型在远场收音、嘈杂背景、较重方言口音或极快语速下识别准确率会明显下降；仓库附带 10 句真人法律朗读评测稿 [`docs/human-cer-reading-script.md`](docs/human-cer-reading-script.md) 供实地采测真实 CER。

---

## 安装

### macOS（Apple Silicon，日常试用）

1. 前往 [GitHub Releases](https://github.com/SenryLee/lexvox/releases/tag/v0.1.5) 下载 **`LexVox-0.1.5-macos-arm64.dmg`**（或 `.zip`）。
2. 双击 `.dmg`，将 **`LexVox.app`** 拖入「应用程序（`/Applications`）」（升级覆盖时请先完全退出旧版并选择替换）。
3. 首次启动请从 `/Applications/LexVox.app` **右键 → 打开**（因未公证，直接双击会被 Gatekeeper 提示）。
4. 打开设置页「聆听 → 系统权限清单」，按顺序授予以下 **3 项系统权限**后重启一次应用：
   - **麦克风权限**：采集本地语音输入，拒绝后无法录音并立即报错。
   - **辅助功能权限**：向当前聚焦输入框光标处流式键入文字（未授时定稿自动降级写入系统剪贴板供 `Cmd+V` 粘贴）。
   - **输入监控权限**：在任意前台应用中监听全局触发键（`Fn` / `Option + Space`），未授时切到其他应用按键无响应。
   - *升级提示*：若系统列表已勾选旧版 `LexVox` 但应用仍提示未授权（旧版 CDHash 残留），请选中旧条目点左下角 **`−`** 彻底删除，再点 **`+`** 重新添加 `/Applications/LexVox.app` 并重启。

### Windows x64（实验构建，未经真机验证）

1. 前往 [GitHub Releases](https://github.com/SenryLee/lexvox/releases/tag/v0.1.5) 下载 **`LexVox-0.1.5-windows-x64.zip`**。
2. 解压至任意本地目录（保持 `lexvox-app.exe` 与同级 `models\builtin\` 目录结构完整），双击运行 `lexvox-app.exe`。
3. *风险提示*：该构建为未签名实验版，可能触发 Windows SmartScreen 或杀毒软件误报，且尚未在真实 Windows 设备验证热键与上屏兼容性。

---

## 使用指南

- **触发键与说话节奏**：
  - 默认「混合模式」（300 ms 阈值）：**按住说话、松手即停**；**短按一下锁定持续聆听**，说完再短按一次结束。
  - 说话停顿超过 `1.6 s` 或松手后自动定稿并原位完成法律纠错与口语整理。
- **底部像素机器人五态语义**（仅说话时段于屏幕下方居中出现，空闲彻底隐藏）：
  - **聆听中**：红白法槌机器人轻微律动，两侧红白声波条随音量起伏；
  - **处理中**：思考眼神与三点脉冲，正在完成二遍定稿与纠错；
  - **已完成**：弯眼开心表情 + 右侧贴身弹出「完成」气泡，约 `1.2 秒` 后自动收起并整窗消失；
  - **出错**：警示眼神 + 贴身错误气泡展示真实原因，点击 `×` 可关闭并将记录转入「高级」诊断页留痕。
- **模型文件夹默认路径**（放入含 `manifest.json` 的兼容 TinyASR 模型包即可免重启热拔插）：
  - **macOS**：`~/Library/Application Support/LexVox/models`
  - **Windows**：`%LOCALAPPDATA%\LexVox\models`
- **自定义词表与口语整理入口**：点击右上角托盘图标 →「设置」→「词表」，顶部可直接切换「口语整理强度（关闭 / 轻度推荐 / 标准）」，下方可管理自定义中文法律词条、英文专名别名、禁用词黑名单与 JSON/TXT 批量导入导出。

---

## 从源码构建

### 前置条件
- 已安装 [rustup](https://rustup.rs/) 与支持 **Rust 2024 edition** 的稳定版工具链（测试使用 Rust 1.95+）；
- macOS 需 Xcode Command Line Tools；Windows 需 Visual Studio Build Tools（MSVC）。

### 常用命令

```bash
# 运行全工作区单元测试与集成测试（当前 95 项）
cargo test --workspace

# 静态检查（零警告）
cargo clippy --workspace --all-targets -- -D warnings

# 编译 Release 二进制
cargo build --release -p lexvox-app
```

### 打包安装包
- **macOS（内置校验 `tinyasr-zh` 模型并输出 `.dmg` / `.zip`）**：
  ```bash
  # 先将已校验的 tinyasr-zh 4 文件置于默认目录或通过环境变量指定
  LEXVOX_BUILTIN_MODEL_DIR="/path/to/tinyasr-zh" ./scripts/package-macos.sh
  ```
- **Windows**：
  - 推荐使用本仓库 [`.github/workflows/release.yml`](.github/workflows/release.yml) 在 GitHub Actions `windows-latest` 云端自动编译打包；
  - 本地 Windows（MSVC）可直接执行 `cargo build --release -p lexvox-app`（条件编译 `#[cfg(windows)]` 自动启用 WASAPI、`WH_KEYBOARD_LL` 与 `SendInput` 路径）。

---

## 项目结构

本仓库为 9-crate Rust Workspace：

| Crate | 职责 |
|---|---|
| [`crates/lexvox-app`](crates/lexvox-app) | 原生托盘、底部居中像素机器人指示窗与九页 `egui`/`eframe` 设置中心 |
| [`crates/lexvox-core`](crates/lexvox-core) | 听写会话状态机、双通道 VAD 端点、最小差量节流流式调度与自适应闲置退避 |
| [`crates/lexvox-asr`](crates/lexvox-asr) | TinyASR API v10 直连适配层、单语种流式会话与引擎隔离抽象 |
| [`crates/lexvox-models`](crates/lexvox-models) | 内置/用户双目录扫描、SHA-256 清单校验、9 原因码与原子切换回滚 |
| [`crates/lexvox-audio`](crates/lexvox-audio) | `cpal` 麦克风采集、重采样、`StreamingAgc` 流式增益、环形缓冲与 WAV 文件源 |
| [`crates/lexvox-hotkey`](crates/lexvox-hotkey) | 混合/按住/切换热键状态机、无锁原始事件诊断日志与 macOS/Windows 钩子 |
| [`crates/lexvox-inject`](crates/lexvox-inject) | 本会话已插入区间追踪、跨平台光标流式直入、安全熔断、密码框拦截与剪贴板降级 |
| [`crates/lexvox-lexicon`](crates/lexvox-lexicon) | 23,762 词内置法律词库、32 短语偏置、同音/英文别名纠错、条号还原与 P6 口语整理 |
| [`crates/lexvox-store`](crates/lexvox-store) | 配置持久化与损坏恢复、用户词表/黑名单、五维缓存清理与脱敏诊断日志 |

---

## 路线图

- [ ] **Apple Developer ID 签名与公证**：接入正式开发者证书与 `notarytool` 公证，根治升级重授权限与 Gatekeeper 拦截
- [ ] **Windows 真机验收与安装包完善**：在实体 Windows 设备上完成 WASAPI、全局热键、UIPI/密码框与上屏真机验证及签名
- [ ] **句内中英混说能力研究**：基于架构规格书评估轻量化多语种或双阶段混说路线
- [ ] **真人法律样本 CER 基线**：基于 [`docs/human-cer-reading-script.md`](docs/human-cer-reading-script.md) 采集真实人声评测集并持续迭代精度
- [ ] **更多模型热拔插适配**：验证并完善粤语（`yue`）、英语等模型包一键配置与语种快切体验

---

## 许可与致谢

- 本项目源码以 **[Apache License 2.0](LICENSE)** 开源，与上游 TinyASR 引擎及量化模型权重许可保持一致。
- 完整的第三方组件、模型训练语料与开源词库署名清单见 **[`docs/THIRD_PARTY_NOTICES.md`](docs/THIRD_PARTY_NOTICES.md)**，核心致谢包括：
  - **[TinyASR](https://github.com/dkaraush/tinyasr)**（`c2e03f2`，Apache-2.0）及 Hugging Face **[TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR)** 中文量化模型（`0b8ad96`，Apache-2.0；训练语料 [YODAS v3](https://huggingface.co/datasets/espnet/yodas3) CC BY 3.0；[Silero VAD](https://github.com/snakers4/silero-vad) MIT）；
  - **[chinese-legal-terms](https://github.com/SenryLee/chinese-legal-terms)**（作者 **SenryLee**，23,762 条中国法律词条，**[CC BY 4.0](assets/lexicon/LICENSE)**，详见 [`assets/lexicon/NOTICE`](assets/lexicon/NOTICE)）；
  - [`egui` / `eframe`](https://github.com/emilk/egui)、[`cpal`](https://github.com/RustAudio/cpal)、[`tray-icon`](https://github.com/tauri-apps/tray-icon) 与 [`rust-pinyin`](https://github.com/mozillazg/rust-pinyin) 等优秀 Rust 生态项目。
