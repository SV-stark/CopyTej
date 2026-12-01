#![cfg(windows)]

use crate::engine::queue::QueueManager;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_CONTROL, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP, IShellWindows, ShellWindows};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetClassNameW, GetForegroundWindow, GetMessageW, MSG, PostThreadMessageW,
    WM_HOTKEY, WM_QUIT,
};
use windows::core::{Interface, PCWSTR};

static INTERCEPTOR_RUNNING: AtomicBool = AtomicBool::new(false);
static INTERCEPTOR_THREAD_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

const HOTKEY_ID: i32 = 0x5445; // 'TE'

pub fn is_interceptor_running() -> bool {
    INTERCEPTOR_RUNNING.load(Ordering::SeqCst)
}

pub fn start_interceptor(queue_manager: Arc<QueueManager>, rt_handle: tokio::runtime::Handle) {
    if INTERCEPTOR_RUNNING.swap(true, Ordering::SeqCst) {
        return; // Already running
    }

    std::thread::Builder::new()
        .name("copytej-explorer-interceptor".to_string())
        .spawn(move || {
            let thread_id = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
            INTERCEPTOR_THREAD_ID.store(thread_id, Ordering::SeqCst);

            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

                // Register Ctrl + Shift + V global hotkey (0x56 = VK_V)
                let reg_res = RegisterHotKey(
                    None,
                    HOTKEY_ID,
                    HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0),
                    0x56,
                );

                if let Err(e) = reg_res {
                    tracing::warn!("Failed to register Ctrl+Shift+V hotkey interceptor: {e}");
                } else {
                    tracing::info!("CopyTej Windows Explorer Interceptor active (Ctrl+Shift+V)");
                }

                let mut msg = MSG::default();
                while INTERCEPTOR_RUNNING.load(Ordering::SeqCst) {
                    // Pump Win32 messages
                    let res = GetMessageW(&mut msg, None, 0, 0);
                    if res.0 <= 0 || msg.message == WM_QUIT {
                        break;
                    }

                    if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == HOTKEY_ID {
                        tracing::info!("Interceptor triggered via hotkey Ctrl+Shift+V");
                        handle_intercept(&queue_manager, &rt_handle);
                    }

                    DispatchMessageW(&msg);
                }

                let _ = UnregisterHotKey(None, HOTKEY_ID);
                CoUninitialize();
            }

            INTERCEPTOR_RUNNING.store(false, Ordering::SeqCst);
            tracing::info!("CopyTej Windows Explorer Interceptor stopped");
        })
        .expect("failed to spawn interceptor thread");
}

pub fn stop_interceptor() {
    INTERCEPTOR_RUNNING.store(false, Ordering::SeqCst);
    let tid = INTERCEPTOR_THREAD_ID.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn trigger_manual_intercept(
    queue_manager: &Arc<QueueManager>,
    rt_handle: &tokio::runtime::Handle,
) -> bool {
    handle_intercept(queue_manager, rt_handle)
}

fn handle_intercept(queue_manager: &Arc<QueueManager>, rt_handle: &tokio::runtime::Handle) -> bool {
    let target_dir = match get_active_explorer_target_dir() {
        Some(dir) => dir,
        None => {
            tracing::info!("Interceptor: Focused window is not Windows Explorer or Desktop");
            return false;
        }
    };

    let (src_files, is_move) = match get_clipboard_files_and_op() {
        Some(res) if !res.0.is_empty() => res,
        _ => {
            tracing::info!("Interceptor: No files found in Windows clipboard (CF_HDROP)");
            return false;
        }
    };

    let dest_str = target_dir.to_string_lossy().to_string();
    tracing::info!(
        "Interceptor captured {} file(s) for {} to: {}",
        src_files.len(),
        if is_move { "MOVE" } else { "COPY" },
        dest_str
    );

    let qm = Arc::clone(queue_manager);
    rt_handle.spawn(async move {
        let _ = qm.add_job(src_files, dest_str, is_move).await;
    });

    true
}

pub fn get_active_explorer_target_dir() -> Option<PathBuf> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }

        let mut class_name = [0u16; 256];
        let len = GetClassNameW(hwnd, &mut class_name);
        if len == 0 {
            return None;
        }
        let class_str = String::from_utf16_lossy(&class_name[..len as usize]);

        // Desktop window detection (Progman / WorkerW)
        if class_str == "Progman" || class_str == "WorkerW" {
            return dirs::desktop_dir();
        }

        // Only handle Windows Explorer windows
        if class_str != "CabinetWClass" && class_str != "ExploreWClass" {
            return None;
        }

        // Query open Explorer windows collection via COM
        let shell_windows: Result<IShellWindows, _> =
            CoCreateInstance(&ShellWindows, None, CLSCTX_ALL);
        if let Ok(windows) = shell_windows {
            let count = windows.Count().unwrap_or(0);
            for i in 0..count {
                let vt_index = VARIANT::from(i);
                if let Ok(dispatch) = windows.Item(&vt_index) {
                    // Query for IWebBrowserApp / IWebBrowser2 to get HWND & LocationURL
                    if let Ok(browser) = dispatch.cast::<windows::Win32::UI::Shell::IWebBrowser2>()
                        && let Ok(win_hwnd) = browser.HWND()
                        && win_hwnd.0 == hwnd.0 as isize
                        && let Ok(url_bstr) = browser.LocationURL()
                    {
                        let url_str = url_bstr.to_string();
                        if let Some(path) = parse_file_url(&url_str) {
                            return Some(path);
                        }
                    }
                }
            }
        }

        // Fallback: Check user's Downloads or Documents if active Explorer path couldn't be parsed
        None
    }
}

fn parse_file_url(url: &str) -> Option<PathBuf> {
    let prefix = "file:///";
    if !url.starts_with(prefix) {
        return None;
    }
    let encoded = &url[prefix.len()..];
    let decoded = urlencoding_decode(encoded);
    let normalized = decoded.replace('/', "\\");
    let path = PathBuf::from(normalized);
    if path.exists() { Some(path) } else { None }
}

fn urlencoding_decode(s: &str) -> String {
    let mut bytes = Vec::new();
    let mut chars = s.bytes();
    while let Some(b) = chars.next() {
        if b == b'%' {
            let h1 = chars.next();
            let h2 = chars.next();
            if let (Some(h1), Some(h2)) = (h1, h2) {
                let hex_str = [h1, h2];
                if let Ok(hex_val) =
                    u8::from_str_radix(std::str::from_utf8(&hex_str).unwrap_or(""), 16)
                {
                    bytes.push(hex_val);
                    continue;
                }
            }
        }
        bytes.push(b);
    }
    String::from_utf8_lossy(&bytes).to_string()
}

pub fn get_clipboard_files_and_op() -> Option<(Vec<String>, bool)> {
    unsafe {
        // CF_HDROP = 15
        const CF_HDROP: u32 = 15;
        if IsClipboardFormatAvailable(CF_HDROP).is_err() {
            return None;
        }

        if OpenClipboard(None).is_err() {
            return None;
        }

        let mut files = Vec::new();
        let mut is_move = false;

        // Check Preferred DropEffect format (1 = Copy, 2 = Move/Cut)
        let drop_effect_format: Vec<u16> = "Preferred DropEffect"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let format_id = RegisterClipboardFormatW(PCWSTR(drop_effect_format.as_ptr()));
        if format_id != 0
            && let Ok(h_effect) = GetClipboardData(format_id)
            && !h_effect.0.is_null()
        {
            let ptr = GlobalLock(windows::Win32::Foundation::HGLOBAL(h_effect.0));
            if !ptr.is_null() {
                let effect = *(ptr as *const u32);
                // DROPEFFECT_MOVE = 2
                if effect == 2 {
                    is_move = true;
                }
                let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(h_effect.0));
            }
        }

        if let Ok(hdata) = GetClipboardData(CF_HDROP)
            && !hdata.0.is_null()
        {
            let hdrop = HDROP(hdata.0 as _);
            let count = DragQueryFileW(hdrop, 0xFFFFFFFF, None);
            for i in 0..count {
                let mut path_buf = [0u16; 1024];
                let len = DragQueryFileW(hdrop, i, Some(&mut path_buf));
                if len > 0 {
                    let path_str = String::from_utf16_lossy(&path_buf[..len as usize]);
                    files.push(path_str);
                }
            }
        }

        let _ = CloseClipboard();

        if files.is_empty() {
            None
        } else {
            Some((files, is_move))
        }
    }
}
