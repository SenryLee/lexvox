# LexVox 项目状态（PROJECT_STATE）

> 跨对话事实源：任何新对话/新会话动手前先读本文件，再读 `docs/spec.md`（定稿 v1.0）。本文件亦记录 2026-12-30 负责人真机实测后的产品形态方向变更（`docs/spec.md` 定稿正文保持不改，冲突以最新负责人拍板为准）。

- 最后更新：2026-12-30
- 应用版本：**`0.1.5`**（workspace 单一来源，见 `Cargo.toml` 与 `CHANGELOG.md`）
- 当前阶段：**v0.1.5 已正式公开发布至 GitHub（[`v0.1.5` Release](https://github.com/SenryLee/lexvox/releases/tag/v0.1.5)）**。已完成 Apache-2.0 许可核查落盘（`LICENSE` + `docs/THIRD_PARTY_NOTICES.md`）、中英双语说明文档（`README.md` / `README.en.md`）、GitHub Actions 双平台构建（`macos-latest` 与 `windows-latest` 在 Run `#52757945284` 均成功）以及 `main` 合并、打 tag `v0.1.5` 与 Release 资产上传（macOS DMG/ZIP + Windows 实验 ZIP）。前期冻结 `0.1.4` 授权态基线实测与 `0.1.5` 全量抛光优化口径不变：
  1. **形态变更（2026-12-30 负责人最新拍板，取代 `spec §7.2` 原两段式浮窗与原 P3 光标跟随）**：取消大预览浮窗与独立「已完成」窗口，并彻底取消光标跟随及一切 `AXObserver`/光标轮询；改为**仅在说话时段（聆听 / 处理中 / 完成气泡 1.2s / 出错）于屏幕下方居中避让 Dock（距底边 `96px`）显示 `44×44` 红白像素法槌机器人**，完成气泡约 `1.2s` 自动收起并整窗隐藏，空闲时画面零常驻图标；文本直接在目标输入框光标处最小差量流式生长，定稿后于本会话区间内原位完成法律纠错与口语整理。
  2. **常驻内存与耗电极致优化**：60 秒连续静置 CPU 增量从 `0.1.4` 的 `+2.11s`（均值 `3.4%`）压降至 **`+0.16s`（均值 `0.26%`，`-92.4%`）**，`IDLEW` 从 `8/s` 降至 **`0/s`**，`CSW` 降 `-94.4%`，`pmset` 零防休眠断言；热待机 60s `phys_footprint` **`119 MB`**（`RSS 71.3 MB`），聆听识别峰值 **`156–159 MB`**（远低于 `spec §13` `220 MB` 预算）；热机按键到聆听首帧 **`7.5–7.9 ms`**。
  3. **精度与 P6 保守型口语整理**：`beam=8` + `StreamingAgc` 使轻声 `-20dB` 整句 CER 由 `24.72%` 降至 **`19.21%`（`-5.51%`）**，60 句法律干净句误改率 **`0.00%`**；新增三档口语整理（关闭 / **轻度（推荐）** / 标准），轻度档填充词/口吃清除率 **`92.0%`** 且 40 句高风险法律干净句误改 **`0/40（0.00%）`**。
  4. **门禁与公开发布产物**：全工作区 **95 项测试全绿**（超 91 基线 +4 项）、`clippy -D warnings` 与 `x86_64-pc-windows-msvc` 交叉检查零警告、「待推出」/光标轮询/电源断言检索零命中；GitHub Release `v0.1.5`（https://github.com/SenryLee/lexvox/releases/tag/v0.1.5 ）已上线 `LexVox-0.1.5-macos-arm64.dmg`（49.68 MB，`CDHash=9591d931...`）、`LexVox-0.1.5-macos-arm64.zip`（48.21 MB）与 `LexVox-0.1.5-windows-x64.zip`（47.89 MB，Windows 云端实验构建未经真机验证）。详见 [v0.1.5 发布报告](docs/v0.1.5-release-publish-report.md) 与 [v0.1.4 基线与 v0.1.5 抛光报告](docs/v5-hotfix-0.1.5-report.md)。
- 仓库：https://github.com/SenryLee/lexvox（公开仓，`origin/main` 已推送并打 tag `v0.1.5`）。

## 1. 项目概览与 2026-12-30 形态演进口径

法锤语音输入法（LexVox）：Rust 实现、macOS 与 Windows 双平台、**全本地**的实时语音输入工具。不走云端识别；按压/按住触发键说话，文本直接流式输入至当前对话框光标处。首版面向法律从业者：集成自有词库 chinese-legal-terms（23,762 词，CC BY 4.0）+ 用户自建词表，法律术语优先识别；支持普通话（内置默认包，断网零下载可用）、粤语、英语（单语种会话经模型文件夹热拔插启用）。

核心口径（`docs/spec.md` 定稿正本不改；以下含 2026-12-30 负责人拍板演进）：

- 引擎：TinyASR（Rust crate 直连，INT4 模型，锁 rev `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`，API v10）。
- 形态（**2026-12-30 负责人方向变更，取代 `spec §7.2` 原两段式预览与已上屏不回改**）：
  - 取消大预览浮窗与独立「已完成」窗口；仅在说话时段（聆听/处理/1.2s 完成气泡/出错）于聚焦显示器**屏幕下方居中避让 Dock（`96px`）**显示 `44×44` 红白像素法槌机器人，空闲时彻底隐藏不常驻视觉；
  - partial 结果经 `140ms` 合批节流与 `2` 字不稳定尾缓冲后，通过最小差量直接在聚焦输入框光标处增量生长；定稿后在本会话已插入区间内原位完成法律纠错、条号还原与 P6 保守口语整理；用户切窗、手工移动光标或遇密码框时立即安全收尾不串扰。
  - 已知聊天类输入框竞态风险：用户若在定稿纠错落地前最后一瞬按回车发送，可能发出未纠错原文；策略为仅对本会话区间做最后一次替换，一旦焦点/选区异常立即放弃回改不伤新文本。
- **首版不支持句内中英混杂**；兜底只有句边界语种切换（单活动模型串行换包）与已登记英文专名别名纠错层。
- 模型热拔插：用户模型文件夹放模型 → 自动发现 → 校验 → 可启用；默认中文模型随安装包封装；来源优先级遵 spec §4.4 / §4.5.1 为 **用户目录有效模型 > 内置模型**，无效或缺失用户包不阻挡内置回退。
- 内存与耗电极致优化：单活动模型常驻，60s 静置 CPU 均值 `0.26%`、`IDLEW=0/s`、热待机 `phys_footprint 119 MB`（`RSS 71.3 MB`），识别峰值 `156–159 MB`（≤ `220 MB` 预算）。

## 2. 功能完成度与验证状态矩阵（v0.1.5 收口态）

状态口径严格区分三类：**已实现并实测** / **代码就绪未真机验** / **待负责人一次性复核**。

| 模块 / 功能 | 状态 | 依据与说明 |
|---|---|---|
| 9-crate Rust workspace 与平台抽象（`v0.1.5`） | **已实现并实测** | **95 项测试全绿**、`clippy -D warnings` 零警告、`x86_64-pc-windows-msvc` 交叉检查零警告 |
| 内置中文模型开箱加载、冷启动等待与精准失败明细（`lexvox-models`） | **已实现并实测** | 15 项加载器测试 + 隔离 HOME 自动启用 `builtin=true` + 损坏 `zh.tzf.gz` 精确文件名/字节报错留证 |
| TinyASR API v10、`beam=8` + `StreamingAgc` 识别精度加强（`lexvox-asr`/`audio`） | **已实现并实测** | 28 句多音色消融实测：轻声 `-20dB` CER `24.72% → 19.21%`（`-5.51%`），`Tingting` 去标 `1.25%`，RTF `0.101–0.143`，L1 `654–659ms` |
| 法律词库（23,762 词）、零误伤纠错与 P6 保守型三档口语整理（`lexvox-lexicon`） | **已实现并实测** | 9 项集成测试 + `spoken_bench` 实测：推荐「轻度」档填充/口吃清除率 `92.0%`、口语 CER `13.60% → 1.19%`，60+40 句法律干净句误改 **`0.00%`** |
| 最小差量节流流式上屏与真机 TextEdit 授权态读回（`lexvox-inject`/`core`） | **已实现并实测** | 冻结 `0.1.4` 授权态已实测 `CGEventPost` 中文直入 TextEdit 读回前后文完好；`0.1.5` 修复中途误停与整段刷新（5 项流式单测全绿），待 `0.1.5` 新 CDHash 授权后复核 |
| 仅说话时段底部居中像素机器人、1.2s 完成气泡隐退与可关错误（`lexvox-app`） | **已实现并实测** | 4 帧实屏时序截图（空闲隐藏 → 聆听底部居中 → 完成气泡 → 1208ms 隐退）、零光标跟随轮询残留 |
| P1 一页三步权限清单 + P2 设置窗四角避让 Dock 与内联顶部横幅 | **已实现并实测** | 实屏截图确认四角全在 Dock 上方、长文案自动换行不截断、设置窗在前台时错误进顶部横幅不压顶 |
| 常驻省电与内存优化（事件驱动零轮询、自适应退避、零电源断言） | **已实现并实测** | 60s 静置 CPU `+2.11s → +0.16s`（`-92.4%`）、`IDLEW 0/s`、`pmset` 零断言、热待机 `119 MB`/峰值 `156–159 MB`、按键→聆听 `7.5–7.9 ms` |
| 物理 Fn 触发键全链路（第 13 项） | **已结案（负责人真机验证通过）** | 负责人于 `0.1.3` 真机验证三项授权与物理 Fn 触发闭环可用 |
| **`v0.1.5` 新 CDHash 覆盖安装与三授权复核 + TextEdit/聊天框真人长句体感** | **待负责人一次性复核** | 因 ad-hoc 签名变更（`CDHash=9591d931...`），需按 `docs/v5-hotfix-0.1.5-report.md` §6 覆盖安装并重勾权限后抽测 |
| **真实人声 10 句正式 CER 采样 & 密码框真机焦点拦截 & LaunchAgent 登录触发** | **待负责人一次性复核** | 真人稿已备妥于 `docs/human-cer-reading-script.md`；密码框拦截与 LaunchAgent 已过单测 |
| **Windows 实验构建与真机验收（WASAPI / `WH_KEYBOARD_LL` / `SendInput` / UIPI）** | **CI 构建通过未真机验** | GitHub Actions `windows-latest`（Run `#52757945284`）已成功编出并打包 `LexVox-0.1.5-windows-x64.zip`（含 `lexvox-app.exe` 与校验内置中文包），但尚未在实体 Windows 设备运行验证，**标注为实验构建** |
| Apple Developer ID 正式签名与公证 / 粤语与英语包真机热拔插 | **代码就绪未真机验** | 已产出 Developer ID 决策备忘（`$99/年` 根治升级重授权限与 Gatekeeper）；当前仅本地 ad-hoc 签名 |

## 3. 当前版本与产物

| 产物 | 状态 |
|---|---|
| `docs/spec.md` | **v1.0 定稿**（正文未修改；2026-12-30 形态演进记于本文件与报告） |
| `PROJECT_STATE.md` / `CHANGELOG.md` | 已同步至 `v0.1.5`（`0.1.4` 与 `0.1.5` 如实分节） |
| `docs/v5-hotfix-0.1.5-report.md` | 本轮完整报告（含冻结 `0.1.4` 基线、P1–P6、精度消融、内存耗电专项、Developer ID 备忘与 `0.1.5` 一页授权清单） |
| `docs/human-cer-reading-script.md` | 10 句真人法律朗读稿（含录制要点） |
| macOS `v0.1.5` 最终产物（`dist/`，未进 git） | `dist/LexVox.app`（`CDHash=9591d931...`）、`dist/LexVox-0.1.5-macos-arm64.dmg`（47 MB）、`dist/LexVox-0.1.5-macos-arm64.zip`（46 MB，ad-hoc 签名） |
| macOS 历史产物（`dist/`，完整保留） | `0.1.4`（47/46 MB）、`0.1.3`（47/46 MB）保留未覆盖 |

## 4. 构建、测试与基准入口

在工作区根目录执行：

- 全量测试：`cargo test --workspace`（95 项全绿）
- 静态与 Windows 交叉检查：`cargo clippy --workspace --all-targets -- -D warnings`、`cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`
- macOS 打包（自动读 `Cargo.toml` 版本并校验内置 `tinyasr-zh`）：`./scripts/package-macos.sh`
- 口语整理评测基准：`cargo run --release -p lexvox-lexicon --example spoken_bench`
- 28 句多音色 CER 消融基准：`cargo run --release -p lexvox-core --example cer_bench /tmp/lexvox-cer-bench/manifest.tsv "$HOME/Library/Application Support/LexVox/models/tinyasr-zh" --v014-only`

## 5. 下一步

1. 负责人按 `docs/v5-hotfix-0.1.5-report.md` §6 一页清单覆盖安装 `dist/LexVox-0.1.5-macos-arm64.dmg` 到 `/Applications/LexVox.app` 并完成一次权限勾选，在 TextEdit 与常用聊天框做真人长句体验复核；
2. 负责人按 `docs/human-cer-reading-script.md` 录制 10 句真人样本，评估真实人声 CER 以决定是否需要评估更重模型路线；
3. 若需彻底消除每版升级重勾权限与跨机 Gatekeeper 拦截，按报告 §5 开通 Apple Developer Program（`$99/年`）接入 `Developer ID Application` 签名与 `notarytool` 公证；随后推进 Windows 真机验收。
