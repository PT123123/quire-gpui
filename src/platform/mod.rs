use std::path::Path;
use std::sync::mpsc::Sender;

pub enum ShellEvent {
    ShowMain,
    QuickNote,
    Quit,
    McpCall(crate::mcp_tools::McpJob),
}

pub fn open_folder(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    let mut command = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    command
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("无法打开目录 {}：{error}", path.display()))
}

pub type ServiceHandle = Box<dyn std::any::Any + Send>;
pub const HOTKEY_ALT_N: u8 = 1;
pub const HOTKEY_ALT_M: u8 = 2;

/// Make fatal database startup failures visible when the application is
/// launched without a console. The detailed anyhow chain is still printed by
/// `main` for diagnostics.
pub fn show_startup_error(message: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let text = std::ffi::OsStr::new(message)
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let title = std::ffi::OsStr::new("Quire GPUI — 无法启动")
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        unsafe extern "system" {
            fn MessageBoxW(hwnd: isize, text: *const u16, title: *const u16, kind: u32) -> i32;
        }
        const MB_OK: u32 = 0x0000;
        const MB_ICONERROR: u32 = 0x0010;
        const MB_TASKMODAL: u32 = 0x2000;
        unsafe {
            MessageBoxW(
                0,
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR | MB_TASKMODAL,
            );
        }
    }
    #[cfg(not(windows))]
    eprintln!("Quire GPUI startup error: {message}");
}

pub struct Services {
    pub handles: Vec<ServiceHandle>,
    pub tray_available: bool,
    pub event_tx: Sender<ShellEvent>,
    pub set_hotkey: std::sync::Arc<dyn Fn(u8, bool) -> Result<(), String> + Send + Sync>,
}

#[cfg(windows)]
pub fn set_theme(theme: &str) {
    tray::set_theme_mode(tray::theme_mode_of(theme));
}

#[cfg(not(windows))]
pub fn set_theme(_theme: &str) {}

/// Give the GPUI build a stable Windows taskbar identity separate from Slint Quire.
#[cfg(windows)]
pub fn set_application_id() {
    use std::os::windows::ffi::OsStrExt;

    let app_id = std::ffi::OsStr::new("PT123123.Quire.GPUI")
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
    }
    let result = unsafe { SetCurrentProcessExplicitAppUserModelID(app_id.as_ptr()) };
    if result < 0 {
        eprintln!("Quire GPUI: could not set Windows AppUserModelID (HRESULT {result:#x})");
    }
}

#[cfg(not(windows))]
pub fn set_application_id() {}

/// Point this user's login-startup entry at the executable that is running now.
///
/// The workshop lays each release down under a versioned file name, so a value
/// written once at install time goes stale on the next deploy. Rewriting it on
/// every normal launch keeps the entry honest without an external script. The
/// value name is separate from the Slint build's own `Quire` entry: the two
/// desktops are independent and each maintains only its own line.
#[cfg(windows)]
pub fn register_start_at_login() -> Result<(), String> {
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const ERROR_SUCCESS: i32 = 0;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegCreateKeyExW(
            key: isize,
            sub_key: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            access: u32,
            security: *const core::ffi::c_void,
            result: *mut isize,
            disposition: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            key: isize,
            name: *const u16,
            reserved: u32,
            kind: u32,
            data: *const u8,
            bytes: u32,
        ) -> i32;
        fn RegCloseKey(key: isize) -> i32;
    }

    let exe = std::env::current_exe().map_err(|error| format!("无法定位程序路径：{error}"))?;
    let command = format!("\"{}\" --autostart", exe.display());
    let sub_key = "Software\\Microsoft\\Windows\\CurrentVersion\\Run"
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let value_name = "Quire GPUI"
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let value_data = command.encode_utf16().chain(Some(0)).collect::<Vec<_>>();

    let mut key: isize = 0;
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub_key.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("无法打开 Run 注册表键（错误 {status}）"));
    }
    let status = unsafe {
        RegSetValueExW(
            key,
            value_name.as_ptr(),
            0,
            REG_SZ,
            value_data.as_ptr() as *const u8,
            (value_data.len() * std::mem::size_of::<u16>()) as u32,
        )
    };
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        return Err(format!("无法写入 Quire GPUI 自启值（错误 {status}）"));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn register_start_at_login() -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
mod hotkeys;
#[cfg(windows)]
mod tray;

#[cfg(windows)]
pub fn install(tx: Sender<ShellEvent>) -> Services {
    let event_tx = tx.clone();
    let mut services: Vec<ServiceHandle> = Vec::new();
    let show = tx.clone();
    let quick_note = tx.clone();
    let tray_available = match tray::install(
        Box::new(move || {
            let _ = show.send(ShellEvent::ShowMain);
        }),
        Box::new(move || {
            let _ = quick_note.send(ShellEvent::QuickNote);
        }),
        Box::new({
            let quit = tx.clone();
            move || {
                let _ = quit.send(ShellEvent::Quit);
            }
        }),
    ) {
        Ok(tray) => {
            services.push(Box::new(tray));
            true
        }
        Err(error) => {
            eprintln!("Quire GPUI: tray unavailable: {error}");
            false
        }
    };
    let mut set_hotkey: std::sync::Arc<dyn Fn(u8, bool) -> Result<(), String> + Send + Sync> =
        std::sync::Arc::new(|_, _| Err("global hotkeys are unavailable".into()));
    match hotkeys::install(
        Box::new({
            let quick = tx.clone();
            move || {
                let _ = quick.send(ShellEvent::QuickNote);
            }
        }),
        Box::new(move || {
            let _ = tx.send(ShellEvent::ShowMain);
        }),
    ) {
        Ok(hotkeys) => {
            let hotkeys = std::sync::Arc::new(hotkeys);
            let control = hotkeys.clone();
            set_hotkey = std::sync::Arc::new(move |id, on| control.set_enabled(id, on));
            services.push(Box::new(hotkeys));
        }
        Err(error) => eprintln!("Quire GPUI: global hotkeys unavailable: {error}"),
    }
    Services {
        handles: services,
        tray_available,
        event_tx,
        set_hotkey,
    }
}

#[cfg(not(windows))]
pub fn install(_tx: Sender<ShellEvent>) -> Services {
    Services {
        handles: Vec::new(),
        tray_available: false,
        event_tx: _tx,
        set_hotkey: std::sync::Arc::new(|_, _| Err("global hotkeys are Windows-only".into())),
    }
}

/// Give the window the app's own icon.
///
/// GPUI creates the window with no icon of its own (`class.icon = 0`), so
/// Windows draws the generic "an application window" picture on the taskbar
/// button and in the Alt+Tab list. The app *does* have an icon — the exe
/// carries it as `IDI_MAIN`, the same resource the tray icon reads — and the
/// taskbar button is where a person looks for it. `WM_SETICON` is what both
/// the taskbar and the Alt+Tab list read, and the sizes are the system's own:
/// the big one for the taskbar, the small one for the title bar.
///
/// The images are loaded shared, so they live as long as the process and
/// nothing has to destroy them on the way out.
pub fn set_window_icon(window: &gpui::Window) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            const WM_SETICON: u32 = 0x0080;
            const ICON_BIG: usize = 1;
            const ICON_SMALL: usize = 0;
            const IMAGE_ICON: u32 = 1;
            const LR_SHARED: u32 = 0x8000;
            const SM_CXICON: i32 = 11;
            const SM_CYICON: i32 = 12;
            const SM_CXSMICON: i32 = 49;
            const SM_CYSMICON: i32 = 50;
            unsafe extern "system" {
                fn GetModuleHandleW(module: *const u16) -> isize;
                fn LoadImageW(
                    module: isize,
                    name: *const u16,
                    kind: u32,
                    width: i32,
                    height: i32,
                    flags: u32,
                ) -> isize;
                fn SendMessageW(window: isize, message: u32, wparam: usize, lparam: isize)
                -> isize;
                fn GetSystemMetrics(index: i32) -> i32;
            }
            unsafe {
                let module = GetModuleHandleW(std::ptr::null());
                // `MAKEINTRESOURCE(101)`: the id the resource script gives the
                // brand icon, the same one the tray reads.
                let big = LoadImageW(
                    module,
                    101 as *const u16,
                    IMAGE_ICON,
                    GetSystemMetrics(SM_CXICON),
                    GetSystemMetrics(SM_CYICON),
                    LR_SHARED,
                );
                let small = LoadImageW(
                    module,
                    101 as *const u16,
                    IMAGE_ICON,
                    GetSystemMetrics(SM_CXSMICON),
                    GetSystemMetrics(SM_CYSMICON),
                    LR_SHARED,
                );
                if big != 0 {
                    SendMessageW(handle.hwnd.get(), WM_SETICON, ICON_BIG, big);
                }
                if small != 0 {
                    SendMessageW(handle.hwnd.get(), WM_SETICON, ICON_SMALL, small);
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

pub fn set_main_window_visible(window: &gpui::Window, visible: bool) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            let command = if visible { 5 } else { 0 };
            unsafe extern "system" {
                fn ShowWindow(hwnd: isize, command: i32) -> i32;
            }
            unsafe {
                ShowWindow(handle.hwnd.get(), command);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (window, visible);
}

/// Drive the native maximize/restore state: the title bar's drawn button and
/// the isolated desktop smoke path. The request is posted, not waited for, so
/// `WM_SIZE` arrives from the message loop once the click listener has let go
/// of the window — delivered synchronously, gpui can't re-enter the window to
/// take the new bounds and keeps laying out at the old size.
pub fn set_main_window_maximized(window: &gpui::Window, maximized: bool) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            const SW_RESTORE: i32 = 9;
            const SW_MAXIMIZE: i32 = 3;
            unsafe extern "system" {
                fn ShowWindowAsync(hwnd: isize, command: i32) -> i32;
            }
            unsafe {
                ShowWindowAsync(
                    handle.hwnd.get(),
                    if maximized { SW_MAXIMIZE } else { SW_RESTORE },
                );
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (window, maximized);
}

/// Let DWM draw the standard rounded corners (and its drop shadow) around the
/// custom-titlebar window. Normal windows get the Windows 11 round radius;
/// maximized or fullscreen windows stay square, as the system chrome does.
/// The corner-preference attribute exists on Windows 11+; older systems simply
/// ignore it, so the call is fire-and-forget.
pub fn sync_window_frame(window: &gpui::Window) {
    // The headless test window has no native handle and its `window_handle`
    // implementation panics, so DWM work only belongs to the real app.
    #[cfg(all(windows, not(test)))]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
            const DWMWCP_DONOTROUND: i32 = 1;
            const DWMWCP_ROUND: i32 = 2;
            let preference = if window.is_maximized() || window.is_fullscreen() {
                DWMWCP_DONOTROUND
            } else {
                DWMWCP_ROUND
            };
            #[link(name = "dwmapi")]
            unsafe extern "system" {
                fn DwmSetWindowAttribute(
                    window: isize,
                    attribute: u32,
                    value: *const core::ffi::c_void,
                    size: u32,
                ) -> i32;
            }
            unsafe {
                let _ = DwmSetWindowAttribute(
                    handle.hwnd.get(),
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&preference as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
    }
    #[cfg(not(all(windows, not(test))))]
    let _ = window;
}

pub fn main_window_visible(window: &gpui::Window) -> bool {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(handle) = handle.as_raw()
        {
            unsafe extern "system" {
                fn IsWindowVisible(hwnd: isize) -> i32;
            }
            return unsafe { IsWindowVisible(handle.hwnd.get()) != 0 };
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        true
    }
}

/// Open a local file with the operating system's registered default handler.
pub fn open_with_default(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let path = path
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let operation = "open".encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: isize,
                operation: *const u16,
                file: *const u16,
                parameters: *const u16,
                directory: *const u16,
                show: i32,
            ) -> isize;
        }
        let result = unsafe {
            ShellExecuteW(
                0,
                operation.as_ptr(),
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if result as usize <= 32 {
            Err(format!(
                "Windows 无法打开文件（错误码 {}）",
                result as usize
            ))
        } else {
            Ok(())
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// One handoff channel per database: the pipe name hashes the canonical
/// database path, so isolated `--db` instances (smoke tests, parallel
/// workspaces) never hand off to each other.
pub fn handoff_pipe_name(path: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325; // FNV-1a 64
    for byte in path.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("\\\\.\\pipe\\quire-gpui-show-{hash:016x}")
}

/// Parse `major.minor.patch` for deciding which of two running builds wins.
fn version_tuple(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

#[cfg(windows)]
pub(crate) fn write_handoff(path: &Path, command: &[u8]) -> bool {
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const INVALID_HANDLE_VALUE: isize = -1;
    unsafe extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const core::ffi::c_void,
            disposition: u32,
            flags: u32,
            template: *const core::ffi::c_void,
        ) -> isize;
        fn WriteFile(
            handle: isize,
            buffer: *const u8,
            count: u32,
            written: *mut u32,
            overlapped: *const core::ffi::c_void,
        ) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    let name = handoff_pipe_name(path)
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut written = 0u32;
    let delivered = unsafe {
        WriteFile(
            handle,
            command.as_ptr(),
            command.len() as u32,
            &mut written,
            std::ptr::null(),
        )
    } != 0
        && written as usize == command.len();
    unsafe { CloseHandle(handle) };
    delivered
}

/// A second launch asks the running instance to show its main window and
/// exits, instead of failing on the database lock. Returns true when the
/// handoff was delivered.
pub fn activate_running_instance(path: &Path) -> bool {
    #[cfg(windows)]
    {
        write_handoff(path, b"show")
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// Open the handoff pipe, ask the server for its PID, write a command, and
/// return that PID. Polling the PID (rather than reopening the pipe) avoids
/// racing the server's single pipe instance while it handles the message.
#[cfg(windows)]
fn write_handoff_and_pid(path: &Path, command: &[u8]) -> Option<u32> {
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const INVALID_HANDLE_VALUE: isize = -1;
    unsafe extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const core::ffi::c_void,
            disposition: u32,
            flags: u32,
            template: *const core::ffi::c_void,
        ) -> isize;
        fn GetNamedPipeServerProcessId(handle: isize, process_id: *mut u32) -> i32;
        fn WriteFile(
            handle: isize,
            buffer: *const u8,
            count: u32,
            written: *mut u32,
            overlapped: *const core::ffi::c_void,
        ) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    let name = handoff_pipe_name(path)
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut pid = 0u32;
    let has_pid = unsafe { GetNamedPipeServerProcessId(handle, &mut pid) } != 0 && pid != 0;
    let mut written = 0u32;
    let delivered = unsafe {
        WriteFile(
            handle,
            command.as_ptr(),
            command.len() as u32,
            &mut written,
            std::ptr::null(),
        )
    } != 0
        && written as usize == command.len();
    unsafe { CloseHandle(handle) };
    if delivered && has_pid {
        Some(pid)
    } else {
        None
    }
}

#[cfg(windows)]
fn process_exited(handle: isize) -> bool {
    const WAIT_OBJECT_0: u32 = 0;
    unsafe extern "system" {
        fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
    }
    unsafe { WaitForSingleObject(handle, 0) == WAIT_OBJECT_0 }
}

/// Ask a legacy build (one that only understands `show`) to save its state and
/// exit, so a newer release can take over the database instead of being
/// dismissed itself. `WM_CLOSE` triggers `system_close` -> `schedule_save(true)`;
/// after the flush window the process is terminated if it is still alive.
#[cfg(windows)]
fn retire_legacy_instance(pid: u32) {
    const WM_CLOSE: u32 = 0x0010;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_TERMINATE: u32 = 0x0001;
    unsafe extern "system" {
        fn EnumWindows(
            callback: unsafe extern "system" fn(isize, isize) -> i32,
            lparam: isize,
        ) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn TerminateProcess(handle: isize, code: u32) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    unsafe extern "system" fn close_window_for_pid(hwnd: isize, lparam: isize) -> i32 {
        unsafe {
            let target = *(lparam as *const u32);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == target && IsWindowVisible(hwnd) != 0 {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        1
    }
    unsafe {
        EnumWindows(close_window_for_pid, &pid as *const u32 as isize);
    }
    // Let the old instance flush its WAL and drop the tray/hotkey handles.
    let handle = unsafe { OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle != 0 {
        for _ in 0..20 {
            if process_exited(handle) {
                unsafe { CloseHandle(handle) };
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        unsafe { CloseHandle(handle) };
    }
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if handle != 0 {
        unsafe {
            TerminateProcess(handle, 0);
            CloseHandle(handle);
        }
    }
}

/// Read the other instance's image path from its PID and check whether its
/// workshop folder carries a higher version than this build. A launch of an
/// older release must never terminate a newer one that is already running.
#[cfg(windows)]
fn other_build_is_newer(pid: u32) -> bool {
    use std::os::windows::ffi::OsStringExt;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn QueryFullProcessImageNameW(
            handle: isize,
            flags: u32,
            buffer: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle == 0 {
        return false;
    }
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) } != 0;
    unsafe { CloseHandle(handle) };
    if !ok {
        return false;
    }
    let path = std::ffi::OsString::from_wide(&buffer[..size as usize])
        .to_string_lossy()
        .into_owned();
    let Some((_, tail)) = path.rsplit_once("quire-gpui-") else {
        return false;
    };
    let candidate: String = tail
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    version_tuple(&candidate).is_some_and(|other| {
        version_tuple(env!("CARGO_PKG_VERSION")).is_some_and(|mine| other > mine)
    })
}

/// A newer launch asks the running instance to save and quit so this build can
/// take over the database. The command starts with `show` so an older build
/// that does not understand `replace:` still merely shows its window instead of
/// ignoring the message. Builds with the version protocol quit gracefully via
/// `cx.quit()`; legacy builds are asked to save via `WM_CLOSE` and then retired
/// so the new version always wins. Returns true only once the old process is
/// gone and the database is free.
pub fn replace_running_instance(path: &Path, version: &str) -> bool {
    #[cfg(windows)]
    {
        const SYNCHRONIZE: u32 = 0x0010_0000;
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        unsafe extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
            fn CloseHandle(handle: isize) -> i32;
        }
        let command = format!("show replace:{version}");
        let Some(pid) = write_handoff_and_pid(path, command.as_bytes()) else {
            return false;
        };
        let handle =
            unsafe { OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle == 0 {
            return true;
        }
        // Give a version-aware instance time to finish its own graceful
        // shutdown (force_flush + drop tray/hotkey handles).
        for _ in 0..15 {
            if process_exited(handle) {
                unsafe { CloseHandle(handle) };
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        // Still alive: a legacy build that ignored `replace:`. Never retire a
        // newer workshop build — let it keep its instance instead.
        if !other_build_is_newer(pid) {
            retire_legacy_instance(pid);
            for _ in 0..50 {
                if process_exited(handle) {
                    unsafe { CloseHandle(handle) };
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        }
        unsafe { CloseHandle(handle) };
        false
    }
    #[cfg(not(windows))]
    {
        let _ = (path, version);
        false
    }
}

/// The first launch listens for later ones on the same database and shows the
/// main window when a handoff arrives. A `show replace:<version>` command from
/// a newer build calls `quit` instead, so the new build can start cleanly
/// after the old one has saved and exited. A listener that cannot start is not
/// fatal: a later launch then falls back to the database lock error.
pub fn listen_for_secondary_launches(
    path: &Path,
    show: impl Fn() + Send + 'static,
    quit: impl Fn() + Send + 'static,
) {
    #[cfg(windows)]
    {
        const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
        const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
        const PIPE_WAIT: u32 = 0x0000_0000;
        const PIPE_UNLIMITED_INSTANCES: u32 = 255;
        const INVALID_HANDLE_VALUE: isize = -1;
        const ERROR_PIPE_CONNECTED: i32 = 535;
        unsafe extern "system" {
            fn CreateNamedPipeW(
                name: *const u16,
                open_mode: u32,
                pipe_mode: u32,
                instances: u32,
                out_buffer: u32,
                in_buffer: u32,
                default_timeout: u32,
                security: *const core::ffi::c_void,
            ) -> isize;
            fn ConnectNamedPipe(handle: isize, overlapped: *const core::ffi::c_void) -> i32;
            fn ReadFile(
                handle: isize,
                buffer: *mut u8,
                count: u32,
                read: *mut u32,
                overlapped: *const core::ffi::c_void,
            ) -> i32;
            fn DisconnectNamedPipe(handle: isize) -> i32;
            fn CloseHandle(handle: isize) -> i32;
            fn GetLastError() -> i32;
        }
        let name = handoff_pipe_name(path)
            .encode_utf16()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let listener = std::thread::Builder::new()
            .name("quire-single-instance".into())
            .spawn(move || {
                loop {
                    let handle = unsafe {
                        CreateNamedPipeW(
                            name.as_ptr(),
                            PIPE_ACCESS_INBOUND,
                            PIPE_TYPE_BYTE | PIPE_WAIT,
                            PIPE_UNLIMITED_INSTANCES,
                            32,
                            128,
                            0,
                            std::ptr::null(),
                        )
                    };
                    if handle == INVALID_HANDLE_VALUE {
                        return;
                    }
                    let connected = unsafe {
                        ConnectNamedPipe(handle, std::ptr::null()) != 0
                            || GetLastError() == ERROR_PIPE_CONNECTED
                    };
                    if connected {
                        let mut buffer = [0u8; 128];
                        let mut read = 0u32;
                        let received = unsafe {
                            ReadFile(
                                handle,
                                buffer.as_mut_ptr(),
                                buffer.len() as u32,
                                &mut read,
                                std::ptr::null(),
                            )
                        } != 0;
                        let message = &buffer[..read as usize];
                        if received && message.starts_with(b"show") {
                            let newer = message
                                .strip_prefix(b"show replace:")
                                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                                .and_then(version_tuple)
                                .is_some_and(|incoming| {
                                    version_tuple(env!("CARGO_PKG_VERSION"))
                                        .is_some_and(|running| incoming > running)
                                });
                            if newer {
                                quit();
                            } else {
                                show();
                            }
                        }
                    }
                    unsafe {
                        DisconnectNamedPipe(handle);
                        CloseHandle(handle);
                    }
                }
            });
        if let Err(error) = listener {
            eprintln!("Quire GPUI single-instance listener failed: {error}");
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (path, show, quit);
    }
}

#[cfg(test)]
mod tests {
    use super::version_tuple;

    #[test]
    fn version_tuples_order_patch_releases() {
        assert_eq!(version_tuple("0.1.75"), Some((0, 1, 75)));
        assert!(version_tuple("0.1.75") > version_tuple("0.1.74"));
        assert!(version_tuple("0.2.0") > version_tuple("0.1.99"));
        assert_eq!(version_tuple("0.1.75-beta"), None);
        assert_eq!(version_tuple("nope"), None);
    }
}
