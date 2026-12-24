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

struct RegisteredHotkeys {
    region: String,
    ocr: String,
    translate: String,
}

impl RegisteredHotkeys {
    fn sync(&mut self, cfg: &core_proto::config::CaptureConfig) {
        if self.region != cfg.hotkey_region {
            unsafe {
                let _ = UnregisterHotKey(HWND::default(), HOTKEY_ID_REGION);
            }
            if let Some((mods, vk)) = parse_global_hotkey(&cfg.hotkey_region) {
                unsafe {
                    let _ = RegisterHotKey(HWND::default(), HOTKEY_ID_REGION, mods, vk);
                }
            }
            self.region = cfg.hotkey_region.clone();
        }
        if self.ocr != cfg.hotkey_ocr {
            unsafe {
                let _ = UnregisterHotKey(HWND::default(), HOTKEY_ID_OCR);
            }
            if let Some((mods, vk)) = parse_global_hotkey(&cfg.hotkey_ocr) {
                unsafe {
                    let _ = RegisterHotKey(HWND::default(), HOTKEY_ID_OCR, mods, vk);
                }
            }
            self.ocr = cfg.hotkey_ocr.clone();
        }
        if self.translate != cfg.hotkey_translate {
            unsafe {
                let _ = UnregisterHotKey(HWND::default(), HOTKEY_ID_TRANSLATE);
            }
            if let Some((mods, vk)) = parse_global_hotkey(&cfg.hotkey_translate) {
                unsafe {
                    let _ = RegisterHotKey(HWND::default(), HOTKEY_ID_TRANSLATE, mods, vk);
                }
            }
            self.translate = cfg.hotkey_translate.clone();
        }
    }

    fn unregister_all(&self) {
        unsafe {
            let _ = UnregisterHotKey(HWND::default(), HOTKEY_ID_REGION);
            let _ = UnregisterHotKey(HWND::default(), HOTKEY_ID_OCR);
            let _ = UnregisterHotKey(HWND::default(), HOTKEY_ID_TRANSLATE);
        }
    }
}

pub fn run_tray_loop(bridge: Arc<HbgBridge>, stop_flag: Arc<AtomicBool>) -> Result<()> {
    let icon = load_tray_icon()?;

    let menu = Menu::new();
    let item_open_ui = MenuItem::new("打开设置与工作台", true, None);
    let item_region = MenuItem::new("区域截图", true, None);
    let item_ocr = MenuItem::new("截图识别 OCR", true, None);
    let item_translate = MenuItem::new("截图翻译", true, None);
    let item_pin = MenuItem::new("截图并置顶贴图", true, None);
    let item_toggle_service = MenuItem::new("启动/停止语音桥接", true, None);
    let item_quit = MenuItem::new("退出", true, None);

    menu.append(&item_open_ui)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&item_region)?;
    menu.append(&item_ocr)?;
    menu.append(&item_translate)?;
    menu.append(&item_pin)?;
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

    let mut hotkeys = RegisteredHotkeys {
        region: String::new(),
        ocr: String::new(),
        translate: String::new(),
    };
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
            } else if ev.id == item_ocr.id() {
                bridge.trigger_suite_action(SuiteAction::ScreenshotOcr);
            } else if ev.id == item_translate.id() {
                bridge.trigger_suite_action(SuiteAction::ScreenshotTranslate);
            } else if ev.id == item_pin.id() {
                bridge.trigger_suite_action(SuiteAction::PinCapture);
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
