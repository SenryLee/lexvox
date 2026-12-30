# LexVox V5 内置模型打包与最终验收报告

- 日期：2026-12-30
- 分支：`feat/v0-scaffold`
- 应用版本：**`0.1.1`**（由根 `Cargo.toml` `[workspace.package]` 单一来源驱动，较 `0.1.0` 按 SemVer 递增）
- 验收环境：macOS（Apple M1 Pro，arm64），Rust 1.95.0（`--release`）

**结论先行：`v0.1.1` 已将 V1 校验过的中文模型全套 4 文件（43.78 MB）按 `docs/spec.md` §4.5 内置目录布局打入 `LexVox.app`，经复制前后逐文件 SHA-256 核对、ad-hoc 深度签名验证、71 项全量测试、clippy 零警告、Windows 交叉编译零警告、「待推出」检索零命中、文件音频端到端无回归冒烟，以及两轮独立隔离 `HOME` 干净环境启动验收（拷贝 `.app` 与从 `.dmg` 解包启动均直接加载内置模型为活动模型，另加单字节篡改拒绝不崩溃实测）。**

> **诚实边界声明**：当前 macOS 安装包仅做 **ad-hoc 本地签名、未经 Apple Developer ID 签名与公证**，换机分发前需正规签名公证；隔离 `HOME` 验收环境无系统麦克风与辅助功能 TCC 授权，已按无权限降级态如实记录，未绕过任何系统安全机制；Windows 仅完成 `x86_64-pc-windows-msvc` 交叉编译检查，**不声称 Windows 可用**。未真机验证项全清单与「负责人醒后 5 分钟验收清单」见 §6 与 §7。

---

## 1. 产物清单（区分新旧版本，旧版保留不覆盖）

全部产物位于 `dist/`（已由 `.gitignore` 排除，未进入 git）：

| 版本 | 类型 | 完整绝对路径 | 精确字节数 | 人类可读大小 | 说明 |
|---|---|---|---:|---:|---|
| **v0.1.1（新）** | `.app` 包 | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox.app` | —（目录） | **52 MB**（`du -sh`） | 含内置 `tinyasr-zh` 4 文件（43.78 MB）+ 清单/署名/构建记录；ad-hoc 签名有效 |
| **v0.1.1（新）** | `.dmg` 安装包 | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.1-macos-arm64.dmg` | `49,523,210` | **49.52 MB**（47.23 MiB） | 远低于 spec §4.5.6 ≤200 MB 目标；含 `Applications` 快捷方式；未 Developer ID 公证 |
| **v0.1.1（新）** | `.zip` 归档 | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.1-macos-arm64.zip` | `48,060,817` | **48.06 MB**（45.83 MiB） | `ditto -c -k --sequesterRsrc --keepParent` 打包；未 Developer ID 公证 |
| v0.1.0（旧·保留） | `.dmg` 安装包 | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.0-macos-arm64.dmg` | `3,490,900` | 3.49 MB（3.33 MiB） | 旧版无内置模型，完整保留未覆盖 |
| v0.1.0（旧·保留） | `.zip` 归档 | `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.0-macos-arm64.zip` | `2,910,523` | 2.91 MB（2.78 MiB） | 旧版无内置模型，完整保留未覆盖 |

### 签名验证结果

在内置模型、清单、许可署名与 `Info.plist` 全部写入后再执行 `codesign --force --deep --sign -` 与 `codesign --verify --deep --strict --verbose=2`：

```text
/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox.app: valid on disk
/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox.app: satisfies its Designated Requirement
```

再次声明：**该签名为本地 ad-hoc 签名，未经 Apple Developer ID 签名与公证（notarization），换机分发或正式发布前必须切换正规证书签名与公证**（spec §11.1）。

---

## 2. 内置中文模型布局、版本绑定与 SHA-256 校验结果

### 2.1 包内路径与 `.gitignore` 核验

- 包内模型目录：`LexVox.app/Contents/Resources/models/builtin/`（与 `docs/spec.md` §4.5.1 及 `crates/lexvox-models/src/scan.rs` `ModelDirs::platform()` 完全一致），内含 4 个模型压缩包 + `manifest.json` + `SHA256SUMS`，全部设为 `0644` 无执行位权限（满足 `lexvox-models` `check_metadata` 安全边界）。
- 版本绑定与署名文件置于 `Contents/Resources/` 独立路径（不污染 `models/builtin/` 扫描白名单）：
  - `Contents/Resources/build-manifest.json`：锁定记录 `app_version = 0.1.1`、`tinyasr` API v10 + git rev `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`、`chinese-legal-terms` commit `37352d1779674a19acf97bac227286ad1d35d42f`、`tinyasr-zh` HF rev `0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239` 及全部 4 文件字节数与 SHA-256；
  - `Contents/Resources/licenses/`：`THIRD_PARTY_NOTICES.txt`（TinyASR Apache-2.0、YODAS v3 CC BY 3.0、Silero VAD MIT、`chinese-legal-terms` CC BY 4.0、`pinyin` MIT）及 `chinese-legal-terms-{LICENSE,NOTICE}.txt`；
  - `Contents/Info.plist`：同步写入 `CFBundleShortVersionString`/`CFBundleVersion = 0.1.1` 及 `NSMicrophoneUsageDescription`、`NSAppleEventsUsageDescription`。
- `.gitignore` 覆盖核验：已包含 `dist/`、`/target/`、`*.tzf.gz`、`*.onnx.gz`、`*.bin.gz`、`*.tpar.gz`，模型权重文件与打包产物均不会进入 git 追踪。

### 2.2 复制前后逐文件 SHA-256 核对（与 `docs/v1-benchmark.md` 逐字一致）

| 文件名 | 字节数 | V1 记录 / 复制前 / 复制后 SHA-256 | 核对结果 |
|---|---:|---|---|
| `zh.tzf.gz` | `37,248,428` | `533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59` | 前/后一致 + `shasum -c` OK |
| `silero_vad.onnx.gz` | `1,936,861` | `4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13` | 前/后一致 + `shasum -c` OK |
| `tinylid.bin.gz` | `3,877,996` | `40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876` | 前/后一致 + `shasum -c` OK |
| `tinypar.tpar.gz` | `714,826` | `cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50` | 前/后一致 + `shasum -c` OK |
| **合计** | **`43,778,111`** | 43.78 MB（41.75 MiB） | 全部无执行位（`0644`） |

### 2.3 打包脚本缺模型 fail-fast 实测

执行 `LEXVOX_BUILTIN_MODEL_DIR=/tmp/nonexistent-lexvox-model-dir ./scripts/package-macos.sh --skip-build`：

```text
=== LexVox macOS packaging v0.1.1 (arm64) ===
Source builtin model dir: /tmp/nonexistent-lexvox-model-dir
error: [pre-copy] builtin model directory not found: /tmp/nonexistent-lexvox-model-dir
hint: set LEXVOX_BUILTIN_MODEL_DIR or pass --model-dir pointing to the verified tinyasr-zh package
```

脚本返回非零退出码并立即终止，绝不产出缺模型的 `.app`/`.dmg`。

### 2.4 简报与 `docs/spec.md` 冲突说明（以 spec 为准）

- **冲突点**：V5 简报第 1 条括号中提及「运行时优先内置、用户模型目录不挡内置回退」，而 `docs/spec.md` §4.4（第 244 行）与 §4.5.1（第 264 行）明确规定发现来源优先级为 **用户目录模型 > 内置模型 > 本次会话下载中**（「用户目录同 id 模型覆盖内置同 id 模型（便于高级用户替换）；内置永远保留为可回滚选项」）。
- **处理口径**：遵照「与 spec 冲突以 spec 为准并报告」原则，保持 `lexvox-models` 与 `lexvox-app` 既有 spec 实现不变：
  1. 当用户模型目录为空（全新/干净环境）或存在校验失败/等待中的损坏包时，自动加载内置 `tinyasr-zh` 模型，用户目录**绝不阻挡内置回退**；
  2. 当用户主动在用户模型目录放入通过完整 SHA-256 校验的同 id 模型时，按 spec 允许用户模型覆盖，同时内置项始终保留在列表中提供「切回内置」按钮。

---

## 3. 全量回归与文件音频冒烟结果

### 3.1 静态检查、交叉编译与单测（71 项全绿）

| 检查项 | 命令 | 结果 |
|---|---|---|
| 全量测试 | `cargo test --workspace` | **71 passed, 0 failed, 0 ignored**（较 V4 的 69 项新增 `lexvox-models` 2 项：`builtin_only_loads_when_user_dir_is_empty_and_survives_rescan`、`tampered_builtin_file_is_rejected_with_checksum_mismatch`） |
| Clippy | `cargo clippy --workspace --all-targets -- -D warnings` | **通过，0 警告** |
| Windows 交叉检查 | `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc` | **通过，0 警告**（仅编译期类型检查，未在 Windows 真机链接运行） |
| 待推出占位检索 | `grep -rnEi '即将推出\|敬请期待\|coming[ _-]?soon\|placeholder\|upcoming\|待接入\|后续版本\|规划中\|规划默认' crates/lexvox-app/src/ \|\| echo "ZERO_MATCHES"` | **`ZERO_MATCHES`**（零命中） |

按 Crate 测试分布：`lexvox-models` 14、`lexvox-core` 14、`lexvox-app` 11、`lexvox-asr` 7、`lexvox-lexicon` 7、`lexvox-store` 7、`lexvox-hotkey` 5、`lexvox-audio` 4、`lexvox-inject` 2，合计 **71 项**。

### 3.2 V2/V3 法律句文件音频端到端冒烟（使用新版 `v0.1.1` `.app` + 隔离 `HOME`）

将 `dist/LexVox.app` 复制到临时目录并在完全空白的隔离 `HOME`（用户 `models/` 目录为空）下执行：

```sh
HOME="$SMOKE_HOME" "$SMOKE_APP_DIR/LexVox.app/Contents/MacOS/lexvox-app" \
  --audio-file /tmp/lexvox-v5-legal.wav \
  --auto-trigger --no-settings --simulated-hotkey \
  --threads 4 --low-cpu true --trailing-silence-ms 1200 --exit-after-done-ms 2500
```

实测输出摘要：
- 内置模型自动加载：`model_loaded="普通话模型（简/繁） (zh-Hans)" builtin=true load_ms=559 threads=4 low_cpu=true`（用户 `models/` 核对为 `total 0` 空目录）；
- **L1 首字预览延迟**：**`658.0 ms`**（音频时间轴 `650 ms`，纯管线+UI 附加开销 `8.0 ms`，与 V2 `656.0 ms` / V3 `657.0 ms` / V4 `659.0 ms` 一致，优于 spec §13 Tier 1 P50 ≤800 ms / P95 ≤1000 ms）；
- **偏置与纠错润色**：下发 `bias_phrases=32`，流式增量 `partial_updates=21`，2 处纠错润色全部命中（`赠予` → `赠与`、`第356条` → `第三百五十六条`）；
- **无权限降级与审计落盘**：`audit-history.jsonl` 完整落盘四文本与 2 条 `edits`；无辅助功能权限下文本自动写入系统剪贴板（`pbpaste` 与润色定稿逐字一致）并保留在待重试队列，无崩溃；`config.json` 记录 `active_model_id = "tinyasr-zh"`、`active_model_builtin = true`。

---

## 4. 干净环境（隔离 HOME）启动验收证据

所有场景均使用新建空临时 `HOME`，与开发机 `~/Library/Application Support/LexVox/models/` 完全隔离，测试结束后已验证 `pgrep -fl lexvox-app` 返回 `NO_LINGERING_PROCESSES`。

### 场景 1：拷贝 `dist/LexVox.app` 至临时目录 + 隔离 `HOME` 启动

- **启动命令**：`HOME="$HOME_A" "$APP_A_DIR/LexVox.app/Contents/MacOS/lexvox-app" --tab models`（启动前先验 `codesign --verify --deep --strict` 通过）。
- **进程与窗口观测（Swift `CGWindowListCopyWindowInfo` + `ps`）**：
  - 进程存活：`PID 68101`，加载完成 RSS `208,144 KiB`（~213.1 MB），3 秒轮询稳定后回落至 `181,568 KiB`（**185.93 MB**，低于 Tier 1 ≤220 MB）；
  - 悬浮窗可见：`wid=20842`, `layer=3`, `onscreen=true`, `size=264x44`, `name="LexVox"`；
  - 设置窗可见：`wid=20844`, `layer=0`, `onscreen=true`, `size=960x752`, `name="法锤语音输入法 · LexVox 设置"`；
  - 托盘图标：`Shell::new` 中 `tray()?`（`TrayIconBuilder::build()`）正常返回 `Ok`（macOS 26/27 菜单栏状态项窗口由系统 `ControlCenter` 托管，不在应用 PID 的 `CGWindow` 列表中单独呈现）。
- **内置加载与重扫稳定性**：
  - `$HOME_A/Library/Application Support/LexVox/models/` 自动创建且为空（`total 0`）；
  - `logs/lexvox.log` 实录：`LexVox v0.1.1 启动` → `发起模型切换 id=tinyasr-zh builtin=true threads=4 para=true` → `模型加载成功 普通话模型（简/繁） (zh-Hans) builtin=true (554 ms)`；
  - `config.json` 实录：`active_model_id = "tinyasr-zh"`、`active_model_builtin = true`；
  - 后台 2 秒轮询周期复扫与 `lexvox-models` 单测 `builtin_only_loads_when_user_dir_is_empty_and_survives_rescan` 均确认重扫不影响内置活动模型。
- **实机截图证据**：
  - 设置窗「识别与模型」页（展示临时 `HOME` 空用户目录路径、内置中文包 `普通话模型（简/繁）（tinyasr-zh）` 43.78 MB / 4 文件 + `使用中（活动）` 绿色徽标 + 左下角本地识别就绪状态）：[`docs/v5-clean-home-models.png`](v5-clean-home-models.png)
  - 置顶悬浮窗待机态：[`docs/v5-clean-home-floating.png`](v5-clean-home-floating.png)

### 场景 2：从新 `LexVox-0.1.1-macos-arm64.dmg` 挂载解包至另一临时目录 + 隔离 `HOME` 零参数启动

- 挂载 `dist/LexVox-0.1.1-macos-arm64.dmg`（CRC32 全段校验通过），对卷内 `LexVox.app` 复核 `codesign --verify --deep --strict` 与 `shasum -a 256 -c SHA256SUMS`（4 文件全部 `OK`）；
- `ditto` 拷出至新临时目录并卸载 DMG，零参数执行 `HOME="$HOME_B" "$APP_B_DIR/LexVox.app/Contents/MacOS/lexvox-app"`；
- **复验结果**：进程存活（`PID 68173`），悬浮窗（`wid=20848`, `264x44`）与设置窗（`wid=20850`, `960x752`）均正常出现；`$HOME_B/Library/Application Support/LexVox/models/` 为空（`total 0`）；`logs/lexvox.log` 实录 `模型加载成功 普通话模型（简/繁） (zh-Hans) builtin=true (570 ms)`，`config.json` 确认 `active_model_builtin = true`；`SIGTERM` 后干净退出。

### 场景 3（spec §4.5.6 第 3 条补充实测）：内置模型单字节篡改拒绝且不崩溃

- 复制 `dist/LexVox.app` 至第三临时目录并翻转 `Contents/Resources/models/builtin/zh.tzf.gz` 首字节 1 bit，在隔离 `HOME` 启动；
- **结果**：应用未崩溃（`PID 68209` 保持存活），拒绝加载损坏包，设置页「识别与模型」清晰展示 `E_MODEL_CHECKSUM_MISMATCH  模型文件不完整或已损坏，请重新放入完整文件。` 与 `已拒绝` 徽标，左下角显示 `未发现可用模型包`。
- **实机截图证据**：[`docs/v5-tampered-builtin-models.png`](v5-tampered-builtin-models.png)

### 隔离 `HOME` 系统权限说明

隔离 `HOME` 下 macOS 麦克风与辅助功能 TCC 权限不会自动授予，应用如实进入无权限降级状态（不崩溃、设置页展示「未授权」及系统设置跳转入口、上屏降级写入剪贴板并留队列重试），未绕过任何系统安全机制。

---

## 5. 版本、CHANGELOG 与文件变更

- `Cargo.toml`：workspace 版本号 `0.1.0` → `0.1.1`（9 个 crate 全部经 `version.workspace = true` 同步，`Cargo.lock` 同步更新）；
- `CHANGELOG.md`：新建，归纳 `0.1.0`（V0–V4）与 `0.1.1`（V5）全部已完成能力与已知限制；
- `scripts/package-macos.sh`：升级为内置中文模型自动打包、前后 SHA-256 核验、缺模型 fail-fast、生成 `build-manifest.json` 与 `licenses/`、补充隐私 `Info.plist` 键并在放模型后 ad-hoc 签名校验；
- `crates/lexvox-models/tests/loader.rs`：新增 2 项内置模型与篡改拒绝单测；
- `crates/lexvox-app/src/main.rs`：模型加载诊断日志与冒烟日志补充 `builtin={builtin}` 标识；
- `docs/spec.md` 与 `assets/design/`：**零修改**。

---

## 6. 未真机验证项全清单（诚实边界）

以下 6 类核心项**代码与单测/交叉检查已就绪，但本棒未在真机硬件/授权态下完成端到端实测**，须由负责人按 §7 在真机补验：

1. **macOS 授权态 `CGEventPost` 直键入 TextEdit（及合成 `Cmd+V` 粘贴恢复）**：本机 `AXIsProcessTrusted() == false`，仅验证了无权限剪贴板降级与 `MockInjector` 队列重试，授权后直接向 TextEdit/第三方应用上屏须真机补验；
2. **macOS 密码框拦截行为（`IsSecureEventInputEnabled`）**：已接 Carbon FFI 在键入前拦截，待真实系统密码框焦点下实测；
3. **真实物理 Fn / Option+Space 硬件按键拦截与首次键盘探测**：`CGEventTap` 与 `KeyboardProbe` 已接通，待苹果键盘/第三方键盘真实按键与系统表情符号面板冲突复核；
4. **真实人声麦克风长时测试**：`CpalMicSource` CoreAudio 真实人声采集、蓝牙耳机麦克风切换、120 秒连续口述自动续段拼接，以及 `docs/spec.md` §14.2 真人法律录音样本集正式 CER 评估；
5. **登录重启触发 LaunchAgent**：`~/Library/LaunchAgents/com.lexvox.app.plist` 写入/回读/注销已通过临时目录单测，真实注销重登触发启动待真机验证；
6. **Windows 真机运行与安装**：WASAPI 采集、`WH_KEYBOARD_LL`、`SendInput`/UIPI 拦截、HKCU Run 开机启动、PowerShell 文件选择器、Tier 2 延迟/RSS 与 Windows 安装包均仅通过 `x86_64-pc-windows-msvc` 交叉编译检查，**当前不声称 Windows 可用**。

另：正式对外分发前还需完成 **Apple Developer ID 签名与公证**，以及粤语/英语包真机热拔插复核。

---

## 7. 负责人醒后 5 分钟验收清单

> 目标：在 5 分钟内走通「安装 → 授权 → 按键说话上屏 → 设置巡检」，补齐最关键的真机硬件闭环。

1. **打开安装包并启动（约 1 分钟）**
   - 双击 `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.1-macos-arm64.dmg`，将 `LexVox.app` 拖入「应用程序」（或直接右键 → 打开以通过本地 ad-hoc 签名首次 Gatekeeper 提示）；
   - 启动后确认顶部菜单栏出现 LexVox 托盘图标、桌面出现置顶悬浮窗「LexVox | 待机」、设置窗口自动弹出；
   - 切到「**识别与模型**」页，确认无需联网下载即可看到 `普通话模型（简/繁）（tinyasr-zh）` 标为 `内置` 且显示绿色 `使用中（活动）`。
2. **授予两项系统权限并重启（约 1.5 分钟）**
   - 在设置窗「**通用**」页点击权限入口（或手动前往「系统设置 → 隐私与安全性」）：
     1. **麦克风**：允许 `LexVox`；
     2. **辅助功能**：勾选 `LexVox`（若曾授权旧版，先减号移除再重新勾选新版 `LexVox.app`）；
   - 从菜单栏托盘点「退出 LexVox」后重新打开，回到「通用」页点刷新确认两项均显示已授权。
3. **真实物理键 + 真人说话 + TextEdit 直键入上屏（约 1.5 分钟）**
   - 打开 macOS **文本编辑（TextEdit）** 并新建纯文本文稿，光标置于正文区；
   - 先到 LexVox「**聆听**」页跑一次「开始按键检测」，按下实体 **Fn / Globe** 键（若用第三方键盘无事件，点「改用备用键 Option + Space」）；
   - 切回 TextEdit，按住（或短按）触发键说一句法律句，例如：「根据中华人民共和国民法典第三百五十六条的规定，建设用地使用权转让、互换、出资或者赠与的，附着于该土地上的建筑物应当一并处分。」；
   - 观察：悬浮窗声波随人声跳动并出现流式预览 → 停顿/松键后文本经法律纠错与条号还原（`赠与`、`第三百五十六条`）**直接键入 TextEdit**；
   - 顺手测试一次把光标放进任意系统/网页**密码输入框**说话，确认被安全输入检测拦截不误键入。
4. **巡检设置页关键项（约 1 分钟）**
   - **词表**：查看 23,762 词 / 17 板块偏置勾选，随手加一条自定义词或英文专名别名（如 `Codex`）；
   - **输入与上屏 / 录音时长**：确认逐句键入默认开启、120 秒软上限与自动续段可调；
   - **缓存与历史**：确认录音缓存默认关闭，展开刚说那句的四文本审计记录；
   - **高级 / 关于**：确认版本号显示 `LexVox v0.1.1`、TinyASR API v10 锁定提交与完整开源署名无误；如需测开机启动，可在「通用」页打开「开机启动」并留意下次登录是否自启。
