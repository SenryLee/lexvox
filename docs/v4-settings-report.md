# LexVox V4 设置窗口九页全接真验证报告

- 日期：2026-12-30
- 分支：`feat/v0-scaffold`
- 环境：macOS（Apple M1 Pro，arm64），Rust 1.95.0（`--release`），本地 `~/Library/Application Support/LexVox/models/tinyasr-zh/`（TinyASR API v10，锁定 rev `c2e03f26442ab2e4b9e14c3919a85eede2f86d84`）

**结论先行：设置窗口九页（通用、聆听、识别与模型、词表、输入与上屏、录音时长、缓存与历史、高级、关于）已全部接入真实持久化存储（`lexvox-store`）与对应后端生效路径，「即将推出」功能占位清零（检索零命中）。** 全工作区 `cargo test --workspace` 共 **69 项全绿**（较 V3 基线 55 项新增 **14 项**），`cargo clippy --workspace --all-targets -- -D warnings` 与 Windows 交叉检查 `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc` 均零警告通过；已启动 release `lexvox-app` 完成四张实机设置页截图并复跑 V3 文件音频无回归冒烟（L1 `659.0 ms`、法律纠错与无权限剪贴板降级全部正常）。

> **诚实边界声明**：macOS 真实物理 Fn / Option+Space 硬件按键拦截、macOS 授权态 `CGEventPost` 直键入 TextEdit、macOS 密码框拦截、Windows 真机（含 HKCU Run 启动项与 WASAPI/`WH_KEYBOARD_LL`/`SendInput`）以及 V5 内置中文模型进包与公证签名均未在本棒真机验收，详见 §6。

---

## 1. 设置项映射表（施工与验收依据）

对照 `docs/spec.md` §10.2 与 `assets/design/ui/settings.html` 原型，九页共 **37 项** 有效设置/动作控件全部接真（无任何未接后端的假开关）：

| 页（项数） | 设置项 / 控件 | 存储键 / 数据源 | 生效路径（读取模块） | 生效时机 | 验证方式 |
|---|---|---|---|---|---|
| **通用（4）** | 开机启动 | `general.launch_at_login` | `platform::set_launch_at_login`（macOS `~/Library/LaunchAgents/com.lexvox.app.plist` / Win `HKCU\...\Run`）并回读状态 | 立即（写删系统项） | 单测 `macos_launch_agent_plist_registers_reads_back_and_unregisters` |
| 通用 | 界面语言 | 只读常量（v1 中文） | `settings::page_general` | 只读展示 | 代码与截图复核 |
| 通用 | 麦克风与辅助功能权限状态及跳转 | 实时查询 | `check_microphone_permission`、`PlatformInjector::check_permission`、`platform::open_system_settings` | 立即 / 点击刷新 | 实机运行回读 + 回归冒烟 |
| 通用 | 当前触发键 / 识别模型摘要跳转 | `listen.primary_key` / `active_model_label` | 跳转 `Tab::Listen` / `Tab::Models` | 立即 | 实机截图复核 |
| **聆听（8）** | 主/备用触发键显示与改键 | `listen.primary_key`、`listen.fallback_key` | `PipelineHandle::update_trigger_keys` → `HotkeyController::rebind`（macOS `Fn / Globe` + `Option + Space`；Win `cfg` `Right Ctrl` + `Ctrl + Space`） | 立即重绑监听 | 单测 `full_v4_config_defaults_roundtrip_and_v3_schema_migration` + Windows 交叉编译 |
| 聆听 | 首次启动键盘检测与 Fn 不可用一键改键引导 | `listen.keyboard_tested` | `PipelineHandle::start_keyboard_probe` → `KeyboardProbe` → `ProbeVerdict` → 一键 `SwitchToFallbackKey` | 立即探测（5 秒超时） | 单测 `runtime_probe_and_audio_cache_and_hook_work_end_to_end` + 截图 `v4-settings-overview.png` |
| 聆听 | 激活方式（按住 / 点按 / 混合） | `listen.activation_mode` | `PipelineHandle::update_trigger_config` → `TriggerStateMachine::set_config` | 立即生效 | 单测 `trigger_mode_switch_changes_state_machine_behavior_immediately` |
| 聆听 | 长按判定时间（100–1500 ms，默认 300） | `listen.hold_threshold_ms` | `TriggerConfig { mode: HoldOrToggle { hold_threshold_ms } }` → `TriggerStateMachine` | 立即生效 | 单测 `app_config_maps_accurately_to_trigger_and_pipeline_configs` |
| 聆听 | 麦克风设备选择与刷新 | `listen.mic_device` | 后台异步 `list_input_devices()`（受 macOS 权限守卫防阻塞）→ 共享 `preferred_mic` → `CpalMicSource` | 下次录音会话生效 | 配置往返单测 + 实机启动无阻塞验证 |
| 聆听 | 提示音开关 | `listen.chime_enabled` | `Shell` 监听 `PipelinePhase::Listening` 起停 → `platform::play_chime`（macOS `afplay` / Win `MessageBeep`） | 立即（下次起停生效） | 配置往返单测 + Windows 交叉编译 |
| 聆听 | 悬浮窗显示模式（波形与文字 / 仅状态与波形） | `listen.floating_display_mode` | `floating::show` 控制文本区展开与精简（Error 态始终保留重试条） | 立即生效 | 配置往返单测 + 代码路径检查 |
| 聆听 | 实时听写状态、模拟触发与声波帧率 | 运行时快照 / `anim.fps` | `PipelineHandle::simulator().tap()` / `clear_pending_queue()` / `VoiceAnimConfig` | 立即生效 | V2/V4 回归单测与实机冒烟 |
| **识别与模型（6）** | 默认识别语种（简/繁/粤/英） | `models.default_lang` | `PipelineHandle::update_pipeline_config` → `PipelineConfig.lang` → `AsrModel::create_session`（并尝试自动切匹配模型） | 下次识别会话生效 | 单测 `injection_mode_lang_and_low_cpu_settings_propagate_to_engine_and_injector` |
| 识别与模型 | 本机内置与用户模型列表（状态/语种/来源/体积/原因码） | `Scanner` → `Vec<Row>` | `lexvox-models::Scanner` 后台轮询与 `Package` 元数据 | 1 秒稳定后自动刷新 | 截图 `v4-settings-models.png` + `lexvox-models` 12 项单测 |
| 识别与模型 | 启用 / 切回内置（含录音中禁止与失败回滚） | `models.active_model_id`、`active_model_builtin` | `can_switch_model_in_phase` 护栏 → `ModelSlot::switch` 五步回滚管线 | 空闲时立即异步切换；录音中禁止并明示 | 单测 `model_slot_failed_switch_preserves_existing_active_model` + `model_switch_is_blocked_while_recording_or_loading` |
| 识别与模型 | 打开模型文件夹 / 重新扫描模型文件夹 | `ModelDirs.user` | `platform::open_folder`（`open` / `explorer.exe`）与 `Scanner::rescan()` | 立即生效 | 实机启动自动扫描 + 截图 `v4-settings-models.png` |
| 识别与模型 | 自动分段（`tinypar`） | `models.auto_paragraph` | `ModelFiles.para` 条件挂载并空闲重载活动模型 | 空闲时立即重载生效 | 配置往返单测 + 截图 `v4-settings-models.png` |
| 识别与模型 | 词表偏置强度（关 / 标准 / 强） | `lexicon.bias_strength` | `PostProcessor::select_bias_phrases` → `session.set_context_phrases` | 下次识别会话生效 | 单测 `v3_pipeline` + 截图 `v4-settings-models.png` |
| **词表（7）** | 内置法律词库信息、CC BY 4.0 署名与 17 板块偏置多选 | `lexicon.enabled_sectors` | `LegalLexicon::stats()` / `sectors()` → `PostProcessor` 热替换 | 下一句 / 下次会话生效 | 截图 `v4-settings-lexicon.png` + `lexvox-lexicon` 单测 |
| 词表 | 自定义词条（新增/编辑/删除/启停/提权降权排序） | `lexicon/user-lexicon.jsonl` | `UserLexiconStore` 落盘 → `PipelineHandle::update_post_processor` | 下一句识别立即生效 | 单测 `lexicon_term_toggle_changes_next_utterance_correction` + `store` 单测 |
| 词表 | 英文专名别名条目管理（spec §6.6） | `lexicon/user-lexicon.jsonl` (`alias_of`/`case_form`) | `UserLexiconStore` 落盘 → `PostProcessor::apply_english_aliases` | 下一句识别立即生效 | 截图 `v4-settings-lexicon.png` + `lexvox-lexicon` 4 防线单测 |
| 词表 | 导入 / 导出（JSON & TXT，双模式 + 行级错误） | `UserLexiconStore::{import,export}_{json,txt}` | 原生文件选择器 + 可测路径输入框双模式；格式错误返回「第 N 行」精确报错 | 导入后下一句生效 | 单测 `lexicon_import_reports_line_level_errors_and_diag_export_redacts_paths` |
| 词表 | 禁用词条（黑名单）增删 | `lexicon/blacklist.jsonl` | `BlacklistStore` 落盘 → `PostProcessor::is_blacklisted` | 下一句识别立即生效 | `store` + `lexvox-lexicon` 单测 |
| 词表 | 法律同音纠错 / 英文别名纠错 / 短词保护 / 去口头语开关 | `lexicon.{homophone,alias,short_word,filler}*` | `ConfigStore` 落盘 → `PostProcessor` 热替换 | 下一句识别立即生效 | 配置往返单测 + `lexvox-lexicon` 单测 |
| 词表 | 数字格式处理（保文书原貌 / 关闭 / 阿拉伯数字） | `lexicon.number_mode` | `PostProcessor` → `numbers::format_numbers` | 下一句识别立即生效 | 配置往返单测 + `lexvox-lexicon` 数字边界单测 |
| **输入与上屏（3）** | 上屏方式（逐句键入 / 剪贴板粘贴备选） | `injection.mode` | `PipelineHandle::update_injection_config` → `InjectionDispatcher` → `PlatformInjector` | 立即（下次上屏生效） | 单测 `injection_mode_lang_and_low_cpu_settings_propagate_to_engine_and_injector` |
| 输入与上屏 | 保存恢复剪贴板 / 无权限降级写剪贴板 | `injection.restore_clipboard`、`fallback_to_clipboard_on_no_permission` | `InjectionDispatcher` → `PlatformInjector::inject` | 立即（下次上屏生效） | V4 回归冒烟（`pbpaste` 一致）+ 配置往返单测 |
| 输入与上屏 | 辅助功能权限状态展示与系统设置入口 | `PlatformInjector::check_permission()` | 实时复检 + `platform::open_system_settings(Accessibility)` | 立即 | 代码路径与冒烟核验 |
| **录音时长（3）** | 单段时长软上限（10–600 秒，默认 120） | `duration.soft_limit_secs` | `PipelineHandle::update_pipeline_config` → `DictationCoordinator` 软上限计时与倒计时 | 下次录音会话生效 | 单测 `duration_soft_limit_and_auto_continue_changes_affect_segmenter` |
| 录音时长 | 到时行为（自动续段 / 停止录音） | `duration.auto_continue` | `PipelineConfig.auto_continue_on_soft_limit` → `DictationCoordinator` | 下次录音会话生效 | 同上 |
| 录音时长 | 无声自动停录开关与连续静音时长（5–30 秒，默认 10） | `duration.auto_stop_on_silence`、`auto_stop_silence_secs` | `PipelineConfig.vad.{auto_stop_on_silence, auto_stop_silence_ms}` → `EndpointDetector` | 下次录音会话生效 | 单测 `app_config_maps_accurately_to_trigger_and_pipeline_configs` |
| **缓存与历史（4）** | 录音缓存总开关（默认关）与明文警示 | `cache.enabled` | `PipelineHandle::update_cache_config` → `PipelineRuntime` 停录/续段写 PCM16 WAV | 立即（下次定稿生效） | 单测 `runtime_probe_and_audio_cache_and_hook_work_end_to_end` + 截图 `v4-settings-cache.png` |
| 缓存与历史 | 缓存目录选择/输入、可写校验与打开目录 | `cache.custom_dir` | `validate_writable_dir` 探针写删校验 + `AudioCacheStore` + 原生选择器/输入框双模式 | 立即生效（不搬旧文件） | 单测 `cache_cleanup_enforces_retention_days_size_count_and_clear_on_exit` |
| 缓存与历史 | 五维清理规则（天数/大小/条数/退出清/手动确认清空+单删）与当前占用 | `cache.{retention_days,max_size_mb,max_entries,clear_on_exit}` | `AudioCacheStore::enforce_retention` / `clear_all` / `clear_on_exit_if_enabled`（`Shell::on_exit` & 启动复核） | 立即 / 退出时生效 | 临时目录夹具单测全覆盖四类自动规则 + 二次确认 UI 截图 `v4-settings-cache.png` |
| 缓存与历史 | 文字历史开关、条数上限、搜索、四文本展开、一键拉黑、单删与确认清空 | `history.{enabled,max_entries}` + `history/audit-history.jsonl` | `AuditHistoryStore` + `InjectionDispatcher`（绝不含录音） | 立即生效 | `store` 单测 + V4 回归冒烟 + 截图 `v4-settings-cache.png` |
| **高级（6）** | 低功耗模式（`low_cpu`） | `engine.low_cpu` | `PipelineHandle::update_pipeline_config` → `SessionOptions.low_cpu` → `tinyasr::Options.low_cpu` | 下次识别会话生效 | 单测 `injection_mode_lang_and_low_cpu_settings_propagate_to_engine_and_injector` |
| 高级 | 识别线程数（自动 / 1 / 2 / 4 / 8） | `engine.threads` | `LoadOptions { threads }` 并空闲重载活动模型 | 空闲时立即重载生效 | 配置往返单测 + 录音中禁用护栏 |
| 高级 | 偏置分数微调（0.1–5.0 / 恢复默认） | `lexicon.bias_score_override` | `LexiconConfig::effective_bias_score` → `PostProcessor` | 下次识别会话生效 | 配置往返单测 |
| 高级 | 诊断日志级别与脱敏导出（剥离用户名，无音频/转写） | `advanced.log_level` + `logs/lexvox.log` | `DiagnosticLogger::log` / `export_redacted` | 立即生效 | 单测 `lexicon_import_reports_line_level_errors_and_diag_export_redacts_paths` |
| 高级 | 诊断版本信息面板与审计日志快捷查看/清空 | 运行时版本常量 + `AuditHistoryStore` | 展示 App 版本、`tinyasr_api_version()`、`TINYASR_LOCKED_REV`、活动模型与词库版本 | 实时只读 / 立即清空 | 代码与编译常量核验 |
| 高级 | 本地转写脚本（`transcription hook`） | `advanced.hook_enabled`、`hook_path` | `InjectionDispatcher` → `run_transcription_hook`（stdin→stdout，3 秒超时/失败回退原文） | 立即（下次上屏生效） | 单测 `runtime_probe_and_audio_cache_and_hook_work_end_to_end` |
| **关于（2）** | 应用版本、TinyASR 锁定版本与 rev | 编译常量 `CARGO_PKG_VERSION` / `TINYASR_LOCKED_REV` | `settings::page_about` | 静态绑定 | 源码核验 |
| 关于 | 完整许可署名（TinyASR Apache-2.0、YODAS CC BY 3.0、Silero MIT、`chinese-legal-terms` CC BY 4.0、`pinyin` 0.11.0 MIT） | `LexiconStats` + 常量 | `settings::page_about` | 静态绑定 | 源码核验 |

### 删除的原型装饰项与未设假开关项（零假控件原则）

以下原型或远期项因 V4 不新增引擎功能或属 HTML 原型演示控件，已删除/不渲染假控件而非留占位：
1. 原型通用页「预览平台 macOS / Windows 切换」：仅 HTML 原型演示用，spec §10.2 不要求，已删除，按编译目标 `cfg` 真实呈现。
2. 原型模型页「模拟启用失败」复选框与「校验下载」按钮：前者为原型演示开关，后者为补充联网下载路径（V4 不做联网下载），已删除。
3. 语种下拉「自动识别（LID）」与「粤语输出字形繁简转换」：`tinylid` 与粤语繁简转换表尚未接入 `lexvox-asr`（V4 不接新引擎功能），按严禁假开关原则未放无后端生效的控件。
4. 原型输入页「整段替换实验」开关：首版定稿 D4 已明确截获 `Replace`、已上屏不回改，不留无实际回删逻辑的假开关。
5. 原型关于页「自动检查更新 / 检查更新」：spec §12.4 明确自动更新不进首版必备且无更新服务端，已删除假按钮并改为离线无遥测声明。

---

## 2. 「待推出」清零审计

执行命令：

```sh
grep -rnEi '即将推出|敬请期待|coming[ _-]?soon|placeholder|upcoming|待接入|后续版本|规划中|规划默认' crates/lexvox-app/src/ || echo "ZERO_MATCHES"
```

实际输出：

```text
ZERO_MATCHES
```

结论：`crates/lexvox-app/src/` 全部源码、文案与注释中，功能性占位与「即将推出」字样均为 **0**。

---

## 3. 测试与静态检查汇总（69 项全绿，较 V3 新增 14 项）

| Crate | V3 基线 | V4 新增 | 小计 | V4 新增测试与关键生效路径覆盖 |
|---|---:|---:|---:|---|
| `lexvox-store` | 3 | **4** | **7** | `full_v4_config_defaults_roundtrip_and_v3_schema_migration`（全页默认值/持久化往返/V3→V4迁移）、`corrupted_config_falls_back_to_defaults_without_losing_lexicon_data`（配置损坏备份回落默认且不丢词表与黑名单）、`cache_cleanup_enforces_retention_days_size_count_and_clear_on_exit`（临时目录夹具覆盖天数/条数/大小/退出四类清理与可写校验）、`lexicon_import_reports_line_level_errors_and_diag_export_redacts_paths`（TXT/JSON 导入行级报错与脱敏诊断日志导出） |
| `lexvox-core` | 8 | **6** | **14** | `trigger_mode_switch_changes_state_machine_behavior_immediately`（HoldOrToggle/PushToTalk/Toggle 切换生效）、`duration_soft_limit_and_auto_continue_changes_affect_segmenter`（自定义软上限与到时行为作用于分段器）、`lexicon_term_toggle_changes_next_utterance_correction`（词条启停直接影响下一句纠错结果）、`injection_mode_lang_and_low_cpu_settings_propagate_to_engine_and_injector`（上屏模式选择对应注入器 + `low_cpu`/`default_lang` 透传至引擎会话）、`runtime_probe_and_audio_cache_and_hook_work_end_to_end`（实时键盘探测识别 FnLock + 缓存开关 + 本地转写脚本与失败回退）、`model_slot_failed_switch_preserves_existing_active_model`（模型切换冒烟失败回滚后原活动句柄不变） |
| `lexvox-app` | 7 | **4** | **11** | `macos_launch_agent_plist_registers_reads_back_and_unregisters`（macOS LaunchAgent plist 写入/回读/注销）、`cli_tab_parser_covers_all_nine_tabs`（九页 CLI 定位解析）、`app_config_maps_accurately_to_trigger_and_pipeline_configs`（设置根对象准确映射触发器与管线配置）、`model_switch_is_blocked_while_recording_or_loading`（录音/识别/加载中禁止模型切换） |
| `lexvox-models` | 12 | 0 | 12 | 沿用 L1/V0 全量校验与回滚基线 |
| `lexvox-asr` | 7 | 0 | 7 | 沿用 V1 引擎隔离与真实 `zh` 流式集成基线 |
| `lexvox-audio` | 4 | 0 | 4 | 沿用 V2 采集/重采样/环形缓冲基线 |
| `lexvox-hotkey` | 5 | 0 | 5 | 沿用 V2 状态机/防抖/探测基线 |
| `lexvox-lexicon` | 7 | 0 | 7 | 沿用 V3 23,762 词库/纠错/别名/数字边界基线 |
| `lexvox-inject` | 2 | 0 | 2 | 沿用 V3 UTF-16 切块与假注入重试基线 |
| **总计** | **55** | **14** | **69** | `cargo test --workspace` 全绿；`cargo clippy --workspace --all-targets -- -D warnings` 零警告；`cargo check --workspace --all-targets --target x86_64-pc-windows-msvc` 零警告 |

---

## 4. 实机运行、截图证据与无回归验证

### 4.1 关键实机发现与修复

在首次启动 release `lexvox-app` 采集设置窗截图时，通过 `sample` 捕获到 macOS 未授麦克风权限前，主线程同步调用 `cpal::default_host().input_devices()` 会触发 CoreAudio `audio_unit_from_device` 与系统 TCC 弹窗阻塞主线程导致首帧延迟。本棒已修复为：在 `Shell::new` 与「刷新设备」中受 `MicPermissionStatus` 守卫并移入独立后台线程异步枚举，启动与窗口首帧完全非阻塞。

### 4.2 原生文件对话框双模式说明

词表导入/导出、缓存目录选择、诊断日志导出与本地脚本选择均采用 **「原生文件对话框按钮（macOS 后台 `osascript` / Windows 后台 PowerShell STA）+ 可编辑可测路径输入框」双模式**：图形桌面下可点击「浏览…」调起原生系统选择器且不阻塞渲染主循环；无头或自动化测试环境下可直接输入/校验路径完成全部读写与错误处理。

### 4.3 Release 应用实机截图路径

1. 设置窗全貌（聆听页，含九页导航、本地模型底部状态、触发键 `Fn / Globe`、首次检测与一键改用 `Option + Space` 引导、激活方式与麦克风设备）：[`docs/v4-settings-overview.png`](v4-settings-overview.png)
2. 识别与模型页（默认语种、打开/重新扫描按钮、用户模型目录与 spec §4.5 手动放包指引、真实加载的 `tinyasr-zh` 43.78 MB 活动状态、`tinypar` 开关与偏置强度三档）：[`docs/v4-settings-models.png`](v4-settings-models.png)
3. 词表页（23,762 词 / 17 板块 CC BY 4.0 署名与偏置选择、自定义词条增删改/启停/权重排序、英文专名别名管理）：[`docs/v4-settings-lexicon.png`](v4-settings-lexicon.png)
4. 缓存与历史页（默认关闭的录音缓存开关、明文警示条、可测目录输入框+浏览/校验/打开、保留天数/大小/条数/退出清规则）：[`docs/v4-settings-cache.png`](v4-settings-cache.png)

### 4.4 既有功能无回归冒烟复核

以 release 二进制复跑 V3 法律句文件音频端到端冒烟：
- 模型冷加载 `499 ms`（`threads=4, low_cpu=true`），L1 首字预览延迟 **`659.0 ms`**（音频时间轴 `650 ms`），下发 `bias_phrases=32`；
- 法律纠错与条号还原正常（「赠予」→「赠与」、「第356条」→「第三百五十六条」）；
- 本机无辅助功能权限时降级写剪贴板（`pbpaste` 读回与润色定稿逐字一致）、悬浮窗报错保留队列且审计四文本完整落盘。

---

## 5. 与 `docs/spec.md` 的差异与边界说明

1. **未接新引擎特性的 4 个设置项暂不提供假控件**（对照 spec §10.2）：自动识别 LID（`tinylid` 未接入）、粤语输出字形繁简转换（无转换词典）、整段替换实验（定稿 D4 明确已上屏不回改）、自动检查更新（spec §12.4 明确非首版必备）——均按「后端未生效不许留假开关」原则省略并记录于 §1，待对应引擎或服务端能力落地时再开启。
2. **macOS `Fn` 键帽展示文字**：为避免系统字库缺省 emoji `🌐` 渲染为 `?`，界面键帽与文案统一展示为 `Fn / Globe`，与 spec §2.1「Fn/Globe」口径一致。

---

## 6. 未完成与未真机验证项清单

- **macOS 真实物理 Fn / Option+Space 硬件按键拦截与 `CGEventTap` 首次探测真按键**：代码与 `KeyboardProbe` 已全接通，本机未授辅助功能权限且未物理按键实测；
- **macOS 授权态 `CGEventPost` 直键入 TextEdit 与密码框（`IsSecureEventInputEnabled`）拦截**：带入最终验收由负责人授权后真机复核；
- **macOS 真机原生 `osascript` 对话框弹窗交互与真实 `~/Library/LaunchAgents` 登录重启触发**：LaunchAgent plist 读写回读已由临时目录单测验证，真实登录重启触发留最终验收；
- **Windows 真机验证**：HKCU Run 开机启动注册表项、WASAPI 采集、`WH_KEYBOARD_LL`、`SendInput`/UIPI 与 PowerShell 文件选择器均已通过 `x86_64-pc-windows-msvc` 零警告交叉编译检查，真机运行留 Windows 验收；
- **V5 后续切片范围**：内置默认中文模型封装进安装包、推理后 macOS `libmalloc` 滞留页优化与双平台正式签名公证。
