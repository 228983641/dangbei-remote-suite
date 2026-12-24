use std::cell::Cell;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use windows::core::PCWSTR;

const VK_F5: u32 = 0x74;
const VK_F6: u32 = 0x75;
const VK_F7: u32 = 0x76;
const VK_BROWSER_BACK: u32 = 0xA6;
const VK_BROWSER_HOME: u32 = 0xAC;

const APPKEY_7_PATH: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\AppKey\7";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    F5Down,
    F5Up,
}

struct HookFlags {
    swallow_f5: AtomicBool,
    ai_key_mapping_enabled: AtomicBool,
}

struct HookShared {
    flags: Arc<HookFlags>,
    f5_held: AtomicBool,
    tx: mpsc::SyncSender<HookEvent>,
}

thread_local! {
    static HOOK_SHARED_PTR: Cell<*const HookShared> = const { Cell::new(ptr::null()) };
}

/// Strictly non-blocking `WH_KEYBOARD_LL` callback:
/// - Zero mutexes, zero I/O, zero `SendInput`.
/// - Only inspects `LLKHF_INJECTED` and `vkCode`, and sends `HookEvent` over a bounded `SyncSender`.
unsafe extern "system" fn low_level_keyboard_proc(
    n_code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if n_code >= 0 {
        let ptr = HOOK_SHARED_PTR.with(|c| c.get());
        if !ptr.is_null() {
            let shared = unsafe { &*ptr };
            let kb = unsafe { &*(l_param.0 as *const KBDLLHOOKSTRUCT) };
            let is_injected = (kb.flags.0 & LLKHF_INJECTED.0) != 0;

            if !is_injected {
                let msg = w_param.0 as u32;
                if kb.vkCode == VK_F5 {
                    if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                        if !shared.f5_held.swap(true, Ordering::AcqRel) {
                            let _ = shared.tx.try_send(HookEvent::F5Down);
                        }
                    } else if (msg == WM_KEYUP || msg == WM_SYSKEYUP)
                        && shared.f5_held.swap(false, Ordering::AcqRel)
                    {
                        let _ = shared.tx.try_send(HookEvent::F5Up);
                    }
                    if shared.flags.swallow_f5.load(Ordering::Acquire) {
                        return LRESULT(1);
                    }
                } else if shared.flags.ai_key_mapping_enabled.load(Ordering::Acquire)
                    && matches!(
                        kb.vkCode,
                        VK_BROWSER_HOME | VK_BROWSER_BACK | VK_F6 | VK_F7
                    )
                {
                    return LRESULT(1);
                }
            }
        }
    }

    unsafe { CallNextHookEx(HHOOK::default(), n_code, w_param, l_param) }
}

pub struct F5SwallowHook {
    flags: Arc<HookFlags>,
    state: Mutex<Option<HookHandle>>,
}

struct HookHandle {
    thread_id: u32,
    hook_thread: JoinHandle<()>,
    dispatch_thread: JoinHandle<()>,
}

impl F5SwallowHook {
    pub fn new(swallow_f5: bool, ai_key_mapping_enabled: bool) -> Self {
        Self {
            flags: Arc::new(HookFlags {
                swallow_f5: AtomicBool::new(swallow_f5),
                ai_key_mapping_enabled: AtomicBool::new(ai_key_mapping_enabled),
            }),
            state: Mutex::new(None),
        }
    }

    pub fn set_swallow_f5(&self, enabled: bool) {
        self.flags.swallow_f5.store(enabled, Ordering::Release);
    }

    pub fn set_ai_key_mapping_enabled(&self, enabled: bool) {
        self.flags
            .ai_key_mapping_enabled
            .store(enabled, Ordering::Release);
    }

    pub fn is_running(&self) -> bool {
        self.state.lock().unwrap().is_some()
    }

    pub fn start(
        &self,
        on_f5_down: Option<Arc<dyn Fn() + Send + Sync>>,
        on_f5_up: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<(), windows::core::Error> {
        let mut guard = self.state.lock().unwrap();
        if guard.is_some() {
            return Ok(());
        }

        let (tx, rx) = mpsc::sync_channel::<HookEvent>(64);
        let shared = Arc::new(HookShared {
            flags: Arc::clone(&self.flags),
            f5_held: AtomicBool::new(false),
            tx,
        });

        // Keep shared flags linked via polling? Even better: expose Arc<HookShared> or share the
        // AtomicBools? Wait: let's store a weak/arc or share the exact flags!
        // Let's keep it simple: dispatch thread runs until rx closes; we also keep `shared` alive.
        let dispatch_thread = thread::Builder::new()
            .name("F5HookDispatch".to_owned())
            .spawn(move || {
                while let Ok(ev) = rx.recv() {
                    match ev {
                        HookEvent::F5Down => {
                            if let Some(cb) = &on_f5_down {
                                cb();
                            }
                        }
                        HookEvent::F5Up => {
                            if let Some(cb) = &on_f5_up {
                                cb();
                            }
                        }
                    }
                }
            })
            .expect("spawn F5HookDispatch");

        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32, windows::core::Error>>(1);
        let shared_hook = Arc::clone(&shared);

        let hook_thread = thread::Builder::new()
            .name("F5SwallowHook".to_owned())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                HOOK_SHARED_PTR.with(|c| c.set(Arc::as_ptr(&shared_hook)));

                let hook_res = unsafe {
                    SetWindowsHookExW(
                        WH_KEYBOARD_LL,
                        Some(low_level_keyboard_proc),
                        HINSTANCE::default(),
                        0,
                    )
                };

                let hhook = match hook_res {
                    Ok(h) => {
                        let _ = ready_tx.send(Ok(tid));
                        h
                    }
                    Err(e) => {
                        HOOK_SHARED_PTR.with(|c| c.set(ptr::null()));
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };

                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    let _ = UnhookWindowsHookEx(hhook);
                }

                HOOK_SHARED_PTR.with(|c| c.set(ptr::null()));
                drop(shared_hook);
            })
            .expect("spawn F5SwallowHook");

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => {
                *guard = Some(HookHandle {
                    thread_id,
                    hook_thread,
                    dispatch_thread,
                });
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = hook_thread.join();
                let _ = dispatch_thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = hook_thread.join();
                let _ = dispatch_thread.join();
                Err(windows::core::Error::from_win32())
            }
        }
    }

    pub fn stop(&self) {
        let handle = self.state.lock().unwrap().take();
        if let Some(h) = handle {
            unsafe {
                let _ = PostThreadMessageW(h.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            let _ = h.hook_thread.join();
            let _ = h.dispatch_thread.join();
        }
    }
}

impl Drop for F5SwallowHook {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Manages `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\AppKey\7\ShellExecute`
/// so Dangbei `AC Home` never opens random browser tabs when enabled.
pub fn set_browser_home_disabled(disabled: bool) -> Result<(), windows::core::Error> {
    let subkey: Vec<u16> = APPKEY_7_PATH.encode_utf16().chain(std::iter::once(0)).collect();
    if disabled {
        let mut hkey = HKEY::default();
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if rc.is_err() {
            return Err(windows::core::Error::from_hresult(rc.to_hresult()));
        }
        let val_name: Vec<u16> = "ShellExecute".encode_utf16().chain(std::iter::once(0)).collect();
        let empty_str_bytes: [u8; 2] = [0, 0];
        let set_rc = unsafe {
            RegSetValueExW(
                hkey,
                PCWSTR(val_name.as_ptr()),
                0,
                REG_SZ,
                Some(&empty_str_bytes),
            )
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if set_rc.is_err() {
            return Err(windows::core::Error::from_hresult(set_rc.to_hresult()));
        }
    } else {
        let rc = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr())) };
        if rc.is_err() && rc != ERROR_FILE_NOT_FOUND {
            return Err(windows::core::Error::from_hresult(rc.to_hresult()));
        }
    }
    Ok(())
}

pub fn is_browser_home_disabled() -> bool {
    let subkey: Vec<u16> = APPKEY_7_PATH.encode_utf16().chain(std::iter::once(0)).collect();
    let val_name: Vec<u16> = "ShellExecute".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut hkey)
            .is_err()
        {
            return false;
        }
        let mut buf = [0u8; 64];
        let mut len = buf.len() as u32;
        let rc = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            None,
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        );
        let _ = RegCloseKey(hkey);
        rc.is_ok() && len <= 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_and_uninstalls_low_level_keyboard_hook_cleanly() {
        let hook = F5SwallowHook::new(true, true);
        hook.start(None, None).expect("install WH_KEYBOARD_LL hook");
        assert!(hook.is_running());
        hook.set_swallow_f5(false);
        hook.set_ai_key_mapping_enabled(false);
        hook.stop();
        assert!(!hook.is_running());
    }

    #[test]
    fn toggles_appkey_7_and_restores_previous_state() {
        let prev = is_browser_home_disabled();
        set_browser_home_disabled(true).expect("enable AppKey\\7 suppression");
        assert!(is_browser_home_disabled());
        set_browser_home_disabled(false).expect("disable AppKey\\7 suppression");
        assert!(!is_browser_home_disabled());
        if prev {
            set_browser_home_disabled(true).expect("restore AppKey\\7");
        }
    }
}
