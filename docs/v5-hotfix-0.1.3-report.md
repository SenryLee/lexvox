# LexVox v0.1.3 缺陷复查与原始事件诊断报告（第 2 轮 Fn 排障）

**日期**：2026-12-30  
**分支**：`feat/v0-scaffold`（仅本地提交，未 push）  
**版本**：`0.1.2 → 0.1.3`（SemVer 补丁）

---

## 一、结论先行

1. **本轮未宣称「物理 Fn 已修好」**：当前无物理 Fn 送达实证，因负责人 0.1.2 真机复验失败的**直接根因是 macOS `tccd` 拒绝授权（旧版 CDHash 错配 + 多副本并存）**，物理键盘事件尚未穿过系统 TCC 门禁到达 LexVox：
   - `/usr/bin/log show` 抓取的 `tccd` 原始日志证实：负责人在 09:18（`PID 42587`）与 11:18（`PID 24051`）实际运行的均是仓库内的 **`dist/LexVox.app`（`v0.1.2`，`CDHash=74453ed40a09d347f097e8b9277d5885142299f2`）**，且同时存在 `/Applications/LexVox.app`（同样是 `0.1.2`）两份副本。
   - 全部 5 次运行中，麦克风已由系统弹窗自动更新并授权，但 **`kTCCServiceListenEvent`（输入监控）与 `kTCCServiceAccessibility`（辅助功能）连续 5 次全部返回 `false`**。
   - `tccd` 明确报错：`Failed to match existing code requirement for subject com.lexvox.app and service kTCCServiceListenEvent`（及 `kTCCServiceAccessibility`），将数据库里残留的 **v0.1.1** `cdhash H"090c47e6bf6af9320beaeb97770b7fb5401dec63"` 与正在运行的 **v0.1.2** `cdhash H"74453ed40a09d347f097e8b9277d5885142299f2"` 对比后直接拒放。
   - **关键机制差异**：macOS 27.3 对 `Microphone` 在 CDHash 漂移时会重新弹窗覆盖旧记录；但对 `ListenEvent` / `Accessibility`，**在系统设置里仅拨动开关不会刷新 ad-hoc 签名的 CDHash**，必须点 **`−`** 移除旧条目再 **`+`** 重选，或执行 `tccutil reset ListenEvent com.lexvox.app && tccutil reset Accessibility com.lexvox.app`。
2. **关于是否切换默认触发键的判定**：
   - `ioreg` 查明本机仅有一块内置苹果键盘（`Apple Internal Keyboard / Trackpad`，`VendorID=1452`，`ProductID=835`，`Built-In=Yes`，`Transport=SPI`），无外接键盘，`AppleFnUsageType=0`（无系统劫持），`fnState` 未设（FnLock 关闭）。
   - 因此前所有运行均被 `tccd` 在事件到达前拦断，**尚无「其他键计数 > 0 而 Fn 计数 = 0」的硬件拒绝证据**。因此 `v0.1.3` **暂保留 `Fn / Globe` 为默认主键**（并同时监听 `Option + Space` 备用键），同时新增单键候选 **`Right Option`（`keycode 61`）**，并在诊断页内置自动判据：一旦物理复验出现「其他键计数 > 0 且物理 Fn 计数 = 0」，界面立即弹窗警示并提供**一键切到 `Option + Space` 或 `Right Option`**。
3. **对 0.1.2 报告的明确更正**：
   - 上一轮 `v0.1.2` 虽修了 `CFRunLoopRunInMode` 伪模式与三项权限请求，但存在 4 处导致本轮无法一锤定音的缺口，已在 `v0.1.3` 全部补齐：
     1. 0.1.2 无原始键盘事件计数与本地事件日志，无法区分「TCC 拦断（总事件=0）」「键盘不送 Fn（其他键>0、Fn=0）」「状态机拒收（Fn>0、未进聆听）」；
     2. 0.1.2 `event_tap_callback` 内使用了阻塞 `Mutex::lock()`，存在高并发触发 `kCGEventTapDisabledByTimeout` 风险；`v0.1.3` 已改为无锁 `AtomicU64` + 有界 `try_send(256)`，并在回调外写 `0600` 滚动日志；
     3. 0.1.2 `CFRunLoopAddSource` 用 `kCFRunLoopCommonModes` 而 `CFRunLoopRunInMode` 用 `kCFRunLoopDefaultMode`（虽实测后台线程均可调度，但模式名未严格统一）；`v0.1.3` 统一为 `kCFRunLoopDefaultMode` 并新增 `kCGHIDEventTap → kCGSessionEventTap` 回退；
     4. 0.1.2 未在界面暴露 `CDHash`、未告警 `dist/LexVox.app` 与 `/Applications/LexVox.app` 多副本错位、也未提供一键复制 `tccutil reset` 命令。

---

## 二、第 1 步：负责人实际运行版本与 TCC 证据

### 1. 本机两份 `.app` 核对（修复前快照）

| 路径 | `CFBundleShortVersionString` | `CFBundleIdentifier` | 修改时间 | `CDHash` | 签名类型 |
|---|---|---|---|---|---|
| `/Applications/LexVox.app` | `0.1.2` | `com.lexvox.app` | `2026-12-30 09:08:45` | `74453ed40a09d347f097e8b9277d5885142299f2` | `adhoc` (`TeamIdentifier=not set`) |
| `dist/LexVox.app` | `0.1.2` | `com.lexvox.app` | `2026-12-30 09:08:45` | `74453ed40a09d347f097e8b9277d5885142299f2` | `adhoc` (`TeamIdentifier=not set`) |

- 检查时系统无残留 `lexvox-app` 进程；`mdfind "kMDItemCFBundleIdentifier == 'com.lexvox.app'"` 证实上述两份副本并存。

### 2. 应用日志与 `tccd` 系统日志证据

- **应用日志**（`~/Library/Application Support/LexVox/logs/lexvox.log`）：负责人于 09:18（2 次）与 11:17–11:18（3 次）共启动 `v0.1.2` 5 次，每次启动均记录：
  - `mic=Authorized`（首次为 `NotDetermined → Authorized`）
  - `input_monitoring=false`、`accessibility=false`、`tap_created=true`、`tap_enabled=true`、`perm=false`
  - 期间点击过「复检权限并重连热键」，结果仍为 `input_monitoring=false`、`accessibility=false`。
- **`tccd` 日志**（`/usr/bin/log show --predicate 'subsystem == "com.apple.TCC"' --start '2026-12-30 09:17:00' --end '2026-12-30 09:20:00'` 与 `11:17:00–11:20:00`）：
  - 实际运行可执行路径为 `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox.app/Contents/MacOS/lexvox-app`（`PID 42587`、`PID 24051`），即负责人双击了 `dist/LexVox.app` 而非 `/Applications/LexVox.app`；
  - 针对 `kTCCServiceListenEvent` 与 `kTCCServiceAccessibility`，`tccd` 均输出：
    ```text
    Failed to match existing code requirement for subject com.lexvox.app and service kTCCServiceListenEvent
    # 数据库旧项：cdhash H"090c47e6bf6af9320beaeb97770b7fb5401dec63" (v0.1.1)
    # 当前进程项：cdhash H"74453ed40a09d347f097e8b9277d5885142299f2" (v0.1.2)
    ```
- **结论**：负责人实际跑的是 **`dist/LexVox.app`（`v0.1.2`）**，因 TCC 数据库里残留 **v0.1.1** 的 ad-hoc CDHash，且 `/Applications` 与 `dist/` 双副本并存，导致「输入监控」与「辅助功能」始终被 `tccd` 拒放。

---

## 三、第 2 步：事件层、RunLoop 与 macOS 27.3 权限实证

- **系统环境**：`sw_vers` → `macOS 27.3`（`BuildVersion 26C62`，`arm64`）。
- **打包 `.app` Finder 方式启动验证**（`open -n dist/LexVox.app`，`v0.1.3`，`PID 5965`，`PPID 1`）：
  - **热键线程存活与零忙等**：`sample 5965 1` 抓得 `Thread_47034: lexvox-macos-hotkey` 全部 `553/553` 采样位于 `_CFRunLoopRunSpecificWithOptions → __CFRunLoopRun → __CFRunLoopServiceMachPort → mach_msg2_trap`，无空转、无退出。
  - **悬浮窗出现**：`CGWindowListCopyWindowInfo` 检得 `wid=181 layer=3 bounds={X=80, Y=100, Width=468, Height=214} name=LexVox`。
  - **Tap 放置、掩码与 RunLoop 模式一致性**（`logs/hotkey-events.log` 实录）：
    ```text
    [TAP_INIT] placement=kCGHIDEventTap options=ListenOnly mask=0x1c00 (KeyDown|KeyUp|FlagsChanged) add_mode=kCFRunLoopDefaultMode run_mode=kCFRunLoopDefaultMode enabled=true listen_access=false ax_trusted=false
    ```
    - Placement 优先 `kCGHIDEventTap`，仅在返回空句柄时自动回退 `kCGSessionEventTap`；
    - 事件掩码 `0x1c00` = `(1 << 10) | (1 << 11) | (1 << 12)`，精确覆盖 `KeyDown`、`KeyUp`、`FlagsChanged`；
    - `CFRunLoopAddSource` 与 `CFRunLoopRunInMode` 严格统一为 `kCFRunLoopDefaultMode`（并经独立 Swift 后台线程实测 `CFRunLoopRunInMode(kCFRunLoopDefaultMode, ...)` 正常调度默认模式源，`ret=3`、`defaultTimerFired=6/6`）；
    - `kCGEventTapDisabledByTimeout` / `kCGEventTapDisabledByUserInput` 回调立即 `CGEventTapEnable(tap, true)` 并按类型原子计数，回调体内零阻塞锁、零文件 I/O，消除超时被禁隐患。
  - **macOS 27.3 受限句柄实测行为**：当 `CGPreflightListenEventAccess() == false` 且 `CGRequestListenEventAccess() == false` 时，`CGEventTapCreate(kCGHIDEventTap, ..., ListenOnly, 0x1c00, ...)` **仍返回非空且 `CGEventTapIsEnabled == true` 的受限句柄**，WindowServer 静默丢弃跨应用按键。LexVox 通过 `HotkeyDiagnostics::is_effectively_active()` 强制要求 `permission_granted == true`，因此日志与 UI 如实报红并给出 CDHash 错配提示，不伪报就绪。

---

## 四、第 3 步：原始键盘事件诊断落地

- **默认开启、不含录音与转写内容**：每次启动自动将原始事件与状态机迁移写入 `<DataDir>/logs/hotkey-events.log`（权限 `0600`，单文件上限 256 KiB 自动轮转至 `.1`）。
- **无锁采集管线**：`event_tap_callback` 仅做原子计数（`raw_flags_changed_count`、`raw_key_down_count`、`raw_key_up_count`、`fn_event_count`、`fallback_event_count`、`disabled_by_timeout_count`、`disabled_by_user_input_count`）与有界非阻塞 `try_send(256)`（满则记 `raw_dropped_log_count`）；所有解码、文件落盘与日志格式化均在 RunLoop 线程回调外执行。
- **高级页诊断区（托盘「权限与诊断…」直达）新增呈现**：
  1. **三项核心计数卡片**：`原始事件`（`flagsChanged + keyDown + keyUp`）、`物理 Fn 计数`、`备用键计数`；
  2. **Tap 详情**：`placement`、`mask`、`add_mode` / `run_mode`、`runloop_ticks`、`被禁次数（超时/用户输入）` 与 `重启用成功/失败`；
  3. **最近原始事件**（类型 + `keycode` + `flags` + 时间戳）与 **最近状态机迁移及原因**（如 `Idle -> RequestStartListening`、`Idle -> Listening`、`Listening(Locked)`）；
  4. **当前运行副本 `CDHash` 与多副本冲突告警**（当从 `dist/LexVox.app` 等非 `/Applications/LexVox.app` 路径启动且系统存在多份 `.app` 时醒目提示）；
  5. **三个一键操作按钮**：「一键复制诊断文本」「复制 TCC 重置命令」（`tccutil reset ListenEvent com.lexvox.app && tccutil reset Accessibility com.lexvox.app`）「打开日志目录」。

---

## 五、第 4 步：本机键盘类型与触发键判定口径

- **HID 设备核查**（`ioreg -r -c IOHIDDevice`）：
  - 仅检出 1 个内置键盘：`Product="Apple Internal Keyboard / Trackpad"`、`Manufacturer="Apple Inc."`、`VendorID=1452`、`ProductID=835`、`Built-In=Yes`、`Transport=SPI`、`KeyboardLanguage="Simplified Chinese Keyboard"`；未接任何外接蓝牙/USB 键盘。
  - `defaults read com.apple.HIToolbox AppleFnUsageType` = `0`（按下地球键无动作），`com.apple.keyboard.fnState` 未设置（FnLock 关）。
- **物理复验三档判定口径**（已固化进诊断区自动提示）：
  1. **若 `原始事件 == 0`**：事件未进入 Tap，属于 macOS 输入监控 TCC 未对当前 `CDHash` 生效（先执行 TCC 重置并重启 `/Applications/LexVox.app`）。
  2. **若 `原始事件 > 0` 且 `备用键计数 > 0` 但 `物理 Fn 计数 == 0`**：说明该键盘/系统路径不向第三方 `CGEventTap` 投递 Fn 事件 → 诊断区自动亮黄告警，负责人直接点一键切到 **`Option + Space`** 或新增单键 **`Right Option`（`keycode 61`）**，不再使用 Fn。
  3. **若 `物理 Fn 计数 > 0` 但未进入 `Listening`**：查看「最近状态机迁移及原因」即可定位是麦克风权限/设备报错还是状态机拦截。

---

## 六、第 5 步：合成自测结果（严格区分合成证据与物理证据）

> 以下仅证明 **Tap 线程存活 + 解码器（正常 Fn / FnLock 反转） + 状态机 + 音频采集 + 悬浮窗** 内部链路打通，**不替代物理 Fn 按键证据**；且代码已强制约定合成自测**不增加** `raw_*` 或 `fn_event_count`。

1. **Finder 路径打包启动（`open -n dist/LexVox.app`，独立隔离 DataDir，未授权态）**：
   - `PID 5965`、`PPID 1`、`lexvox-macos-hotkey` 线程 `553/553` 样本稳定挂起于 `mach_msg2_trap`；
   - 悬浮窗可见（`wid=181 layer=3 468x214`）；
   - `hotkey-events.log`（`0600`）完整记录 `[TAP_INIT]`、`[SYNTHETIC_SELFTEST] decoder_normal=true decoder_fnlock=true` 与 `[SM_TRANSITION] Idle -> RequestStartListening -> Error（明确报无麦克风权限）`。
2. **打包二进制内置自测与真实麦探针（终端运行 `dist/LexVox.app/Contents/MacOS/lexvox-app --self-test --mic-probe-ms 1400`，继承终端进程已有的 `mic=Authorized` 与 `input_monitoring=true`，`accessibility=false`）**：
   - 真实 CoreAudio 采音：`device="MacBook Pro麦克风"`、`frames=112`、`non_zero=110`、`rms=0.001297`、`peak=0.002457`、`dbfs=-57.7`；
   - `MultiCopyWarning` 正确触发并点名非 `/Applications/LexVox.app` 启动风险；
   - 合成 Fn `FlagsChanged kc=63 secFn=1→0` 成功驱动完整状态机迁徙：
     ```text
     [SM_TRANSITION] Idle -> RequestStartListening（事件：TriggerDown(Fn / Globe) @2107ms）
     [SM_TRANSITION] Idle -> Listening（已开录，触发：TriggerDown(Fn / Globe) @2107ms，音频源：MacBook Pro麦克风）
     [SM_TRANSITION] Listening(Locked)（短按进入锁定录音，再按一次停止：TriggerUp(Fn / Globe) @2127ms）
     ```
   - 结束状态：`final_phase=Listening`、`final_error=None`，同时 `raw_flags_changed_count=0`、`fn_event_count=0`（零污染物理计数）。
   - 系统级 `CGEventPost` 合成回环因 `AXIsProcessTrusted=false` 跳过并如实记录原因。

---

## 七、第 6 步：v0.1.3 打包产物与测试门禁

- **测试与静态检查**：
  - `cargo test --workspace`：**82 passed, 0 failed, 0 ignored**（较 0.1.2 的 80 项新增 2 项：`mac_right_option_decodes_without_colliding_with_left_option`、`raw_event_log_writes_and_rotates_without_panicking`，并补强 `hotkey_self_test` 对 `last_sm_transition` 的断言）；
  - `cargo clippy --workspace --all-targets -- -D warnings`：**0 警告**；
  - `cargo check --workspace --all-targets --target x86_64-pc-windows-msvc`：**0 警告**；
  - `crates/lexvox-app/src/` 「待推出 / 即将推出 / 占位」检索：**0 命中**。
- **打包产物**（`./scripts/package-macos.sh`，ad-hoc 签名，通过 `codesign --verify --deep --strict`，完整保留 `0.1.0`/`0.1.1`/`0.1.2`）：
  - `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox.app`（`CFBundleShortVersionString=0.1.3`，`CDHash=63227ca2b78fd8d8487ed4e72c4b5f8ae9514708`）
  - `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.3-macos-arm64.dmg`（`49,613,493` 字节 / `49.61 MB`）
  - `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.3-macos-arm64.zip`（`48,145,389` 字节 / `48.15 MB`）

---

## 八、负责人最短真机复验脚本（v0.1.3，约 1 分钟）

1. **覆盖安装（切勿直接双击 `dist/LexVox.app`）**：
   - 先退出所有正在运行的 LexVox；
   - 双击 `/Users/senrylee/Coding/projects/法锤语音输入法/dist/LexVox-0.1.3-macos-arm64.dmg`，把 `LexVox.app` 拖进「应用程序」并**替换**；
   - 仅从 **`/Applications/LexVox.app`** 启动（右键 → 打开）。
2. **清空旧版 CDHash 并重授 3 项权限（最关键一步）**：
   - 打开「终端」运行一条命令（只清 LexVox 自己，不影响任何其他应用）：
     ```sh
     tccutil reset ListenEvent com.lexvox.app && tccutil reset Accessibility com.lexvox.app
     ```
     （或在「系统设置 → 隐私与安全性 → 输入监控 / 辅助功能」里，先把旧 `LexVox` 点 **`−`** 删掉，再点 **`+`** 选 `/Applications/LexVox.app` 开启）
   - 启动 `/Applications/LexVox.app`，在弹窗或「系统设置 → 隐私与安全性」打开 **麦克风 / 输入监控 / 辅助功能** 3 项，退出并重开一次 LexVox。
3. **打开诊断页看 3 个计数**：
   - 菜单栏点 LexVox 托盘图标 → **「权限与诊断…」**（设置窗「高级」页顶部）；
   - 确认顶部显示 **`v0.1.3`**、无多副本告警、三项权限全绿、Tap「已建立且运行中」。
4. **物理按键实测（各按 5 次）**：
   - 盯着诊断区 3 个计数：**`原始事件`**、**`物理 Fn 计数`**、**`备用键计数`**；
   - 连按 **Fn / 地球键** 5 次（每次间隔 ~1 秒）；
   - 再连按 **Option + Space** 5 次。
   - **预期结果**：
     - 理想态：`原始事件 >= 20`、`物理 Fn 计数 >= 10`（按下+松开）、`备用键计数 >= 5`，且按下即见悬浮窗进入「聆听」；
     - 若 `原始事件 > 0`、`备用键计数 >= 5` 而 `物理 Fn 计数 == 0`：本机内置键盘不送 Fn 给第三方 Tap，直接点界面提示的 **「切到 Option + Space」或「切到 Right Option」** 即可正常语音输入；
     - 若 `原始事件 == 0`：输入监控仍未绑定到 `v0.1.3`（`CDHash=63227ca2...`）。
5. **发回什么**：
   - 在诊断页点 **「一键复制诊断文本」** 直接粘贴发回（不含录音与转写内容），附一张诊断区 3 个计数卡片截图即可。
