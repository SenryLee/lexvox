//! 平台原生系统能力封装：
//! - 开机启动登录项（macOS `~/Library/LaunchAgents/com.lexvox.app.plist` 真实注册/注销与回读；
//!   Windows `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 经 `advapi32` FFI 交叉编译就绪，真机待验）；
//! - 系统权限设置页跳转（麦克风 / 辅助功能）；
//! - 系统文件管理器打开文件夹；
//! - 录音起停短提示音；
//! - 原生文件/目录选择对话框（与可测路径输入框组成双模式，避免无头环境阻塞）。

use std::{
    env, io,
    path::{Path, PathBuf},
    process::Command,
};
#[cfg(any(target_os = "macos", test))]
use std::fs;

#[cfg(any(target_os = "macos", test))]
pub const LAUNCH_AGENT_LABEL: &str = "com.lexvox.app";

/// 系统隐私设置目标页。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemSettingsPane {
    Microphone,
    Accessibility,
    InputMonitoring,
}

/// 返回对应系统隐私设置页的深链接 URL（macOS 锚点已在 27.3 SecurityPrivacyExtension 核对）。
pub fn system_settings_url(pane: SystemSettingsPane) -> &'static str {
    #[cfg(target_os = "macos")]
    {
        match pane {
            SystemSettingsPane::Microphone => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
            }
            SystemSettingsPane::Accessibility => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            SystemSettingsPane::InputMonitoring => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
            }
        }
    }
    #[cfg(windows)]
    {
        match pane {
            SystemSettingsPane::Microphone => "ms-settings:privacy-microphone",
            SystemSettingsPane::Accessibility => "ms-settings:easeofaccess",
            SystemSettingsPane::InputMonitoring => "ms-settings:privacy",
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = pane;
        ""
    }
}

/// 返回当前运行二进制的签名 CDHash 与多副本路径告警（macOS 用于快速排查 TCC 绑错旧版/多份 .app）。
pub fn current_app_cdhash_and_copy_warning() -> (String, Option<String>) {
    #[cfg(target_os = "macos")]
    {
        let exe = match env::current_exe() {
            Ok(p) => p,
            Err(_) => return ("未知".to_owned(), None),
        };
        // 若在 .app 包内运行，定位到 .app 根目录做 codesign 查询
        let target = exe
            .ancestors()
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .unwrap_or(exe.as_path());
        let cdhash = Command::new("codesign")
            .args(["-dvvv"])
            .arg(target)
            .output()
            .ok()
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stderr);
                text.lines()
                    .find_map(|line| line.strip_prefix("CDHash=").map(|s| s.trim().to_owned()))
            })
            .unwrap_or_else(|| "未签名/未知".to_owned());

        let target_str = target.to_string_lossy();
        let apps_copy = Path::new("/Applications/LexVox.app");
        let warning = if target_str.ends_with(".app")
            && !target_str.starts_with("/Applications/LexVox.app")
            && apps_copy.exists()
        {
            Some(
                "检测到当前并非从 /Applications/LexVox.app 启动，且系统同时存在多份 LexVox.app 副本；易导致 macOS TCC 授权与运行副本错位。建议退出后仅从「应用程序/LexVox.app」启动。"
                    .to_owned(),
            )
        } else {
            None
        };
        (cdhash, warning)
    }
    #[cfg(not(target_os = "macos"))]
    {
        ("不适用".to_owned(), None)
    }
}

/// 激活当前应用到前台（macOS 从菜单栏托盘打开设置/诊断窗口时确保前置可见）。
pub fn activate_app() {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{c_char, c_void};
        #[link(name = "AppKit", kind = "framework")]
        unsafe extern "C" {}
        #[link(name = "objc")]
        unsafe extern "C" {
            fn objc_getClass(name: *const c_char) -> *const c_void;
            fn sel_registerName(name: *const c_char) -> *const c_void;
            fn objc_msgSend();
        }
        unsafe {
            let cls = objc_getClass(c"NSApplication".as_ptr());
            if cls.is_null() {
                return;
            }
            let sel_shared = sel_registerName(c"sharedApplication".as_ptr());
            let sel_activate = sel_registerName(c"activateIgnoringOtherApps:".as_ptr());
            let msg_shared: unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_activate: unsafe extern "C" fn(*const c_void, *const c_void, bool) =
                std::mem::transmute(objc_msgSend as *const ());
            let app = msg_shared(cls, sel_shared);
            if !app.is_null() {
                msg_activate(app, sel_activate, true);
            }
        }
    }
}

/// 将 macOS 主悬浮指示窗配置为全空间可见且失活不隐藏（确保用户切换到 TextEdit 等目标应用时
/// 小 mic 指示窗持续停留在光标旁且不抢夺输入焦点）。
pub fn configure_floating_window_non_hiding() {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{c_char, c_void};
        #[link(name = "AppKit", kind = "framework")]
        unsafe extern "C" {}
        #[link(name = "objc")]
        unsafe extern "C" {
            fn objc_getClass(name: *const c_char) -> *const c_void;
            fn sel_registerName(name: *const c_char) -> *const c_void;
            fn objc_msgSend();
        }
        // NSWindowCollectionBehaviorCanJoinAllSpaces (1 << 0) | FullScreenAuxiliary (1 << 8)
        const COLLECTION_BEHAVIOR: usize = (1 << 0) | (1 << 8);
        const NS_FLOATING_WINDOW_LEVEL: isize = 3;
        unsafe {
            let cls = objc_getClass(c"NSApplication".as_ptr());
            if cls.is_null() {
                return;
            }
            let sel_shared = sel_registerName(c"sharedApplication".as_ptr());
            let sel_windows = sel_registerName(c"windows".as_ptr());
            let sel_count = sel_registerName(c"count".as_ptr());
            let sel_obj_at = sel_registerName(c"objectAtIndex:".as_ptr());
            let sel_set_hides = sel_registerName(c"setHidesOnDeactivate:".as_ptr());
            let sel_set_behavior = sel_registerName(c"setCollectionBehavior:".as_ptr());
            let sel_set_level = sel_registerName(c"setLevel:".as_ptr());

            let msg_obj: unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_usize: unsafe extern "C" fn(*const c_void, *const c_void) -> usize =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_at: unsafe extern "C" fn(*const c_void, *const c_void, usize) -> *const c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_bool: unsafe extern "C" fn(*const c_void, *const c_void, bool) =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_set_usize: unsafe extern "C" fn(*const c_void, *const c_void, usize) =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_set_isize: unsafe extern "C" fn(*const c_void, *const c_void, isize) =
                std::mem::transmute(objc_msgSend as *const ());

            let app = msg_obj(cls, sel_shared);
            if app.is_null() {
                return;
            }
            let windows = msg_obj(app, sel_windows);
            if windows.is_null() {
                return;
            }
            let count = msg_usize(windows, sel_count);
            if count > 0 {
                let win = msg_at(windows, sel_obj_at, 0);
                if !win.is_null() {
                    msg_bool(win, sel_set_hides, false);
                    msg_set_usize(win, sel_set_behavior, COLLECTION_BEHAVIOR);
                    msg_set_isize(win, sel_set_level, NS_FLOATING_WINDOW_LEVEL);
                }
            }
        }
    }
}

/// 查询指定屏幕坐标（或主屏）所属显示器的逻辑矩形 `(x, y, width, height)`（左上角原点）。
/// 用于在多显示器环境下把说话小机器人固定锚定在「开始聆听时聚焦窗口所在显示器」的下方居中，绝不漂移。
pub fn active_display_bounds(focus_point: Option<(f64, f64)>) -> (f32, f32, f32, f32) {
    #[cfg(target_os = "macos")]
    {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct CGPoint {
            x: f64,
            y: f64,
        }
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct CGRect {
            x: f64,
            y: f64,
            w: f64,
            h: f64,
        }
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGMainDisplayID() -> u32;
            fn CGDisplayBounds(display: u32) -> CGRect;
            fn CGGetDisplaysWithPoint(
                point: CGPoint,
                max_displays: u32,
                displays: *mut u32,
                matching_display_count: *mut u32,
            ) -> i32;
        }
        let mut display_id = unsafe { CGMainDisplayID() };
        if let Some((fx, fy)) = focus_point
            && fx.is_finite()
            && fy.is_finite()
        {
            let mut matched: u32 = 0;
            let mut count: u32 = 0;
            let err = unsafe {
                CGGetDisplaysWithPoint(CGPoint { x: fx, y: fy }, 1, &mut matched, &mut count)
            };
            if err == 0 && count > 0 {
                display_id = matched;
            }
        }
        let b = unsafe { CGDisplayBounds(display_id) };
        if b.w > 320.0 && b.h > 240.0 {
            return (b.x as f32, b.y as f32, b.w as f32, b.h as f32);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = focus_point;
    let (w, h) = primary_screen_size();
    (0.0, 0.0, w, h)
}

/// 查询当前主屏幕逻辑尺寸 `(width, height)`，用于钳制设置窗口不越界。
pub fn primary_screen_size() -> (f32, f32) {
    #[cfg(target_os = "macos")]
    {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct CGRect {
            x: f64,
            y: f64,
            w: f64,
            h: f64,
        }
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGMainDisplayID() -> u32;
            fn CGDisplayBounds(display: u32) -> CGRect;
        }
        let b = unsafe { CGDisplayBounds(CGMainDisplayID()) };
        if b.w > 320.0 && b.h > 240.0 {
            return (b.w as f32, b.h as f32);
        }
    }
    (1440.0, 900.0)
}

/// 原生文件/目录选择器类型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilePickKind {
    Directory {
        title: String,
    },
    OpenFile {
        title: String,
    },
    SaveFile {
        title: String,
        default_name: String,
    },
}

/// 打开系统文件管理器定位指定目录。
pub fn open_folder(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("open").arg(path).status()?;
        if !status.success() {
            return Err(io::Error::other(format!("open 返回 {status}")));
        }
    }
    #[cfg(windows)]
    {
        Command::new("explorer.exe").arg(path).spawn()?;
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = path;
    }
    Ok(())
}

/// 打开系统权限设置页（麦克风 / 辅助功能 / 输入监控）。
pub fn open_system_settings(pane: SystemSettingsPane) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let url = system_settings_url(pane);
        let status = Command::new("open")
            .arg(url)
            .status()
            .map_err(|e| format!("无法打开系统设置：{e}"))?;
        if !status.success() {
            return Err(format!("打开系统设置返回异常状态：{status}"));
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let uri = system_settings_url(pane);
        Command::new("cmd")
            .args(["/C", "start", "", uri])
            .spawn()
            .map_err(|e| format!("无法打开 Windows 设置：{e}"))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = pane;
        Err("当前操作系统暂不支持自动跳转系统设置".into())
    }
}

/// 播放录音开始/结束短提示音（非阻塞，失败静默忽略绝不影响录音主链）。
pub fn play_chime(is_start: bool) {
    #[cfg(target_os = "macos")]
    {
        let sound = if is_start {
            "/System/Library/Sounds/Tink.aiff"
        } else {
            "/System/Library/Sounds/Pop.aiff"
        };
        if Path::new(sound).is_file() {
            let _ = Command::new("afplay").arg(sound).spawn();
        }
    }
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBeep(u_type: u32) -> i32;
        }
        let kind = if is_start { 0x0000_0040 } else { 0x0000_0000 };
        unsafe {
            MessageBeep(kind);
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = is_start;
    }
}

/// 在指定 LaunchAgents 目录中写入/移除 macOS LaunchAgent plist（便于单测在临时目录校验而不污染用户目录）。
#[cfg(any(target_os = "macos", test))]
pub fn set_launch_agent_in_dir(
    agents_dir: &Path,
    exe_path: &Path,
    enabled: bool,
) -> Result<(), String> {
    let plist_path = agents_dir.join(format!("{LAUNCH_AGENT_LABEL}.plist"));
    if !enabled {
        if plist_path.exists() {
            fs::remove_file(&plist_path)
                .map_err(|e| format!("移除开机启动项 {} 失败：{e}", plist_path.display()))?;
        }
        return Ok(());
    }
    fs::create_dir_all(agents_dir)
        .map_err(|e| format!("创建 LaunchAgents 目录失败：{e}"))?;
    let exe_escaped = xml_escape(&exe_path.to_string_lossy());
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe_escaped}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
</dict>
</plist>
"#
    );
    fs::write(&plist_path, plist)
        .map_err(|e| format!("写入开机启动项 {} 失败：{e}", plist_path.display()))?;
    Ok(())
}

/// 回读指定 LaunchAgents 目录中的开机启动项注册状态。
#[cfg(any(target_os = "macos", test))]
pub fn is_launch_agent_in_dir(agents_dir: &Path) -> bool {
    let plist_path = agents_dir.join(format!("{LAUNCH_AGENT_LABEL}.plist"));
    fs::read_to_string(&plist_path)
        .map(|s| s.contains(LAUNCH_AGENT_LABEL) && s.contains("<key>RunAtLoad</key>") && s.contains("<true/>"))
        .unwrap_or(false)
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// 回读当前系统的开机启动注册状态。
pub fn is_launch_at_login_enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        env::home_dir()
            .map(|h| is_launch_agent_in_dir(&h.join("Library/LaunchAgents")))
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        windows_autostart::is_enabled()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        false
    }
}

/// 真实注册或注销系统开机启动登录项。
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let home = env::home_dir().ok_or_else(|| "无法定位用户主目录".to_owned())?;
        let agents_dir = home.join("Library/LaunchAgents");
        let exe = env::current_exe().map_err(|e| format!("无法获取当前应用路径：{e}"))?;
        set_launch_agent_in_dir(&agents_dir, &exe, enabled)
    }
    #[cfg(windows)]
    {
        let exe = env::current_exe().map_err(|e| format!("无法获取当前应用路径：{e}"))?;
        windows_autostart::set_enabled(&exe, enabled)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = enabled;
        Err("当前平台暂不支持开机启动注册".into())
    }
}

/// 调用平台原生文件/目录选择对话框（应在后台线程调用，避免阻塞 UI 渲染循环）。
pub fn pick_path_blocking(kind: FilePickKind) -> Result<Option<PathBuf>, String> {
    #[cfg(target_os = "macos")]
    {
        let script = match kind {
            FilePickKind::Directory { title } => format!(
                "POSIX path of (choose folder with prompt \"{}\")",
                applescript_escape(&title)
            ),
            FilePickKind::OpenFile { title } => format!(
                "POSIX path of (choose file with prompt \"{}\")",
                applescript_escape(&title)
            ),
            FilePickKind::SaveFile {
                title,
                default_name,
            } => format!(
                "POSIX path of (choose file name with prompt \"{}\" default name \"{}\")",
                applescript_escape(&title),
                applescript_escape(&default_name)
            ),
        };
        let out = Command::new("osascript")
            .args(["-e", &script])
            .output()
            .map_err(|e| format!("无法调用系统文件选择器：{e}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if stderr.contains("-128") || stderr.contains("canceled") || stderr.contains("取消") {
                return Ok(None);
            }
            return Err(format!("系统文件选择器未能打开：{stderr}"));
        }
        let selected = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if selected.is_empty() {
            Ok(None)
        } else {
            Ok(Some(PathBuf::from(selected)))
        }
    }
    #[cfg(windows)]
    {
        let ps_script = match kind {
            FilePickKind::Directory { title } => format!(
                "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; $d.Description = '{}'; if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.SelectedPath }}",
                ps_escape(&title)
            ),
            FilePickKind::OpenFile { title } => format!(
                "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Title = '{}'; if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}",
                ps_escape(&title)
            ),
            FilePickKind::SaveFile {
                title,
                default_name,
            } => format!(
                "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.SaveFileDialog; $d.Title = '{}'; $d.FileName = '{}'; if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}",
                ps_escape(&title),
                ps_escape(&default_name)
            ),
        };
        let out = Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", &ps_script])
            .output()
            .map_err(|e| format!("无法调用 Windows 文件选择器：{e}"))?;
        if !out.status.success() {
            return Err("Windows 文件选择器返回异常".into());
        }
        let selected = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if selected.is_empty() {
            Ok(None)
        } else {
            Ok(Some(PathBuf::from(selected)))
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = kind;
        Err("当前环境不支持原生文件对话框，请直接在路径输入框中输入路径".into())
    }
}

#[cfg(target_os = "macos")]
fn applescript_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(windows)]
fn ps_escape(s: &str) -> String {
    s.replace('\'', "''")
}

#[cfg(windows)]
mod windows_autostart {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, path::Path};

    type HKEY = *mut c_void;
    const HKEY_CURRENT_USER: HKEY = 0x8000_0001usize as HKEY;
    const KEY_READ: u32 = 0x0002_0019;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const ERROR_SUCCESS: i32 = 0;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            h_key: HKEY,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut HKEY,
        ) -> i32;
        fn RegQueryValueExW(
            h_key: HKEY,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            h_key: HKEY,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegDeleteValueW(h_key: HKEY, lp_value_name: *const u16) -> i32;
        fn RegCloseKey(h_key: HKEY) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const VALUE_NAME: &str = "LexVox";

    pub fn is_enabled() -> bool {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
        };
        if rc != ERROR_SUCCESS || hkey.is_null() {
            return false;
        }
        let mut val_type = 0u32;
        let mut size = 0u32;
        let query = unsafe {
            RegQueryValueExW(
                hkey,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut val_type,
                std::ptr::null_mut(),
                &mut size,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        query == ERROR_SUCCESS && size > 2
    }

    pub fn set_enabled(exe_path: &Path, enabled: bool) -> Result<(), String> {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(VALUE_NAME);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS || hkey.is_null() {
            return Err(format!("无法打开 Windows 启动项注册表键（错误码 {rc}）"));
        }
        let op_rc = if enabled {
            let quoted = format!("\"{}\"", exe_path.display());
            let data = to_wide(&quoted);
            let byte_len = (data.len() * 2) as u32;
            unsafe {
                RegSetValueExW(
                    hkey,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr() as *const u8,
                    byte_len,
                )
            }
        } else {
            let del = unsafe { RegDeleteValueW(hkey, name.as_ptr()) };
            // ERROR_FILE_NOT_FOUND (2) 视作已注销
            if del == 2 { ERROR_SUCCESS } else { del }
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if op_rc != ERROR_SUCCESS {
            return Err(format!("写入 Windows 开机启动注册表失败（错误码 {op_rc}）"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_launch_agent_plist_registers_reads_back_and_unregisters() {
        let dir = env::temp_dir().join(format!(
            "lexvox-launch-agent-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fake_exe = PathBuf::from("/Applications/LexVox.app/Contents/MacOS/lexvox-app");

        assert!(!is_launch_agent_in_dir(&dir));
        set_launch_agent_in_dir(&dir, &fake_exe, true).expect("应成功写入 LaunchAgent plist");
        assert!(is_launch_agent_in_dir(&dir));

        let raw = fs::read_to_string(dir.join(format!("{LAUNCH_AGENT_LABEL}.plist"))).unwrap();
        assert!(raw.contains("/Applications/LexVox.app/Contents/MacOS/lexvox-app"));
        assert!(raw.contains("<key>RunAtLoad</key>"));

        set_launch_agent_in_dir(&dir, &fake_exe, false).expect("应成功移除 LaunchAgent plist");
        assert!(!is_launch_agent_in_dir(&dir));
        let _ = fs::remove_dir_all(&dir);
    }
}
