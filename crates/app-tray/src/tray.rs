use std::sync::mpsc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use audio_win::window_ops::SuiteAction;
use core_proto::ime_profiles::vk_from_name;
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, SetTimer, TranslateMessage, WM_APP,
    WM_HOTKEY, WM_QUIT, WM_TIMER,
};

use crate::bridge::{HbgBridge, trim_working_set};

const APP_PNG_BYTES: &[u8] = include_bytes!("../../../assets/app.png");

const HOTKEY_ID_REGION: i32 = 1;
const HOTKEY_ID_OCR: i32 = 2;
const HOTKEY_ID_TRANSLATE: i32 = 3;
const HOTKEY_ID_REPEAT_LAST: i32 = 4;
const HOTKEY_ID_DELAYED: i32 = 5;
const HOTKEY_ID_SCROLL: i32 = 6;
const HOTKEY_ID_PIN_CLIPBOARD: i32 = 7;
const HOTKEY_ID_SELECTION_TRANSLATE: i32 = 8;
const HOTKEY_ID_RECORD_GIF: i32 = 9;
const WM_TRAY_WAKE: u32 = WM_APP + 7;
const TIMER_HOTKEY_SYNC: usize = 101;

fn load_tray_icon() -> Result<Icon> {
    let img = image::load_from_memory(APP_PNG_BYTES)
        .context("decode embedded assets/app.png")?
        .into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).context("create tray Icon from RGBA")
}

pub fn parse_global_hotkey(hotkey_str: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = MOD_NOREPEAT;
    let mut vk: Option<u32> = None;

    for part in hotkey_str.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "lctrl" | "rctrl" => mods |= MOD_CONTROL,
            "alt" | "lalt" | "ralt" => mods |= MOD_ALT,
            "shift" | "lshift" | "rshift" => mods |= MOD_SHIFT,
            "win" | "lwin" | "rwin" | "super" => mods |= MOD_WIN,
            other => {
                if let Some(code) = vk_from_name(other) {
                    vk = Some(u32::from(code));
                }
            }
        }
    }

    vk.map(|k| (mods, k))
}

#[derive(Default)]
struct RegisteredHotkeys {
    region: String,
    ocr: String,
    translate: String,
    repeat_last: String,
    delayed: String,
    scroll: String,
    pin_clipboard: String,
    selection_translate: String,
    record_gif: String,
}

fn sync_one_hotkey(id: i32, current: &mut String, desired: &str) {
    if current.as_str() != desired {
        unsafe {
            let _ = UnregisterHotKey(HWND::default(), id);
        }
        if !desired.trim().is_empty()
            && let Some((mods, vk)) = parse_global_hotkey(desired)
        {
            unsafe {
                let _ = RegisterHotKey(HWND::default(), id, mods, vk);
            }
        }
        *current = desired.to_owned();
    }
}

impl RegisteredHotkeys {
    fn sync(&mut self, cfg: &core_proto::config::CaptureConfig) {
        sync_one_hotkey(HOTKEY_ID_REGION, &mut self.region, &cfg.hotkey_region);
        sync_one_hotkey(HOTKEY_ID_OCR, &mut self.ocr, &cfg.hotkey_ocr);
        sync_one_hotkey(HOTKEY_ID_TRANSLATE, &mut self.translate, &cfg.hotkey_translate);
        sync_one_hotkey(
            HOTKEY_ID_REPEAT_LAST,
            &mut self.repeat_last,
            &cfg.hotkey_repeat_last,
        );
        sync_one_hotkey(HOTKEY_ID_DELAYED, &mut self.delayed, &cfg.hotkey_delayed);
        sync_one_hotkey(HOTKEY_ID_SCROLL, &mut self.scroll, &cfg.hotkey_scroll);
        sync_one_hotkey(
            HOTKEY_ID_PIN_CLIPBOARD,
            &mut self.pin_clipboard,
            &cfg.hotkey_pin_clipboard,
        );
        sync_one_hotkey(
            HOTKEY_ID_SELECTION_TRANSLATE,
            &mut self.selection_translate,
            &cfg.hotkey_selection_translate,
        );
        sync_one_hotkey(
            HOTKEY_ID_RECORD_GIF,
            &mut self.record_gif,
            &cfg.hotkey_record_gif,
        );
    }

    fn unregister_all(&self) {
        for id in [
            HOTKEY_ID_REGION,
            HOTKEY_ID_OCR,
            HOTKEY_ID_TRANSLATE,
            HOTKEY_ID_REPEAT_LAST,
            HOTKEY_ID_DELAYED,
            HOTKEY_ID_SCROLL,
            HOTKEY_ID_PIN_CLIPBOARD,
            HOTKEY_ID_SELECTION_TRANSLATE,
            HOTKEY_ID_RECORD_GIF,
        ] {
            unsafe {
                let _ = UnregisterHotKey(HWND::default(), id);
            }
        }
    }
}

pub fn run_tray_loop(bridge: Arc<HbgBridge>, stop_flag: Arc<AtomicBool>) -> Result<()> {
    let icon = load_tray_icon()?;

    let menu = Menu::new();
    let item_open_ui = MenuItem::new("打开设置与工作台", true, None);
    let item_region = MenuItem::new("区域截图", true, None);
    let item_repeat = MenuItem::new("重复上次区域截图", true, None);
    let item_delayed = MenuItem::new("延时截图 (3s/5s)", true, None);
    let item_scroll = MenuItem::new("滚动长截图", true, None);
    let item_gif = MenuItem::new("区域 GIF 录屏", true, None);
    let item_ocr = MenuItem::new("截图识别 OCR", true, None);
    let item_translate = MenuItem::new("截图翻译", true, None);
    let item_sel_translate = MenuItem::new("划词翻译 (Ctrl+Alt+D)", true, None);
    let item_pin = MenuItem::new("截图并置顶贴图", true, None);
    let item_pin_clip = MenuItem::new("剪贴板图片置顶贴图", true, None);
    let item_toggle_service = MenuItem::new("启动/停止语音桥接", true, None);
    let item_quit = MenuItem::new("退出", true, None);

    menu.append(&item_open_ui)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item_region)?;
    menu.append(&item_repeat)?;
    menu.append(&item_delayed)?;
    menu.append(&item_scroll)?;
    menu.append(&item_gif)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item_ocr)?;
    menu.append(&item_translate)?;
    menu.append(&item_sel_translate)?;
    menu.append(&item_pin)?;
    menu.append(&item_pin_clip)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item_toggle_service)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item_quit)?;

    let _tray_icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("当贝无线麦与截图套件 · Dangbei Remote Suite")
        .with_icon(icon)
        .build()
        .context("build TrayIcon")?;

    let main_tid = unsafe { GetCurrentThreadId() };
    let (tray_tx, tray_rx) = mpsc::channel::<TrayIconEvent>();
    let (menu_tx, menu_rx) = mpsc::channel::<MenuEvent>();

    TrayIconEvent::set_event_handler(Some(move |ev| {
        let _ = tray_tx.send(ev);
        unsafe {
            let _ = PostThreadMessageW(main_tid, WM_TRAY_WAKE, WPARAM(0), LPARAM(0));
        }
    }));
    let menu_tx = std::sync::Mutex::new(menu_tx);
    MenuEvent::set_event_handler(Some(Arc::new(move |ev| {
        if let Ok(tx) = menu_tx.lock() {
            let _ = tx.send(ev);
        }
        unsafe {
            let _ = PostThreadMessageW(main_tid, WM_TRAY_WAKE, WPARAM(0), LPARAM(0));
        }
    })));

    let mut hotkeys = RegisteredHotkeys::default();
    hotkeys.sync(&bridge.config().capture);

    unsafe {
        let _ = SetTimer(HWND::default(), TIMER_HOTKEY_SYNC, 1500, None);
    }

    trim_working_set();

    let mut msg = MSG::default();
    while !stop_flag.load(Ordering::Acquire) {
        let ret = unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        if msg.message == WM_HOTKEY {
            match msg.wParam.0 as i32 {
                HOTKEY_ID_REGION => bridge.trigger_suite_action(SuiteAction::ScreenshotRegion),
                HOTKEY_ID_OCR => bridge.trigger_suite_action(SuiteAction::ScreenshotOcr),
                HOTKEY_ID_TRANSLATE => bridge.trigger_suite_action(SuiteAction::ScreenshotTranslate),
                HOTKEY_ID_REPEAT_LAST => {
                    bridge.trigger_suite_action(SuiteAction::ScreenshotRepeatLast)
                }
                HOTKEY_ID_DELAYED => bridge.trigger_suite_action(SuiteAction::ScreenshotDelayed),
                HOTKEY_ID_SCROLL => bridge.trigger_suite_action(SuiteAction::ScreenshotScroll),
                HOTKEY_ID_PIN_CLIPBOARD => bridge.trigger_suite_action(SuiteAction::PinClipboard),
                HOTKEY_ID_SELECTION_TRANSLATE => {
                    bridge.trigger_suite_action(SuiteAction::SelectionTranslate)
                }
                HOTKEY_ID_RECORD_GIF => bridge.trigger_suite_action(SuiteAction::RecordGif),
                _ => {}
            }
        } else if msg.message == WM_TIMER && msg.wParam.0 == TIMER_HOTKEY_SYNC {
            hotkeys.sync(&bridge.config().capture);
            if stop_flag.load(Ordering::Acquire) {
                unsafe {
                    let _ = PostThreadMessageW(main_tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
        } else {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        while let Ok(ev) = tray_rx.try_recv() {
            match ev {
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
                | TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => {
                    bridge.focus_or_launch_ui(None);
                }
                _ => {}
            }
        }

        while let Ok(ev) = menu_rx.try_recv() {
            if ev.id == item_open_ui.id() {
                bridge.focus_or_launch_ui(None);
            } else if ev.id == item_region.id() {
                bridge.trigger_suite_action(SuiteAction::ScreenshotRegion);
            } else if ev.id == item_repeat.id() {
                bridge.trigger_suite_action(SuiteAction::ScreenshotRepeatLast);
            } else if ev.id == item_delayed.id() {
                bridge.trigger_suite_action(SuiteAction::ScreenshotDelayed);
            } else if ev.id == item_scroll.id() {
                bridge.trigger_suite_action(SuiteAction::ScreenshotScroll);
            } else if ev.id == item_gif.id() {
                bridge.trigger_suite_action(SuiteAction::RecordGif);
            } else if ev.id == item_ocr.id() {
                bridge.trigger_suite_action(SuiteAction::ScreenshotOcr);
            } else if ev.id == item_translate.id() {
                bridge.trigger_suite_action(SuiteAction::ScreenshotTranslate);
            } else if ev.id == item_sel_translate.id() {
                bridge.trigger_suite_action(SuiteAction::SelectionTranslate);
            } else if ev.id == item_pin.id() {
                bridge.trigger_suite_action(SuiteAction::PinCapture);
            } else if ev.id == item_pin_clip.id() {
                bridge.trigger_suite_action(SuiteAction::PinClipboard);
            } else if ev.id == item_toggle_service.id() {
                if bridge.is_service_running() {
                    bridge.stop_service();
                } else {
                    let b = Arc::clone(&bridge);
                    std::thread::spawn(move || {
                        let _ = b.start_service();
                    });
                }
            } else if ev.id == item_quit.id() {
                stop_flag.store(true, Ordering::Release);
                unsafe {
                    let _ = PostThreadMessageW(main_tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    hotkeys.unregister_all();
    TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
    MenuEvent::set_event_handler(None::<Arc<dyn Fn(MenuEvent) + Send + Sync>>);
    Ok(())
}
