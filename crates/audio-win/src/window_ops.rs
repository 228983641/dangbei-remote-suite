use crate::send_input::{media_play_pause, mouse_wheel, send_vk, system_mute, tap_hotkey};
use core_proto::key_mapper::resolve_action_alias;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
    GWL_EXSTYLE, GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowLongW,
    GetWindowTextLengthW, GetWindowTextW, HWND_BROADCAST, HWND_NOTOPMOST, HWND_TOPMOST,
    IsIconic, IsWindowVisible, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    SC_MONITORPOWER, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_RESTORE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_SYSCOMMAND, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_VISIBLE,
};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuiteAction {
    ScreenshotRegion,
    ScreenshotOcr,
    ScreenshotTranslate,
    PinCapture,
    ScreenshotRepeatLast,
    ScreenshotDelayed,
    ScreenshotScroll,
    PinClipboard,
    SelectionTranslate,
    RecordGif,
}

#[derive(Default)]
pub struct ActionCallbacks {
    pub on_switch_ime: Option<Box<dyn Fn() + Send + Sync>>,
    pub on_toggle_auto_send: Option<Box<dyn Fn() + Send + Sync>>,
    pub on_notify: Option<Box<dyn Fn(&str) + Send + Sync>>,
    pub on_suite_action: Option<Box<dyn Fn(SuiteAction) + Send + Sync>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionPlan {
    Noop,
    Hotkey(&'static str),
    CustomHotkey(String),
    MouseWheel(i32),
    SwitchWindow(isize),
    ToggleAlwaysOnTop,
    ToggleBlackout,
    ToggleScreenPower,
    ClearInput,
    WetypeVCommand(&'static str),
    SystemMute,
    MediaPlayPause,
    SwitchIme,
    ToggleAutoSend,
    Suite(SuiteAction),
}

pub fn resolve_action_plan(action_id: &str) -> ActionPlan {
    let trimmed = action_id.trim();
    if trimmed.is_empty() || trimmed == "none" || trimmed == "voice_ptt" {
        return ActionPlan::Noop;
    }
    if let Some(custom) = trimmed.strip_prefix("custom:") {
        return ActionPlan::CustomHotkey(custom.trim().to_owned());
    }
    match resolve_action_alias(trimmed) {
        "none" | "voice_ptt" => ActionPlan::Noop,
        "send" => ActionPlan::Hotkey("enter"),
        "win_next" => ActionPlan::SwitchWindow(1),
        "win_prev" => ActionPlan::SwitchWindow(-1),
        "scroll_up" => ActionPlan::MouseWheel(120),
        "scroll_down" => ActionPlan::MouseWheel(-120),
        "pgup" => ActionPlan::Hotkey("pgup"),
        "pgdn" => ActionPlan::Hotkey("pgdn"),
        "win_task_view" => ActionPlan::Hotkey("lwin+tab"),
        "blackout_toggle" => ActionPlan::ToggleBlackout,
        "screen_toggle" => ActionPlan::ToggleScreenPower,
        "switch_ime" => ActionPlan::SwitchIme,
        "toggle_auto_send" => ActionPlan::ToggleAutoSend,
        "clear_input" => ActionPlan::ClearInput,
        "qq_screenshot" => ActionPlan::Hotkey("lctrl+lalt+a"),
        "wetype_phrases" => ActionPlan::WetypeVCommand("3"),
        "wetype_clipboard" => ActionPlan::WetypeVCommand("2"),
        "win_clipboard" => ActionPlan::Hotkey("lwin+v"),
        "toggle_always_on_top" => ActionPlan::ToggleAlwaysOnTop,
        "system_mute" => ActionPlan::SystemMute,
        "esc" => ActionPlan::Hotkey("esc"),
        "undo" => ActionPlan::Hotkey("lctrl+z"),
        "new_chat" => ActionPlan::Hotkey("lctrl+n"),
        "screenshot" => ActionPlan::Hotkey("lwin+lshift+s"),
        "copy" => ActionPlan::Hotkey("lctrl+c"),
        "paste" => ActionPlan::Hotkey("lctrl+v"),
        "show_desktop" => ActionPlan::Hotkey("lwin+d"),
        "media_play_pause" => ActionPlan::MediaPlayPause,
        "screenshot_region" => ActionPlan::Suite(SuiteAction::ScreenshotRegion),
        "screenshot_ocr" => ActionPlan::Suite(SuiteAction::ScreenshotOcr),
        "screenshot_translate" => ActionPlan::Suite(SuiteAction::ScreenshotTranslate),
        "pin_capture" => ActionPlan::Suite(SuiteAction::PinCapture),
        "screenshot_repeat_last" => ActionPlan::Suite(SuiteAction::ScreenshotRepeatLast),
        "screenshot_delayed" => ActionPlan::Suite(SuiteAction::ScreenshotDelayed),
        "screenshot_scroll" => ActionPlan::Suite(SuiteAction::ScreenshotScroll),
        "pin_clipboard" => ActionPlan::Suite(SuiteAction::PinClipboard),
        "selection_translate" => ActionPlan::Suite(SuiteAction::SelectionTranslate),
        "record_gif" => ActionPlan::Suite(SuiteAction::RecordGif),
        other => ActionPlan::CustomHotkey(other.to_owned()),
    }
}

pub fn execute_action(action_id: &str, callbacks: &ActionCallbacks) {
    match resolve_action_plan(action_id) {
        ActionPlan::Noop => {}
        ActionPlan::Hotkey(hk) => tap_hotkey(hk),
        ActionPlan::CustomHotkey(hk) => tap_hotkey(&hk),
        ActionPlan::MouseWheel(delta) => mouse_wheel(delta),
        ActionPlan::SwitchWindow(step) => {
            let title = switch_window_native(step);
            if !title.is_empty() {
                if let Some(cb) = &callbacks.on_notify {
                    cb(&format!("🪟 切换窗口：{title}"));
                }
            }
        }
        ActionPlan::ToggleAlwaysOnTop => {
            let now_top = toggle_always_on_top();
            if let Some(cb) = &callbacks.on_notify {
                cb(if now_top {
                    "📌 已置顶当前窗口"
                } else {
                    "📌 已取消窗口置顶"
                });
            }
        }
        ActionPlan::ToggleBlackout => {
            let _ = toggle_blackout_overlay();
        }
        ActionPlan::ToggleScreenPower => toggle_screen_power(),
        ActionPlan::ClearInput => {
            tap_hotkey("lctrl+a");
            thread::sleep(Duration::from_millis(30));
            tap_hotkey("backspace");
        }
        ActionPlan::WetypeVCommand(digit) => {
            tap_hotkey("v");
            thread::sleep(Duration::from_millis(150));
            tap_hotkey(digit);
        }
        ActionPlan::SystemMute => system_mute(),
        ActionPlan::MediaPlayPause => media_play_pause(),
        ActionPlan::SwitchIme => {
            if let Some(cb) = &callbacks.on_switch_ime {
                cb();
            }
        }
        ActionPlan::ToggleAutoSend => {
            if let Some(cb) = &callbacks.on_toggle_auto_send {
                cb();
            }
        }
        ActionPlan::Suite(action) => {
            if let Some(cb) = &callbacks.on_suite_action {
                cb(action);
            }
        }
    }
}

unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let wins = unsafe { &mut *(lparam.0 as *mut Vec<(isize, String)>) };
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return BOOL(1);
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return BOOL(1);
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize])
            .trim()
            .to_owned();
        if title.is_empty() || title == "Program Manager" || title == "Windows Input Experience" {
            return BOOL(1);
        }
        wins.push((hwnd.0 as isize, title));
    }
    BOOL(1)
}

pub fn list_real_windows() -> Vec<(isize, String)> {
    let mut wins = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_windows_cb), LPARAM(&mut wins as *mut _ as isize));
    }
    wins
}

struct WindowCycleState {
    list: Vec<(isize, String)>,
    idx: usize,
    last_ts: Option<Instant>,
}

static WIN_CYCLE_STATE: OnceLock<Mutex<WindowCycleState>> = OnceLock::new();

pub fn switch_window_native(step: isize) -> String {
    let mutex = WIN_CYCLE_STATE.get_or_init(|| {
        Mutex::new(WindowCycleState {
            list: Vec::new(),
            idx: 0,
            last_ts: None,
        })
    });
    let mut state = mutex.lock().unwrap();
    let now = Instant::now();
    let expired = state
        .last_ts
        .map(|ts| now.duration_since(ts) > Duration::from_secs(4))
        .unwrap_or(true);

    if state.list.is_empty() || expired {
        state.list = list_real_windows();
        let fg = unsafe { GetForegroundWindow().0 as isize };
        state.idx = state
            .list
            .iter()
            .position(|(h, _)| *h == fg)
            .unwrap_or(0);
    }

    if state.list.len() < 2 {
        return String::new();
    }

    let len = state.list.len() as isize;
    state.idx = ((state.idx as isize + step).rem_euclid(len)) as usize;
    state.last_ts = Some(now);

    let (hwnd_raw, title) = state.list[state.idx].clone();
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        // Brief Alt unlock for SetForegroundWindow on Windows 11
        send_vk(0x12, false);
        send_vk(0x12, true);
        let _ = SetForegroundWindow(hwnd);
    }

    title.chars().take(28).collect()
}

pub fn toggle_always_on_top() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let is_top = (ex_style & WS_EX_TOPMOST.0) != 0;
        let target = if is_top { HWND_NOTOPMOST } else { HWND_TOPMOST };
        let _ = SetWindowPos(hwnd, target, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        !is_top
    }
}

struct ScreenPowerState {
    is_off: bool,
    last_toggle: Option<Instant>,
}

static SCREEN_POWER_STATE: OnceLock<Mutex<ScreenPowerState>> = OnceLock::new();

pub fn toggle_screen_power() {
    let mutex = SCREEN_POWER_STATE.get_or_init(|| {
        Mutex::new(ScreenPowerState {
            is_off: false,
            last_toggle: None,
        })
    });
    let mut state = mutex.lock().unwrap();
    let now = Instant::now();
    if let Some(prev) = state.last_toggle {
        if now.duration_since(prev) < Duration::from_millis(800) {
            return;
        }
    }
    state.last_toggle = Some(now);
    if !state.is_off {
        state.is_off = true;
        thread::sleep(Duration::from_millis(250));
        unsafe {
            let _ = PostMessageW(
                HWND_BROADCAST,
                WM_SYSCOMMAND,
                WPARAM(SC_MONITORPOWER as usize),
                LPARAM(2),
            );
        }
    } else {
        state.is_off = false;
        unsafe {
            let _ = PostMessageW(
                HWND_BROADCAST,
                WM_SYSCOMMAND,
                WPARAM(SC_MONITORPOWER as usize),
                LPARAM(-1),
            );
        }
    }
}

static BLACKOUT_HWND: OnceLock<Mutex<Option<isize>>> = OnceLock::new();
static BLACKOUT_CREATED_AT: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
static BLACKOUT_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn blackout_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == 0x1B => {
            let too_soon = BLACKOUT_CREATED_AT
                .get()
                .and_then(|m| m.lock().ok())
                .and_then(|g| *g)
                .map(|t| t.elapsed() < Duration::from_millis(220))
                .unwrap_or(false);
            if !too_soon {
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub fn toggle_blackout_overlay() -> bool {
    let slot = BLACKOUT_HWND.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap();
    if let Some(hwnd_raw) = guard.take() {
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        return false;
    }

    let _ = thread::Builder::new()
        .name("DangbeiBlackoutOverlay".to_owned())
        .spawn(move || unsafe {
            let hinst = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
            let cls_name: Vec<u16> = "DangbeiBlackoutOverlay"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();

            if !BLACKOUT_CLASS_REGISTERED.swap(true, Ordering::AcqRel) {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(blackout_wndproc),
                    hInstance: hinst.into(),
                    hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                    lpszClassName: PCWSTR(cls_name.as_ptr()),
                    ..Default::default()
                };
                RegisterClassW(&wc);
            }

            let mut vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let mut vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let mut vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let mut vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if vw <= 0 || vh <= 0 {
                vx = 0;
                vy = 0;
                vw = GetSystemMetrics(SM_CXSCREEN);
                vh = GetSystemMetrics(SM_CYSCREEN);
            }

            let Ok(hwnd) = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                PCWSTR(cls_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP | WS_VISIBLE,
                vx,
                vy,
                vw,
                vh,
                HWND::default(),
                None,
                hinst,
                None,
            ) else {
                return;
            };

            {
                let slot = BLACKOUT_HWND.get_or_init(|| Mutex::new(None));
                *slot.lock().unwrap() = Some(hwnd.0 as isize);
                let ts = BLACKOUT_CREATED_AT.get_or_init(|| Mutex::new(None));
                *ts.lock().unwrap() = Some(Instant::now());
            }

            let _ = SetWindowPos(hwnd, HWND_TOPMOST, vx, vy, vw, vh, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let slot = BLACKOUT_HWND.get_or_init(|| Mutex::new(None));
            let mut guard = slot.lock().unwrap();
            if *guard == Some(hwnd.0 as isize) {
                *guard = None;
            }
        });

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_proto::key_mapper::ACTION_CATALOG;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn all_38_catalog_actions_and_aliases_resolve_cleanly() {
        assert_eq!(ACTION_CATALOG.len(), 38);
        for def in ACTION_CATALOG {
            let plan = resolve_action_plan(def.id);
            if def.id == "none" {
                assert_eq!(plan, ActionPlan::Noop);
            } else {
                assert_ne!(plan, ActionPlan::Noop, "action {} mapped to Noop", def.id);
            }
        }
        assert_eq!(resolve_action_plan("voice_ptt"), ActionPlan::Noop);
        assert_eq!(resolve_action_plan("app_next"), ActionPlan::SwitchWindow(1));
        assert_eq!(
            resolve_action_plan("smart_app_switch"),
            ActionPlan::SwitchWindow(1)
        );
        assert_eq!(
            resolve_action_plan("app_prev"),
            ActionPlan::SwitchWindow(-1)
        );
        assert_eq!(
            resolve_action_plan("task_view"),
            ActionPlan::Hotkey("lwin+tab")
        );
        assert_eq!(
            resolve_action_plan("custom:ctrl+shift+p"),
            ActionPlan::CustomHotkey("ctrl+shift+p".to_owned())
        );
    }

    #[test]
    fn execute_action_dispatches_callbacks_and_all_10_suite_actions() {
        let ime_hits = Arc::new(AtomicUsize::new(0));
        let auto_send_hits = Arc::new(AtomicUsize::new(0));
        let suite_log = Arc::new(Mutex::new(Vec::<SuiteAction>::new()));

        let callbacks = ActionCallbacks {
            on_switch_ime: Some(Box::new({
                let c = Arc::clone(&ime_hits);
                move || {
                    c.fetch_add(1, Ordering::Relaxed);
                }
            })),
            on_toggle_auto_send: Some(Box::new({
                let c = Arc::clone(&auto_send_hits);
                move || {
                    c.fetch_add(1, Ordering::Relaxed);
                }
            })),
            on_notify: None,
            on_suite_action: Some(Box::new({
                let log = Arc::clone(&suite_log);
                move |act| {
                    log.lock().unwrap().push(act);
                }
            })),
        };

        execute_action("none", &callbacks);
        execute_action("voice_ptt", &callbacks);
        execute_action("switch_ime", &callbacks);
        execute_action("toggle_auto_send", &callbacks);
        execute_action("screenshot_region", &callbacks);
        execute_action("screenshot_ocr", &callbacks);
        execute_action("screenshot_translate", &callbacks);
        execute_action("pin_capture", &callbacks);
        execute_action("screenshot_repeat_last", &callbacks);
        execute_action("screenshot_delayed", &callbacks);
        execute_action("screenshot_scroll", &callbacks);
        execute_action("pin_clipboard", &callbacks);
        execute_action("selection_translate", &callbacks);
        execute_action("record_gif", &callbacks);

        assert_eq!(ime_hits.load(Ordering::Relaxed), 1);
        assert_eq!(auto_send_hits.load(Ordering::Relaxed), 1);
        assert_eq!(
            *suite_log.lock().unwrap(),
            vec![
                SuiteAction::ScreenshotRegion,
                SuiteAction::ScreenshotOcr,
                SuiteAction::ScreenshotTranslate,
                SuiteAction::PinCapture,
                SuiteAction::ScreenshotRepeatLast,
                SuiteAction::ScreenshotDelayed,
                SuiteAction::ScreenshotScroll,
                SuiteAction::PinClipboard,
                SuiteAction::SelectionTranslate,
                SuiteAction::RecordGif,
            ]
        );
    }

    #[test]
    fn enumerates_visible_windows() {
        let _wins = list_real_windows();
    }
}
