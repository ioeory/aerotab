//! Tauri 2 desktop shell.
//!
//! This binary embeds the same JSON-RPC [`Dispatcher`] used by the stdio
//! host (`aerotab`), and exposes it to the webview through a single
//! `invoke('rpc', { frame })` command. That keeps every call site, stdio
//! tests, bench harness, and the live UI, going through the same code path.

// Release Windows: GUI subsystem only (no extra console window with stderr logs).
#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use std::{
    io::SeekFrom,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use tauri::Emitter;

static FILE_DIALOG_GUARD: Mutex<()> = Mutex::new(());

fn lock_file_dialog() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    FILE_DIALOG_GUARD
        .lock()
        .map_err(|_| "file dialog is busy".to_string())
}

#[cfg(any(target_os = "windows", all(unix, not(target_os = "macos"))))]
use aerotab_core::commands::set_parent_hwnd;
use aerotab_core::commands::{register_all, set_app_handle, AppState};
use aerotab_core::desktop_session::{self, DesktopSessionInfo};
use aerotab_core::ipc::{Dispatcher, ErrorCode, Request, Response, RpcError};
use aerotab_core::settings::SettingsStore;
use aerotab_core::CORE_VERSION;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::Serialize;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_updater::UpdaterExt;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tracing_subscriber::EnvFilter;

const MAIN_WINDOW_LABEL: &str = "main";
const TRAY_ID: &str = "main";
const TRAY_SHOW_ID: &str = "tray-show";
const TRAY_HIDE_ID: &str = "tray-hide";
const TRAY_QUIT_ID: &str = "tray-quit";

struct AppRpc {
    dispatcher: Arc<Dispatcher>,
    state: Arc<AppState>,
    // Retain the lifecycle owner for the lifetime of the desktop application.
    _mcp: Arc<aerotab_core::mcp::McpRuntime>,
}

struct DesktopWindowState {
    settings: Option<SettingsStore>,
    tray_available: bool,
    close_authorized: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Clone, Copy, Default)]
struct WindowBehaviorSettings {
    tray_enabled: bool,
    tray_minimize_to_tray: bool,
    needs_transparency: bool,
}

impl DesktopWindowState {
    fn window_behavior(&self) -> WindowBehaviorSettings {
        self.settings
            .as_ref()
            .and_then(|settings| settings.get("window").ok().flatten())
            .map(parse_window_behavior)
            .unwrap_or_default()
    }
}

/// Disable WebView2's built-in context menu (Back / Refresh / Print, etc.).
#[cfg(target_os = "windows")]
fn disable_native_webview_context_menus(window: &tauri::WebviewWindow) {
    let _ = window.with_webview(|platform| {
        let controller = platform.controller();
        if let Ok(core) = unsafe { controller.CoreWebView2() } {
            if let Ok(settings) = unsafe { core.Settings() } {
                let _ = unsafe { settings.SetAreDefaultContextMenusEnabled(false) };
            }
        }
    });
}

#[cfg(not(target_os = "windows"))]
fn disable_native_webview_context_menus(_window: &tauri::WebviewWindow) {}

/// Hint Chromium/WebView2 to trim V8/Blink/Skia caches while minimized or hidden to tray.
#[cfg(target_os = "windows")]
fn set_webview_memory_target_low(window: &tauri::WebviewWindow, low: bool) {
    static WEBVIEW_MEMORY_LOW: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    if WEBVIEW_MEMORY_LOW.swap(low, std::sync::atomic::Ordering::AcqRel) == low {
        return;
    }
    let _ = window.with_webview(move |platform| {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        };
        use windows_core::Interface;
        if let Ok(core) = unsafe { platform.controller().CoreWebView2() } {
            if let Ok(v19) = core.cast::<ICoreWebView2_19>() {
                let level = if low {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                };
                let _ = unsafe { v19.SetMemoryUsageTargetLevel(level) };
            }
        }
    });
    if low {
        unsafe {
            let _ = windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx(
                windows_sys::Win32::System::Threading::GetCurrentProcess(),
                usize::MAX,
                usize::MAX,
                0,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn set_webview_memory_target_low(_window: &tauri::WebviewWindow, _low: bool) {}

/// Windows focus guard.
///
/// Root cause chain (verified live on Win11 with GUI thread probes):
///
/// 1. When AeroTab is re-activated (taskbar / Alt+Tab) Win32 sets keyboard
///    focus on the tao outer frame (`Tauri Window` HWND). wry's parent
///    subclass should forward `WM_SETFOCUS` to WebView2 via
///    `MoveFocus(PROGRAMMATIC)`, but on real app switches this never lands:
///    focus stays on the frame indefinitely (probed 1.5 s after activation).
/// 2. `tauri-runtime-wry` (non-multiwebview mode) drops tao's
///    `WindowEvent::Focused` and synthesizes it from WebView2's
///    `GotFocus`/`LostFocus` COM callbacks instead. Because the WebView2
///    never receives Win32 focus, `GotFocus` never fires, so the frontend
///    `aerotab:window-focus` restore path never runs: no typing, no hotkeys.
///
/// Fix: install a comctl32 subclass (installed last ⇒ called first) on the
/// outer frame. On activation/focus, when the GUI-thread focus is still the
/// outer frame itself, post a private message; handling that message runs
/// *outside* the nested `WM_SETFOCUS` dispatch, where calling
/// `MoveFocus(PROGRAMMATIC)` is safe (the focus-oscillation deadlock from
/// focus8 came from calling it synchronously inside the event handler).
/// Once WebView2 owns focus, its `GotFocus` callback makes tauri emit
/// `WindowEvent::Focused(true)` and the existing frontend restore chain
/// (`aerotab:window-focus` → `focusActivePane`) works unchanged.
#[cfg(target_os = "windows")]
mod focus_guard {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::OnceLock;

    use windows_sys::core::PCWSTR;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, PostMessageW,
        RegisterWindowMessageW, GUITHREADINFO, WM_ACTIVATE, WM_SETFOCUS,
    };

    use tauri::Emitter;

    /// Private registered message (≥ 0xC000): "outer frame holds focus while
    /// the app is foreground — push focus into WebView2". Registered so it can
    /// never clash with tao/wry WM_USER-range messages.
    fn restore_message() -> u32 {
        static MSG: OnceLock<u32> = OnceLock::new();
        *MSG.get_or_init(|| unsafe {
            RegisterWindowMessageW(c"AeroTabRestoreWebviewFocus".as_ptr() as PCWSTR)
        })
    }

    const FOCUS_GUARD_SUBCLASS_ID: usize = 0x5159;

    static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
    static WEBVIEW_CHILD_HWND: OnceLock<isize> = OnceLock::new();
    static APP_HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();

    /// Emit `aerotab:window-focus` from the guard. tauri's own Focused event
    /// only fires from WebView2 controller GotFocus/LostFocus, and Chromium
    /// does not raise LostFocus when Win32 focus leaves its HWND tree
    /// (alt-tab away). The stale focused_webview marker then suppresses the
    /// next GotFocus, so after one round trip Focused stops firing forever.
    /// The guard tracks Win32 activation directly and re-emits the event so
    /// the frontend restore chain always runs. The frontend dedupes by
    /// tracking its own `focused` state.
    ///
    /// Dedup on our side too: repeated WM_ACTIVATE pairs arrive during
    /// WebView2 MoveFocus round trips and native child focus handoffs.
    /// Re-emitting the same value every time re-runs the frontend restore
    /// chain (focusWebviewDesktop IPC → MoveFocus → another WM_ACTIVATE),
    /// a feedback loop that tears down the IME composition window on every
    /// keystroke and kills CJK input.
    pub(crate) fn emit_window_focus(focused: bool) {
        static LAST_EMIT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(-1);
        let prev = LAST_EMIT.swap(focused as isize, Ordering::Relaxed);
        if prev == focused as isize {
            return;
        }
        if let Some(app) = APP_HANDLE.get() {
            let result = app.emit_to(
                tauri::EventTarget::webview_window(super::MAIN_WINDOW_LABEL),
                "aerotab:window-focus",
                focused,
            );
            match result {
                Ok(()) => focus_guard_log(&format!("emit: window-focus={focused}")),
                Err(e) => focus_guard_log(&format!("emit failed: {e}")),
            }
        } else {
            focus_guard_log("emit: no app handle");
        }
    }

    /// Is Win32 keyboard focus anywhere other than the Chromium document
    /// window while the webview exists? Used at activation time: focus on
    /// the frame itself *or* parked on the Chrome_WidgetWin_0 wrapper both
    /// leave the app keyboard-dead, so both need the repair.
    fn focus_not_on_document() -> bool {
        let Some(container) = webview_child_hwnd() else {
            return false;
        };
        let Some(doc) = chrome_document_window(container) else {
            // Document window not created yet: nothing to compare against.
            return false;
        };
        let focus = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() };
        focus != doc
    }

    /// Is our main window currently the foreground window?
    /// Used to distinguish a real window deactivation (another app came to
    /// the foreground) from Chromium-internal LostFocus events (IME
    /// composition windows, canvas/textarea handoffs), which must not be
    /// forwarded as window blur or they re-arm the frontend restore chain
    /// mid-typing and tear down the IME composition.
    pub(crate) fn foreground_is_main_window() -> bool {
        let main = MAIN_HWND.load(Ordering::Relaxed);
        main != 0 && unsafe { GetForegroundWindow() } as isize == main
    }

    /// Does the GUI thread's keyboard focus sit on the outer tao frame
    /// itself? (No foreground check — that is the caller's policy.)
    #[allow(dead_code)] // diagnostic twin of focus_not_on_document; keep for live tracing
    fn focus_is_on_frame() -> bool {
        let main = MAIN_HWND.load(Ordering::Relaxed);
        if main == 0 {
            return false;
        }
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            flags: 0,
            hwndActive: std::ptr::null_mut(),
            hwndFocus: std::ptr::null_mut(),
            hwndCapture: std::ptr::null_mut(),
            hwndMenuOwner: std::ptr::null_mut(),
            hwndMoveSize: std::ptr::null_mut(),
            hwndCaret: std::ptr::null_mut(),
            rcCaret: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
        };
        // The subclass proc (and posted-message handling) run on the very GUI
        // thread that owns the frame, so query the current thread.
        let focused = unsafe { GetGUIThreadInfo(GetCurrentThreadId(), &mut info) };
        focused != 0 && info.hwndFocus as isize == main
    }

    /// Is Win32 keyboard focus stuck on the outer tao frame while AeroTab is
    /// the foreground app? That is the broken state we repair.
    #[allow(dead_code)] // diagnostic twin of focus_not_on_document; keep for live tracing
    fn focus_stuck_on_frame() -> bool {
        let main = MAIN_HWND.load(Ordering::Relaxed);
        if main == 0 {
            return false;
        }
        // Only act when the app is foreground: never steal focus.
        if unsafe { GetForegroundWindow() } as isize != main {
            return false;
        }
        focus_is_on_frame()
    }

    /// Locate the `WRY_WEBVIEW` container HWND (direct child of the frame).
    /// Cached; WebView2 keeps this child for the lifetime of the window.
    fn webview_child_hwnd() -> Option<HWND> {
        let cached = *WEBVIEW_CHILD_HWND.get_or_init(|| 0);
        if cached != 0 {
            return Some(cached as HWND);
        }
        let main = MAIN_HWND.load(Ordering::Relaxed);
        if main == 0 {
            return None;
        }
        let found = Cell::new(0isize);
        unsafe {
            EnumChildWindows(
                main as HWND,
                Some(found_wry_child),
                &found as *const Cell<isize> as LPARAM,
            );
        }
        let hwnd = found.get();
        if hwnd != 0 {
            let _ = WEBVIEW_CHILD_HWND.set(hwnd);
            return Some(hwnd as HWND);
        }
        None
    }

    unsafe extern "system" fn found_wry_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = lparam as *const Cell<isize>;
        let mut name = [0u16; 32];
        let n = GetClassNameW(hwnd, name.as_mut_ptr(), 32);
        let class = String::from_utf16_lossy(&name[..n.max(0) as usize]);
        if class == "WRY_WEBVIEW" {
            (*out).set(hwnd as isize);
            return 0; // stop enumeration
        }
        1
    }

    /// Push Win32 focus from the outer frame into the WebView2 document window.
    /// Two steps:
    /// 1. `SetFocus(WRY_WEBVIEW)` — wry's container forwards to its first
    ///    child (`Chrome_WidgetWin_0`, a plain wrapper).
    /// 2. `SetFocus(Chrome_WidgetWin_1)` — the Chromium document window that
    ///    actually receives keyboard input. Without step 2 focus can stall on
    ///    the wrapper and typing lands nowhere (verified live on Win11).
    ///
    /// Once the document window owns focus, WebView2 raises `GotFocus` →
    /// tauri `Focused(true)` → the frontend restore chain runs.
    /// Only called from our posted message, i.e. on the GUI thread and
    /// outside any nested focus dispatch.
    fn restore_webview_focus() {
        // The restore message is only posted by ourselves while the window
        // was being activated (WM_SETFOCUS/WM_ACTIVATE on the foreground
        // window), so the foreground check would race the activation
        // transition here — it already gated the scheduling.
        let Some(container) = webview_child_hwnd() else {
            focus_guard_log("restore: WRY_WEBVIEW child not found");
            return;
        };
        let before = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() };
        // Focus must reach the Chromium document window (Chrome_WidgetWin_1).
        // Merely entering the WRY container / its wrapper is not enough:
        // Win32 focus parked on Chrome_WidgetWin_0 never fires WebView2's
        // controller GotFocus, so tauri never emits Focused(true) and the
        // frontend DOM-focus restore chain never runs (typing dead).
        // Only push focus when we are the foreground window; otherwise
        // Chromium may be mid-transition and we would fight the user.
        let doc = chrome_document_window(container);
        let Some(doc_hwnd) = doc else {
            focus_guard_log(&format!(
                "restore: doc window not found under container={container:p}"
            ));
            return;
        };
        let focus = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() };
        if focus == doc_hwnd {
            focus_guard_log("restore: focus already on document window, skip");
            // Focus reached the document window without our help. tauri's
            // Focused(true) may still be missing (stale focused_webview
            // marker), so emit the event ourselves; the frontend dedupes.
            emit_window_focus(true);
            return;
        }
        let foreground = unsafe { GetForegroundWindow() };
        let main = MAIN_HWND.load(Ordering::Relaxed);
        let frame_owned =
            focus.is_null() || focus == main as HWND || is_or_descends(container, focus);
        if foreground as isize != main || !frame_owned {
            focus_guard_log(&format!(
                "restore: skip fg={foreground:p} main={main:x} focus={focus:p} frame_owned={frame_owned}"
            ));
            return;
        }
        let step2 = unsafe { SetFocus(doc_hwnd) };
        let after2 = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() };
        focus_guard_log(&format!(
            "restore: doc={doc_hwnd:p} prev={before:p} focus={focus:p} after={after2:p} step2={step2:p}"
        ));
        // tauri's Focused(true) may still be suppressed by its stale
        // focused_webview marker (Chromium did not raise LostFocus on the
        // previous deactivate). Emit the event ourselves; the frontend
        // dedupes against its own focused state.
        emit_window_focus(true);
    }

    /// Is `hwnd` equal to `root` or a descendant of it?
    fn is_or_descends(root: HWND, hwnd: HWND) -> bool {
        if hwnd.is_null() {
            return false;
        }
        let mut cur = hwnd;
        for _ in 0..16 {
            if cur == root {
                return true;
            }
            // GetAncestor with GA_PARENT
            let parent = unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::GetAncestor(
                    cur,
                    windows_sys::Win32::UI::WindowsAndMessaging::GA_PARENT,
                )
            };
            if parent.is_null() {
                return false;
            }
            cur = parent;
        }
        false
    }

    /// The Chromium document window class as null-terminated UTF-16
    /// ("Chrome_WidgetWin_1\0").
    const CHROME_WIDGETWIN_1: [u16; 19] = [
        67, 104, 114, 111, 109, 101, 95, 87, 105, 100, 103, 101, 116, 87, 105, 110, 95, 49, 0,
    ];

    /// Search for a descendant window with the given class name.
    /// The WebView2 hierarchy is shallow (container → wrapper → document),
    /// so a small iterative search over `FindWindowExW` is sufficient.
    /// `class_utf16` must be a null-terminated UTF-16 string.
    fn find_descendant_by_class(root: HWND, class_utf16: &[u16]) -> Option<HWND> {
        use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW;
        // Strip the terminating NUL for comparisons.
        let needle: &[u16] = match class_utf16.iter().position(|&c| c == 0) {
            Some(pos) => &class_utf16[..pos],
            None => class_utf16,
        };
        let mut name_buf = [0u16; 64];
        let mut queue = vec![root];
        while let Some(hwnd) = queue.pop() {
            let mut child: HWND = std::ptr::null_mut();
            loop {
                child = unsafe { FindWindowExW(hwnd, child, std::ptr::null(), std::ptr::null()) };
                if child.is_null() {
                    break;
                }
                let n = unsafe { GetClassNameW(child, name_buf.as_mut_ptr(), 64) };
                let name = &name_buf[..n.max(0) as usize];
                if name == needle {
                    return Some(child);
                }
                queue.push(child);
            }
        }
        None
    }

    /// The Chromium document window inside the WebView2 hierarchy.
    fn chrome_document_window(container: HWND) -> Option<HWND> {
        find_descendant_by_class(container, &CHROME_WIDGETWIN_1)
    }

    /// Release-build friendly diagnostics: append to a log file next to the
    /// executable when `AEROTAB_FOCUS_GUARD_LOG` is set, else no-op.
    pub(crate) fn focus_guard_log(message: &str) {
        use std::io::Write;
        let Ok(dir) = std::env::var("AEROTAB_FOCUS_GUARD_LOG") else {
            return;
        };
        let mut line = message.to_owned();
        line.push('\n');
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(std::path::Path::new(&dir).join("focus-guard.log"))
            .and_then(|mut f| f.write_all(line.as_bytes()));
    }

    unsafe extern "system" fn focus_guard_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uidsubclass: usize,
        _dwrefdata: usize,
    ) -> LRESULT {
        if msg == WM_SETFOCUS || msg == WM_ACTIVATE {
            // WM_ACTIVATE: LOWORD(wparam) != WA_INACTIVE means activating.
            let activating = msg != WM_ACTIVATE || (wparam & 0xffff) != 0;
            // Schedule the repair whenever activation leaves focus anywhere
            // but the Chromium document window — the frame itself, or the
            // Chrome_WidgetWin_0 wrapper that wry's container forwards to.
            // Focus parked on the wrapper never fires WebView2's controller
            // GotFocus, so tauri never emits Focused(true) (typing dead).
            let needs_repair = activating && focus_not_on_document();
            focus_guard_log(&format!(
                "proc: msg=0x{msg:X} activating={activating} needs_repair={needs_repair}"
            ));
            // WM_ACTIVATE(wa_inactive) is the reliable signal that Win32
            // focus left the window; Chromium does not raise controller
            // LostFocus in that path, so tauri's Focused(false) is missing.
            // Emit it ourselves so the frontend resets its focused state
            // (otherwise the next Focused(true) is deduped away and the
            // restore chain never runs — the typing-dead symptom).
            if msg == WM_ACTIVATE && !activating {
                emit_window_focus(false);
            }
            if needs_repair {
                PostMessageW(hwnd, restore_message(), 0, 0);
            } else if activating {
                // Focus already reached the document window (wry landed or a
                // click landed first). tauri may still miss Focused(true)
                // because its focused_webview marker went stale, so emit it
                // from the activation path as well; the frontend dedupes.
                emit_window_focus(true);
            }
        } else if msg == restore_message() {
            focus_guard_log("proc: restore message received");
            // Runs on the GUI thread, outside the focus dispatch that
            // scheduled it. Re-check: the situation may already be resolved,
            // e.g. wry's own MoveFocus landed or the user moved on.
            restore_webview_focus();
            return 0;
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }

    /// Install the guard on the main window's outer frame. Call once after
    /// the main `WebviewWindow` exists. Idempotent.
    pub fn install(app: &tauri::AppHandle) {
        use tauri::Manager;
        let Some(window) = app.get_webview_window(super::MAIN_WINDOW_LABEL) else {
            return;
        };
        let Ok(hwnd) = window.hwnd() else {
            return;
        };
        MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        let _ = APP_HANDLE.set(app.clone());
        let ok = unsafe {
            SetWindowSubclass(
                hwnd.0 as HWND,
                Some(focus_guard_proc),
                FOCUS_GUARD_SUBCLASS_ID,
                0,
            )
        };
        focus_guard_log(&format!(
            "install: hwnd={:p} SetWindowSubclass={ok}",
            hwnd.0
        ));
        tracing::info!("windows focus guard installed on main window");
    }
}

/// Frontend focus-chain diagnostics: same sink as the Rust focus guard.
/// Bounded: the webview sends short strings, and the command is a no-op
/// unless AEROTAB_FOCUS_GUARD_LOG is set.
#[tauri::command]
fn desktop_focus_trace(window: tauri::WebviewWindow, line: String) {
    if window.label() != MAIN_WINDOW_LABEL {
        return;
    }
    let safe: String = line.chars().take(400).collect();
    #[cfg(target_os = "windows")]
    focus_guard::focus_guard_log(&format!("ui: {safe}"));
    #[cfg(not(target_os = "windows"))]
    let _ = safe;
}

fn parse_window_behavior(value: serde_json::Value) -> WindowBehaviorSettings {
    let mut out = WindowBehaviorSettings::default();
    let Some(obj) = value.as_object() else {
        return out;
    };
    out.tray_enabled = obj
        .get("trayEnabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    out.tray_minimize_to_tray = obj
        .get("trayMinimizeToTray")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let opacity = obj
        .get("opacity")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(100.0);
    let acrylic = obj
        .get("acrylic")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let vibrancy = obj
        .get("vibrancy")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    out.needs_transparency = opacity < 99.5 || acrylic || vibrancy;
    out
}

/// Reveal/focus the main window (also called from the frontend after first paint).
#[tauri::command]
fn show_main_window(app: tauri::AppHandle) -> Result<(), String> {
    reveal_main_window(&app)
}

/// Force WebView2 COM focus when Win32 focus sits outside the document window.
/// DOM `input.focus()` alone looks focused while keystrokes stay on the child.
///
/// Important: `WebviewWindow::set_focus` only focuses the outer tao window.
/// Keystrokes for the page require `Webview::set_focus` → wry `MoveFocus`.
/// `SetFocus(outer HWND)` is actively wrong: it leaves focus on the frame and
/// was the same path that fed WM_SYSKEY* into tao during the freeze.
#[tauri::command]
fn desktop_focus_webview(window: tauri::WebviewWindow) -> Result<(), String> {
    // Do not reactivate the outer frame here: a delayed pane request must not
    // bring the application back after the user switches to another app.
    #[cfg(target_os = "windows")]
    {
        let hwnd = window.hwnd().map_err(|e| e.to_string())?;
        if !std::ptr::eq(
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0,
            hwnd.0,
        ) {
            return Ok(());
        }
    }
    // MoveFocus(PROGRAMMATIC) into the WebView2 document so `<input>` receives keys.
    window
        .as_ref()
        .set_focus()
        .map_err(|e| format!("webview MoveFocus failed: {e}"))?;
    Ok(())
}

/// Convert a DOM rect (CSS pixels) to physical screen coordinates for native
/// terminal embedding. The frontend sends `{ x, y, width, height,
/// devicePixelRatio }` from `getBoundingClientRect()`, and we return the
/// adjusted screen position accounting for the window's own top-left and DPI.
#[tauri::command]
fn get_window_screen_rect(
    app: tauri::AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    device_pixel_ratio: f64,
) -> Result<serde_json::Value, String> {
    let window = app
        .get_webview_window(MAIN_WINDOW_LABEL)
        .ok_or_else(|| "main window not found".to_string())?;
    let outer = window.outer_position().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().unwrap_or(device_pixel_ratio);

    Ok(serde_json::json!({
        "x": outer.x as f64 + x * scale,
        "y": outer.y as f64 + y * scale,
        "width": width * scale,
        "height": height * scale,
        "scale": scale,
    }))
}

/// Returns the raw native window handle of the main Tauri window, cast to
/// `usize`. On Windows this is the `HWND` (isize → usize), on X11 the
/// `x11_window::Window` ID, and 0 on Wayland/macOS.
#[tauri::command]
fn get_main_window_hwnd(app: tauri::AppHandle) -> Result<usize, String> {
    #[cfg(windows)]
    {
        let window = app
            .get_webview_window(MAIN_WINDOW_LABEL)
            .ok_or_else(|| "main window not found".to_string())?;
        let hwnd = window.hwnd().map_err(|e| e.to_string())?;
        Ok(hwnd.0 as usize)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // On X11, return the X11 window ID if available
        let window = app
            .get_webview_window(MAIN_WINDOW_LABEL)
            .ok_or_else(|| "main window not found".to_string())?;
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(wh) = window.window_handle() {
            if let RawWindowHandle::Xlib(handle) = wh.as_raw() {
                return Ok(handle.window as usize);
            }
        }
        Ok(0)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        Ok(0)
    }
}

fn reveal_main_window(app: &tauri::AppHandle) -> Result<(), String> {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return Ok(());
    };
    set_webview_memory_target_low(&window, false);
    if !window.is_visible().unwrap_or(true) {
        window.show().map_err(|e| e.to_string())?;
    }
    let _ = window.set_focus();
    Ok(())
}

fn query_safe(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        .collect()
}

fn is_allowed_app_navigation(url: &tauri::Url) -> bool {
    if url.as_str() == "about:blank" || url.scheme() == "tauri" {
        return true;
    }
    if matches!(url.scheme(), "http" | "https") && url.host_str() == Some("tauri.localhost") {
        return true;
    }
    if cfg!(debug_assertions)
        && url.scheme() == "http"
        && matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
        && url.port() == Some(5173)
    {
        return true;
    }
    false
}

fn open_external_if_safe(url: &tauri::Url) {
    if matches!(url.scheme(), "http" | "https" | "mailto") {
        if let Err(err) = aerotab_core::local_fs_ops::open_external_url_in_browser(url.as_str()) {
            tracing::warn!(error = %err, "failed to open external URL in browser");
        }
    }
}

fn handle_webview_navigation(url: &tauri::Url) -> bool {
    if is_allowed_app_navigation(url) {
        return true;
    }
    open_external_if_safe(url);
    false
}

#[tauri::command]
fn open_external_url(window: tauri::WebviewWindow, url: String) -> Result<(), String> {
    let _ = window.label();
    aerotab_core::local_fs_ops::open_external_url_in_browser(&url)
}

#[tauri::command]
fn open_file_transfer_window(
    app: tauri::AppHandle,
    profile_id: Option<String>,
) -> Result<(), String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let label = format!("file-transfer-{stamp}");
    let mut path = "index.html?view=file-transfer".to_string();
    if let Some(profile_id) = profile_id.as_deref() {
        let safe = query_safe(profile_id);
        if !safe.is_empty() {
            path.push_str("&profileId=");
            path.push_str(&safe);
        }
    }
    let window = WebviewWindowBuilder::new(&app, label, WebviewUrl::App(path.into()))
        .title("AeroTab File Transfer")
        .inner_size(1280.0, 820.0)
        .min_inner_size(900.0, 560.0)
        .resizable(true)
        .disable_drag_drop_handler()
        .on_navigation(handle_webview_navigation)
        .on_new_window(|url, _| {
            open_external_if_safe(&url);
            tauri::webview::NewWindowResponse::Deny
        })
        .build()
        .map_err(|e| e.to_string())?;
    disable_native_webview_context_menus(&window);
    let _ = window.set_focus();
    Ok(())
}

#[tauri::command]
fn authorize_main_window_close(window: tauri::WebviewWindow) -> Result<(), String> {
    window
        .state::<DesktopWindowState>()
        .close_authorized
        .store(true, std::sync::atomic::Ordering::Release);
    window.close().map_err(|e| e.to_string())
}

#[tauri::command]
fn close_current_window(window: tauri::WebviewWindow) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_window_theme(window: tauri::WebviewWindow, mode: String) -> Result<(), String> {
    let theme = match mode.as_str() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    window.set_theme(theme).map_err(|e| e.to_string())
}

fn require_main_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != MAIN_WINDOW_LABEL {
        return Err("command requires main window".to_string());
    }
    Ok(())
}

#[tauri::command]
async fn rpc(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppRpc>,
    frame: serde_json::Value,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let req: Request = match serde_json::from_value(frame) {
        Ok(r) => r,
        Err(e) => {
            let resp = Response {
                jsonrpc: "2.0".into(),
                id: None,
                result: None,
                error: Some(RpcError::new(ErrorCode::ParseError, e.to_string())),
            };
            return serde_json::to_value(resp).map_err(|e| e.to_string());
        }
    };
    let resp = state.dispatcher.dispatch(req).await;
    serde_json::to_value(resp).map_err(|e| e.to_string())
}

/// Connect a native terminal engine (created via RPC `terminal.attach`) to a
/// Tauri channel. Every encoded frame is pushed as raw bytes (`ArrayBuffer`
/// on the JS side). Passing a new channel replaces the previous sink.
#[tauri::command]
async fn terminal_frames(
    state: tauri::State<'_, AppRpc>,
    session_id: String,
    on_frame: tauri::ipc::Channel<tauri::ipc::InvokeResponseBody>,
) -> Result<(), String> {
    let id = uuid::Uuid::parse_str(&session_id).map_err(|e| e.to_string())?;
    let engine = state
        .state
        .terminal_engines
        .get(id)
        .ok_or_else(|| format!("no terminal engine for {id}"))?;
    engine.set_sink(Some(Arc::new(move |bytes: Vec<u8>| {
        let _ = on_frame.send(tauri::ipc::InvokeResponseBody::Raw(bytes));
    })));
    Ok(())
}

/// Probe the configured updater endpoint and return a structured status the
/// frontend can render in the Settings panel.
#[tauri::command]
async fn check_update(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    match updater.check().await {
        Ok(Some(update)) => Ok(serde_json::json!({
            "available": true,
            "version": update.version,
            "current": update.current_version,
            "notes": update.body,
            "date": update.date.map(|d| d.to_string()),
        })),
        Ok(None) => Ok(serde_json::json!({
            "available": false,
        })),
        Err(e) => Err(e.to_string()),
    }
}

/// Download and install the latest update returned by `check_update`. The
/// updater plugin handles signature verification using the pubkey configured
/// in tauri.conf.json before applying the bundle.
#[tauri::command]
async fn install_update(app: tauri::AppHandle) -> Result<(), String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    let update = updater
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no update available".to_string())?;
    let mut downloaded: u64 = 0;
    update
        .download_and_install(
            |chunk, total| {
                downloaded += chunk as u64;
                tracing::info!(downloaded, total = ?total, "updater progress");
            },
            || tracing::info!("updater download finished"),
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn safe_relative_path(base_dir: &str, relative: &[String]) -> Result<PathBuf, String> {
    if base_dir.trim().is_empty() {
        return Err("base directory is empty".into());
    }
    let mut out = PathBuf::from(base_dir);
    for segment in relative {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains('/')
            || segment.contains('\\')
            || Path::new(segment).is_absolute()
        {
            return Err(format!("unsafe relative path segment: {segment}"));
        }
        out.push(segment);
    }
    Ok(out)
}

async fn write_chunk_to_path(
    path: impl AsRef<Path>,
    offset: u64,
    data: &str,
    create: bool,
) -> Result<(), String> {
    let path = path.as_ref();
    let bytes = BASE64
        .decode(data.as_bytes())
        .map_err(|e| format!("bad base64: {e}"))?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true);
    if create {
        options.truncate(true);
    }
    let mut file = options.open(path).await.map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(offset))
        .await
        .map_err(|e| e.to_string())?;
    file.write_all(&bytes).await.map_err(|e| e.to_string())?;
    file.flush().await.map_err(|e| e.to_string())?;
    Ok(())
}

fn safe_drop_filename(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("drop");
    let sanitized: String = base
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        .collect();
    if sanitized.is_empty() {
        "drop".to_string()
    } else {
        sanitized
    }
}

/// Stage a drag-dropped file (macOS WKWebView has no `File.path`) for trzsz upload.
#[tauri::command]
async fn local_stage_drop_file(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    name: String,
    data: String,
) -> Result<String, String> {
    require_main_window(&window)?;
    let safe_name = safe_drop_filename(&name);
    let temp_root = app
        .path()
        .cache_dir()
        .map_err(|e| e.to_string())?
        .join("drop-staging");
    tokio::fs::create_dir_all(&temp_root)
        .await
        .map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = temp_root.join(format!("{stamp}-{safe_name}"));
    write_chunk_to_path(&path, 0, &data, true).await?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
fn pick_save_file(default_name: Option<String>) -> Result<Option<String>, String> {
    let _guard = lock_file_dialog()?;
    let mut dialog = rfd::FileDialog::new();
    if let Some(name) = default_name.filter(|name| !name.trim().is_empty()) {
        dialog = dialog.set_file_name(name);
    }
    Ok(dialog
        .save_file()
        .map(|path| path.to_string_lossy().into_owned()))
}

#[tauri::command]
fn pick_open_files(directory: Option<bool>) -> Result<Option<Vec<String>>, String> {
    let _guard = lock_file_dialog()?;
    if directory.unwrap_or(false) {
        return Ok(rfd::FileDialog::new()
            .pick_folder()
            .map(|path| vec![path.to_string_lossy().into_owned()]));
    }
    Ok(rfd::FileDialog::new().pick_files().map(|paths| {
        paths
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }))
}

#[tauri::command]
fn pick_open_private_key_file() -> Result<Option<String>, String> {
    let _guard = lock_file_dialog()?;
    Ok(rfd::FileDialog::new()
        .add_filter(
            "SSH private key",
            &["pem", "key", "ppk", "pub", "txt", "asc"],
        )
        .add_filter("All files", &["*"])
        .pick_file()
        .map(|path| path.to_string_lossy().into_owned()))
}

#[tauri::command]
fn pick_directory() -> Result<Option<String>, String> {
    let _guard = lock_file_dialog()?;
    Ok(rfd::FileDialog::new()
        .pick_folder()
        .map(|path| path.to_string_lossy().into_owned()))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalPathInfo {
    kind: &'static str,
    size: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalDirEntry {
    name: String,
    kind: &'static str,
    size: u64,
    mtime: Option<i64>,
}

#[derive(Debug, Serialize)]
struct LocalReadChunk {
    data: String,
}

#[tauri::command]
async fn local_stat(window: tauri::WebviewWindow, path: String) -> Result<LocalPathInfo, String> {
    require_main_window(&window)?;
    let meta = tokio::fs::metadata(path).await.map_err(|e| e.to_string())?;
    let kind = if meta.is_file() {
        "file"
    } else if meta.is_dir() {
        "dir"
    } else {
        "other"
    };
    Ok(LocalPathInfo {
        kind,
        size: meta.len(),
    })
}

#[tauri::command]
async fn local_realpath(window: tauri::WebviewWindow, path: String) -> Result<String, String> {
    require_main_window(&window)?;
    let path = tokio::fs::canonicalize(path)
        .await
        .map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
async fn local_read_dir(window: tauri::WebviewWindow, path: String) -> Result<Vec<String>, String> {
    require_main_window(&window)?;
    let mut entries = tokio::fs::read_dir(path).await.map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    Ok(names)
}

#[tauri::command]
fn local_home_dir(window: tauri::WebviewWindow) -> Result<String, String> {
    require_main_window(&window)?;
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            if !profile.is_empty() {
                return Ok(profile);
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return Ok(home);
            }
        }
    }
    Err("home directory is not available".into())
}

#[tauri::command]
async fn local_list_dir(
    window: tauri::WebviewWindow,
    path: String,
) -> Result<Vec<LocalDirEntry>, String> {
    require_main_window(&window)?;
    if path == "__drives__" {
        return list_windows_drives().await;
    }
    let mut entries = tokio::fs::read_dir(&path)
        .await
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry.metadata().await.map_err(|e| e.to_string())?;
        let kind = if meta.is_file() {
            "file"
        } else if meta.is_dir() {
            "dir"
        } else {
            "other"
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
        out.push(LocalDirEntry {
            name,
            kind,
            size: meta.len(),
            mtime,
        });
    }
    out.sort_by(|a, b| {
        let a_dir = a.kind == "dir";
        let b_dir = b.kind == "dir";
        a_dir
            .cmp(&b_dir)
            .reverse()
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

async fn list_windows_drives() -> Result<Vec<LocalDirEntry>, String> {
    let mut out = Vec::new();
    for letter in b'A'..=b'Z' {
        let drive = format!("{}:\\", letter as char);
        if std::path::Path::new(&drive).exists() {
            out.push(LocalDirEntry {
                name: drive,
                kind: "dir",
                size: 0,
                mtime: None,
            });
        }
    }
    Ok(out)
}

#[tauri::command]
async fn local_read_chunk(
    window: tauri::WebviewWindow,
    path: String,
    offset: u64,
    len: u64,
) -> Result<LocalReadChunk, String> {
    require_main_window(&window)?;
    let len = usize::try_from(len.min(16 * 1024 * 1024)).map_err(|e| e.to_string())?;
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(offset))
        .await
        .map_err(|e| e.to_string())?;
    let mut buf = vec![0_u8; len];
    let n = file.read(&mut buf).await.map_err(|e| e.to_string())?;
    buf.truncate(n);
    Ok(LocalReadChunk {
        data: BASE64.encode(buf),
    })
}

#[tauri::command]
async fn local_mkdir(window: tauri::WebviewWindow, path: String) -> Result<(), String> {
    require_main_window(&window)?;
    tokio::fs::create_dir_all(path)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn local_create_file(window: tauri::WebviewWindow, path: String) -> Result<(), String> {
    require_main_window(&window)?;
    if path.trim().is_empty() || path.contains('\0') {
        return Err("invalid file path".into());
    }
    tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn local_remove(
    window: tauri::WebviewWindow,
    path: String,
    recursive: Option<bool>,
) -> Result<bool, String> {
    require_main_window(&window)?;
    let Ok(meta) = tokio::fs::metadata(&path).await else {
        return Ok(false);
    };
    if meta.is_dir() {
        if recursive.unwrap_or(false) {
            tokio::fs::remove_dir_all(path)
                .await
                .map_err(|e| e.to_string())?;
        } else {
            tokio::fs::remove_dir(path)
                .await
                .map_err(|e| e.to_string())?;
        }
    } else {
        tokio::fs::remove_file(path)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(true)
}

#[tauri::command]
async fn local_rename(
    window: tauri::WebviewWindow,
    from: String,
    to: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    tokio::fs::rename(from, to).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn local_copy_file(
    window: tauri::WebviewWindow,
    from: String,
    to: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    tokio::fs::copy(&from, &to)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn local_mkdir_relative(
    window: tauri::WebviewWindow,
    base_dir: String,
    relative: Vec<String>,
) -> Result<String, String> {
    require_main_window(&window)?;
    let path = safe_relative_path(&base_dir, &relative)?;
    tokio::fs::create_dir_all(&path)
        .await
        .map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
async fn local_write_chunk(
    window: tauri::WebviewWindow,
    path: String,
    offset: u64,
    data: String,
    create: bool,
) -> Result<(), String> {
    require_main_window(&window)?;
    write_chunk_to_path(path, offset, &data, create).await
}

#[tauri::command]
async fn local_write_relative_chunk(
    window: tauri::WebviewWindow,
    base_dir: String,
    relative: Vec<String>,
    offset: u64,
    data: String,
    create: bool,
) -> Result<(), String> {
    require_main_window(&window)?;
    let path = safe_relative_path(&base_dir, &relative)?;
    write_chunk_to_path(path, offset, &data, create).await
}

#[tauri::command]
async fn local_open_path(window: tauri::WebviewWindow, path: String) -> Result<(), String> {
    require_main_window(&window)?;
    aerotab_core::local_fs_ops::open_with_default_app(&path).await
}

#[tauri::command]
async fn local_open_with(window: tauri::WebviewWindow, path: String) -> Result<(), String> {
    require_main_window(&window)?;
    aerotab_core::local_fs_ops::open_with_dialog(&path).await
}

#[tauri::command]
async fn local_reveal_path(window: tauri::WebviewWindow, path: String) -> Result<(), String> {
    require_main_window(&window)?;
    aerotab_core::local_fs_ops::reveal_in_file_manager(&path).await
}

#[tauri::command]
async fn local_detect_editors(
    window: tauri::WebviewWindow,
) -> Result<Vec<aerotab_core::local_fs_ops::DetectedEditor>, String> {
    require_main_window(&window)?;
    Ok(aerotab_core::local_fs_ops::detect_editors())
}

#[tauri::command]
async fn local_launch_editor(
    window: tauri::WebviewWindow,
    command: String,
    path: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    aerotab_core::local_fs_ops::launch_editor(&command, &path).await
}

#[tauri::command]
async fn local_copy_paths(
    window: tauri::WebviewWindow,
    sources: Vec<String>,
    dest_dir: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    aerotab_core::local_fs_ops::copy_local_recursive(&sources, &dest_dir).await
}

#[tauri::command]
async fn local_compress(
    window: tauri::WebviewWindow,
    base_dir: String,
    names: Vec<String>,
    archive_path: String,
    format: aerotab_core::local_fs_ops::ArchiveFormat,
) -> Result<(), String> {
    require_main_window(&window)?;
    aerotab_core::local_fs_ops::compress_local(&base_dir, &names, &archive_path, format).await
}

#[tauri::command]
async fn local_extract(
    window: tauri::WebviewWindow,
    archive_path: String,
    dest_dir: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    aerotab_core::local_fs_ops::extract_local(&archive_path, &dest_dir).await
}

fn restore_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        set_webview_memory_target_low(&window, false);
        if let Err(e) = window.show() {
            tracing::warn!(error = %e, "failed to show main window from tray");
        }
        if let Err(e) = window.unminimize() {
            tracing::warn!(error = %e, "failed to unminimize main window from tray");
        }
        if let Err(e) = window.set_focus() {
            tracing::warn!(error = %e, "failed to focus main window from tray");
        }
    }
}

fn hide_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        if let Err(e) = window.hide() {
            tracing::warn!(error = %e, "failed to hide main window to tray");
        }
        set_webview_memory_target_low(&window, true);
    }
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, TRAY_SHOW_ID, "Show AeroTab", true, None::<&str>)?;
    let hide = MenuItem::with_id(app, TRAY_HIDE_ID, "Hide to Tray", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, TRAY_QUIT_ID, "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &hide, &quit])?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("AeroTab")
        .menu(&menu)
        .show_menu_on_left_click(false);
    if let Some(icon) = app.default_window_icon().cloned() {
        tray = tray.icon(icon);
    }
    tray.build(app)?;
    Ok(())
}

fn spawn_minimize_to_tray_watcher(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(500));
        loop {
            interval.tick().await;
            let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
                break;
            };
            let state = app.state::<DesktopWindowState>();
            let behavior = state.window_behavior();
            if !state.tray_available || !behavior.tray_enabled || !behavior.tray_minimize_to_tray {
                continue;
            }
            if matches!(window.is_minimized(), Ok(true)) {
                if let Err(e) = window.hide() {
                    tracing::warn!(error = %e, "failed to hide minimized window to tray");
                }
                if let Err(e) = window.unminimize() {
                    tracing::warn!(error = %e, "failed to clear minimized state after tray hide");
                }
                set_webview_memory_target_low(&window, true);
            }
        }
    });
}

/// Desktop session introspection (Wayland vs X11, X11 forward availability).
#[tauri::command]
fn session_info(display: Option<String>) -> DesktopSessionInfo {
    desktop_session::desktop_session_info(display.as_deref())
}

fn runtime_diagnostics_enabled() -> bool {
    std::env::var("AEROTAB_RUNTIME_DIAGNOSTICS").as_deref() == Ok("1")
}

/// Explicitly opted-in, main-webview-only, bounded metadata sink. No debug port.
#[tauri::command]
fn runtime_diagnostic_snapshot(
    window: tauri::WebviewWindow,
    snapshot: serde_json::Value,
) -> Result<(), String> {
    if !runtime_diagnostics_enabled() || window.label() != MAIN_WINDOW_LABEL {
        return Err("diagnostics disabled".into());
    }
    let mut safe = serde_json::Map::new();
    for key in [
        "schema", "beats", "maxLagMs", "dialogs", "tabLists", "inert", "blockers",
    ] {
        if let Some(value) = snapshot.get(key).and_then(|v| v.as_u64()) {
            safe.insert(key.into(), value.min(1_000_000_000).into());
        }
    }
    for key in ["hidden", "modalOverlay", "nativeOccluded"] {
        if let Some(value) = snapshot.get(key).and_then(|v| v.as_bool()) {
            safe.insert(key.into(), value.into());
        }
    }
    if let Some(phase @ ("boot" | "mounting" | "mounted" | "mount-failed")) =
        snapshot.get("phase").and_then(|v| v.as_str())
    {
        safe.insert("phase".into(), phase.into());
    }
    let mut counts = serde_json::Map::new();
    for key in ["click", "contextmenu", "keydown"] {
        if let Some(value) = snapshot
            .get("counts")
            .and_then(|v| v.get(key))
            .and_then(|v| v.as_u64())
        {
            counts.insert(key.into(), value.min(1_000_000_000).into());
        }
    }
    safe.insert("counts".into(), counts.into());
    let events: Vec<_> = snapshot.get("events").and_then(|v| v.as_array()).into_iter().flatten().take(64).filter_map(|event| {
        let kind = event.get("kind")?.as_str()?;
        if !["error", "rejection"].contains(&kind) { return None; }
        let code = event.get("code")?.as_str()?;
        if !["effect_update_depth_exceeded", "state_unsafe_mutation", "hydration_mismatch", "initialization", "other"].contains(&code) { return None; }
        Some(serde_json::json!({"kind":kind,"code":code,"line":event.get("line").and_then(|v|v.as_u64()).unwrap_or(0),"column":event.get("column").and_then(|v|v.as_u64()).unwrap_or(0)}))
    }).collect();
    safe.insert("events".into(), events.into());
    let path = window
        .app_handle()
        .path()
        .app_local_data_dir()
        .map_err(|_| "diagnostic path unavailable")?
        .join("runtime-diagnostics.json");
    std::fs::create_dir_all(path.parent().ok_or("diagnostic path unavailable")?)
        .map_err(|_| "diagnostic directory failed")?;
    std::fs::write(
        path,
        serde_json::to_vec(&safe).map_err(|_| "diagnostic serialization failed")?,
    )
    .map_err(|_| "diagnostic write failed".into())
}

// Explicit release-capable smoke path: do not enter the application's startup graph.
fn run_isolated_smoke() {
    let root = std::env::temp_dir().join(format!("aerotab-smoke-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("create isolated smoke directory");
    let page = root.join("smoke.html");
    std::fs::write(&page, format!("<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\"><title>AeroTab {CORE_VERSION} smoke</title></head><body style=\"background:#0b0d12;color:#eee;font:20px sans-serif;padding:40px\"><h1>AeroTab {CORE_VERSION} — SMOKE TEST — ISOLATED</h1><p>Temporary data only. No user configuration, connections, synchronization, MCP, updates or credentials.</p></body></html>"))
        .expect("write isolated smoke page");
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = "com.aerotab.smoke".into();
    context.config_mut().app.windows.clear();
    context.config_mut().app.with_global_tauri = false;
    let title = format!("AeroTab {CORE_VERSION} [SMOKE TEST - ISOLATED]");
    let storage = root.join("webview");
    tauri::Builder::default()
        .setup(move |app| {
            WebviewWindowBuilder::new(
                app,
                "smoke",
                WebviewUrl::External(tauri::Url::from_file_path(&page).expect("smoke file URL")),
            )
            .title(&title)
            .inner_size(900.0, 500.0)
            .data_directory(storage.clone())
            .build()?;
            Ok(())
        })
        .run(context)
        .expect("isolated smoke window");
    // Only remove the fresh directory owned by this invocation, after WebView exits.
    let _ = std::fs::remove_dir_all(root);
}

fn main() {
    if std::env::args_os().skip(1).any(|arg| arg == "--smoke-test") {
        run_isolated_smoke();
        return;
    }
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .compact()
        .init();

    tracing::info!(version = CORE_VERSION, "aerotab-app starting");

    // Bound Tokio worker threads (default spawns 1 per logical core, e.g. 16 on
    // desktop CPUs) to curb idle thread count and per-thread stack/arena memory.
    let worker_threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 4))
        .unwrap_or(4);
    let _tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .max_blocking_threads(16)
        .thread_name("aerotab-worker")
        .enable_all()
        .build()
        .ok()
        .inspect(|rt| {
            tauri::async_runtime::set(rt.handle().clone());
        });

    // WebView2 defaults to white while the page loads. Use the app shell
    // color so Win10 does not flash a bright surface behind `transparent:true`.
    // Translucent window mode still uses CSS on #root; this only affects the
    // WebView2 surface before/outside painted HTML.
    #[cfg(target_os = "windows")]
    {
        // SAFETY: set_var is single-threaded here, before any threads spawn.
        unsafe {
            std::env::set_var("WEBVIEW2_DEFAULT_BACKGROUND_COLOR", "FF0b0d12");
            if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
                std::env::set_var(
                    "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                    "--num-raster-threads=1 --disable-background-networking --disable-gpu-shader-disk-cache --disable-features=msSmartScreenProtection,Translate --js-flags=--max-old-space-size=256",
                );
            }
        }
    }

    let diagnostic_script = if runtime_diagnostics_enabled() {
        format!(
            "window.__AEROTAB_RUNTIME_DIAGNOSTICS__ = true;\n{}",
            include_str!("../../../apps/ui/public/runtime-diagnostics.js")
        )
    } else {
        String::new()
    };
    tauri::Builder::default()
        .plugin(tauri::plugin::Builder::<tauri::Wry, ()>::new("runtime-diagnostics")
            .js_init_script(diagnostic_script)
            .build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("aerotab"));
            let rt = tauri::async_runtime::handle();
            let (dispatcher, core_state, settings_store) = rt.block_on(async {
                aerotab_core::core::init().await?;
                aerotab_core::ipc::init().await?;
                aerotab_core::ssh::init().await?;
                aerotab_core::terminal::init().await?;
                aerotab_core::serial::init().await?;
                aerotab_core::sync::init().await?;
                aerotab_core::plugins::init().await?;
                let d = Dispatcher::new();
                let state = AppState::new();

                std::fs::create_dir_all(&data_dir).ok();
                if std::env::var_os("AEROTAB_NATIVE_HOST_SMOKE").is_none() && !(cfg!(debug_assertions) && (std::env::var_os("AEROTAB_NATIVE_UI_E2E").is_some() || (cfg!(target_os="windows") && std::env::var("AEROTAB_WINDOWS_NATIVE_UI_E2E").as_deref()==Ok("1")))) {
                    aerotab_core::migrate::migrate_app_data_if_needed(&data_dir);
                }
                // Defer opening optional sled DBs (`notes`, `scripts`, `network_resources`)
                // until first access to cut idle Private Commit and background flusher threads.
                *state.data_dir.lock().await = Some(data_dir.clone());
                let profiles_path = data_dir.join("profiles.sled");
                let open_profiles = || aerotab_core::profile::ProfileStore::open(&profiles_path);
                let profile_locked = open_profiles()
                    .or_else(|e| {
                        let msg = e.to_string().to_lowercase();
                        let locked = msg.contains("lock")
                            || msg.contains("busy")
                            || msg.contains("resource")
                            || msg.contains("would block");
                        if locked {
                            tracing::info!("profile store locked; opening read-only for secondary instance");
                            aerotab_core::profile::ProfileStore::open_readonly(&profiles_path)
                        } else {
                            Err(e)
                        }
                    });
                match profile_locked {
                    Ok(s) => *state.profiles.lock().await = Some(s),
                    Err(e) => {
                        tracing::warn!(error = %e, "profile store open failed; trying recovery");
                        let backup = data_dir.join(format!(
                            "profiles.sled.bak-{}",
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .unwrap_or(0)
                        ));
                        if profiles_path.exists() {
                            let _ = std::fs::rename(&profiles_path, &backup);
                        }
                        match open_profiles() {
                            Ok(s) => {
                                tracing::info!(backup = %backup.display(), "profile store recovered");
                                *state.profiles.lock().await = Some(s);
                            }
                            Err(e2) => tracing::warn!(error = %e2, "profile store recovery failed"),
                        }
                    }
                }
                let mut desktop_settings_store = None;
                let settings_open = SettingsStore::open(&data_dir).or_else(|e| {
                    let msg = e.to_string().to_lowercase();
                    if msg.contains("lock") || msg.contains("busy") || msg.contains("resource") {
                        tracing::info!("settings store locked; opening read-only");
                        SettingsStore::open_readonly(&data_dir)
                    } else {
                        Err(e)
                    }
                });
                match settings_open {
                    Ok(s) => {
                        if let Ok(Some(app_cfg)) = s.get("application") {
                            let proxy =
                                aerotab_shared::sync::backends::cloud::parse_app_proxy_from_settings(
                                    &app_cfg,
                                );
                            if aerotab_shared::sync::backends::cloud::validate_app_proxy(&proxy)
                                .is_ok()
                            {
                                aerotab_shared::sync::backends::cloud::set_app_proxy(proxy);
                            }
                        }
                        desktop_settings_store = Some(s.clone());
                        *state.settings.lock().await = Some(s);
                    }
                    Err(e) => tracing::warn!(error = %e, "settings store open failed"),
                }
                match aerotab_core::vault::VaultStore::open(&data_dir) {
                    Ok(s) => *state.vault.lock().await = Some(s),
                    Err(e) => tracing::warn!(error = %e, "vault store open failed"),
                }
                match aerotab_core::ssh::known_hosts::KnownHosts::open(&data_dir) {
                    Ok(s) => *state.known_hosts.lock().await = Some(s),
                    Err(e) => tracing::warn!(error = %e, "known_hosts open failed"),
                }
                let plugins_dir = data_dir.join("plugins");
                match state.wasm_host.load_dir(&plugins_dir).await {
                    Ok(n) => tracing::info!(loaded = n, "wasm plugins"),
                    Err(e) => tracing::warn!(error = %e, "wasm plugin load failed"),
                }

                register_all(&d, state.clone());
                Ok::<(Arc<Dispatcher>, Arc<AppState>, Option<SettingsStore>), anyhow::Error>((
                    Arc::new(d),
                    state,
                    desktop_settings_store,
                ))
            })?;

            let tray_settings = settings_store
                .as_ref()
                .and_then(|settings| settings.get("window").ok().flatten())
                .map(parse_window_behavior)
                .unwrap_or_default();
            let tray_available = if tray_settings.tray_enabled {
                match setup_tray(app) {
                    Ok(()) => true,
                    Err(e) => {
                        tracing::warn!(error = %e, "tray setup failed");
                        false
                    }
                }
            } else {
                false
            };

            let mcp = Arc::new(aerotab_core::mcp::McpRuntime::new());
            aerotab_core::mcp::register_rpc(&dispatcher, core_state.clone(), mcp.clone());
            let saved_mcp = settings_store
                .as_ref()
                .and_then(|store| store.get("mcp").ok().flatten())
                .map(serde_json::from_value::<aerotab_core::mcp::config::McpConfig>)
                .transpose();
            match saved_mcp {
                Ok(Some(config)) => {
                    if let Err(error) = rt.block_on(mcp.configure(
                        config,
                        core_state.clone(),
                        dispatcher.clone(),
                    )) {
                        tracing::warn!(%error, "MCP startup failed; listener remains disabled");
                    }
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, "Invalid saved MCP configuration"),
            }
            app.manage(AppRpc {
                dispatcher,
                state: core_state,
                _mcp: mcp,
            });
            app.manage(DesktopWindowState {
                settings: settings_store,
                tray_available,
                close_authorized: std::sync::atomic::AtomicBool::new(false),
            });
            set_app_handle(app.handle().clone());
            if tray_available {
                spawn_minimize_to_tray_watcher(app.handle().clone());
            }
            if app.get_webview_window(MAIN_WINDOW_LABEL).is_none() {
                if let Some(mut win_cfg) = app.config().app.windows.first().cloned() {
                    // Only allocate a transparent DWM/ANGLE surface when the user actually
                    // opted into translucency (opacity < 100%, acrylic, or vibrancy).
                    win_cfg.transparent = tray_settings.needs_transparency;
                    WebviewWindowBuilder::from_config(app.handle(), &win_cfg)?
                        .on_navigation(handle_webview_navigation)
                        .on_new_window(|url, _| {
                            open_external_if_safe(&url);
                            tauri::webview::NewWindowResponse::Deny
                        })
                        .build()?;
                }
            }
            if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                disable_native_webview_context_menus(&window);
                #[cfg(windows)]
                {
                    if let Ok(hwnd) = window.hwnd() {
                        set_parent_hwnd(hwnd.0 as usize);
                    }
                }
                #[cfg(all(unix, not(target_os = "macos")))]
                {
                    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                    if let Ok(wh) = window.window_handle() {
                        if let RawWindowHandle::Xlib(h) = wh.as_raw() {
                            set_parent_hwnd(h.window as usize);
                        }
                    }
                }
            }
            // Windows focus guard: repairs "activate AeroTab but keyboard focus
            // stays on the tao frame" (see mod focus_guard docs).
            #[cfg(target_os = "windows")]
            focus_guard::install(app.handle());
            // Ensure the shell is visible even if the webview has not called show yet.
            if let Err(e) = reveal_main_window(app.handle()) {
                tracing::warn!(error = %e, "failed to show main window during setup");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != MAIN_WINDOW_LABEL {
                return;
            }
            if let WindowEvent::Focused(focused) = event {
                // NOTE: never call Webview::set_focus (MoveFocus) from here.
                // This handler runs nested inside the Win32 message dispatch
                // (WM_SETFOCUS/WM_NCACTIVATE); a synchronous MoveFocus there
                // re-enters WebView2's focus path and can oscillate between
                // the parent and the WebView child HWND (focus flicker) and
                // deadlock the UI thread when a modal field is being focused.
                // The frontend restore path (aerotab:window-focus) issues the
                // retry over IPC instead, which the message pump marshals.
                // Route through the guard's deduped emitter: tauri Focused
                // and the guard now both fire (Chromium raises GotFocus/
                // LostFocus again since the guard lands focus on the
                // document window), and double events re-run the frontend
                // restore chain on every keystroke, tearing down the IME
                // composition (CJK input breaks).
                //
                // Focused(false) from WebView2 LostFocus also fires during
                // IME composition (the IME window briefly owns Win32 focus)
                // and Chromium internal focus handoffs — not real window
                // deactivation. Only forward a blur when another window is
                // actually foreground; otherwise ignore it.
                #[cfg(windows)]
                {
                    let focused = *focused;
                    if focused
                        || focus_guard::foreground_is_main_window()
                    {
                        focus_guard::emit_window_focus(focused);
                    }
                }
                #[cfg(not(windows))]
                {
                    let _ = window.emit("aerotab:window-focus", *focused);
                }
            }
            if let WindowEvent::Resized(size) = event {
                if let Some(webview) = window.app_handle().get_webview_window(MAIN_WINDOW_LABEL) {
                    set_webview_memory_target_low(&webview, size.width == 0 && size.height == 0);
                }
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<DesktopWindowState>();
                let behavior = state.window_behavior();
                if state.tray_available && behavior.tray_enabled {
                    api.prevent_close();
                    if let Err(e) = window.hide() {
                        tracing::warn!(error = %e, "failed to hide closing window to tray");
                    }
                    if let Some(webview) = window.app_handle().get_webview_window(MAIN_WINDOW_LABEL) {
                        set_webview_memory_target_low(&webview, true);
                    }
                } else if !state.close_authorized.swap(false, std::sync::atomic::Ordering::AcqRel) {
                    api.prevent_close();
                    if let Err(e) = window.emit("aerotab:prepare-close", ()) { tracing::warn!(error = %e, "failed to request safe window close"); }
                }
            }
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            TRAY_SHOW_ID => restore_main_window(app),
            TRAY_HIDE_ID => hide_main_window(app),
            TRAY_QUIT_ID => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|app, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => restore_main_window(app),
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            runtime_diagnostic_snapshot,
            show_main_window,
            desktop_focus_webview,
            desktop_focus_trace,
            get_window_screen_rect,
            get_main_window_hwnd,
            session_info,
            open_external_url,
            open_file_transfer_window,
            close_current_window,
            authorize_main_window_close,
            set_window_theme,
            rpc,
            terminal_frames,
            check_update,
            install_update,
            pick_open_files,
            pick_open_private_key_file,
            pick_save_file,
            pick_directory,
            local_stat,
            local_realpath,
            local_read_dir,
            local_list_dir,
            local_home_dir,
            local_read_chunk,
            local_mkdir,
            local_create_file,
            local_remove,
            local_rename,
            local_copy_file,
            local_mkdir_relative,
            local_write_chunk,
            local_write_relative_chunk,
            local_stage_drop_file,
            local_open_path,
            local_open_with,
            local_reveal_path,
            local_detect_editors,
            local_launch_editor,
            local_copy_paths,
            local_compress,
            local_extract,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                let state = app.state::<AppRpc>().state.clone();
                tauri::async_runtime::block_on(async {
                    // Exit (not tray minimize/hide) ends the manually unlocked session.
                    state.remote_desktop.close_all(&state.tunnels).await;
                    if let Some(vault) = state.vault.lock().await.clone() { vault.lock().await; }
                    if let Some(service) = state.scripts.lock().await.clone() { service.shutdown().await; }
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::parse_window_behavior;
    use serde_json::json;

    #[test]
    fn parse_window_behavior_enables_transparency_only_when_needed() {
        assert!(!parse_window_behavior(json!({})).needs_transparency);
        assert!(!parse_window_behavior(json!({ "opacity": 100 })).needs_transparency);
        assert!(parse_window_behavior(json!({ "opacity": 85 })).needs_transparency);
        assert!(
            parse_window_behavior(json!({ "opacity": 100, "acrylic": true })).needs_transparency
        );
        assert!(
            parse_window_behavior(json!({ "opacity": 100, "vibrancy": true })).needs_transparency
        );
    }
}
