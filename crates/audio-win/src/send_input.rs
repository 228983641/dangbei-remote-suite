use core_proto::ime_profiles::{HotkeyMode, HotkeyOutput, HotkeyStateMachine, is_extended_vk, parse_hotkey};
use std::thread;
use std::time::Duration;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOUSEEVENTF_WHEEL, MOUSEINPUT, MapVirtualKeyW, SendInput,
    VIRTUAL_KEY,
};

pub const INTER_KEY_DELAY_MS: u64 = 15;
pub const TAP_HOLD_DELAY_MS: u64 = 40;

pub fn send_vk(vk: u16, is_up: bool) {
    let mut flags = if is_up {
        KEYEVENTF_KEYUP
    } else {
        Default::default()
    };
    if is_extended_vk(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

pub fn press_vks(vks: &[u16]) {
    for (idx, &vk) in vks.iter().enumerate() {
        send_vk(vk, false);
        if idx + 1 < vks.len() {
            thread::sleep(Duration::from_millis(INTER_KEY_DELAY_MS));
        }
    }
}

pub fn release_vks(vks: &[u16]) {
    for (idx, &vk) in vks.iter().enumerate() {
        send_vk(vk, true);
        if idx + 1 < vks.len() {
            thread::sleep(Duration::from_millis(INTER_KEY_DELAY_MS));
        }
    }
}

pub fn tap_hotkey(hotkey_str: &str) {
    let vks = parse_hotkey(hotkey_str);
    if vks.is_empty() {
        return;
    }
    press_vks(&vks);
    thread::sleep(Duration::from_millis(TAP_HOLD_DELAY_MS));
    let rev: Vec<u16> = vks.into_iter().rev().collect();
    release_vks(&rev);
}

pub fn mouse_wheel(delta: i32) {
    for i in 0..3 {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: delta as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
        if i < 2 {
            thread::sleep(Duration::from_millis(INTER_KEY_DELAY_MS));
        }
    }
}

pub fn media_play_pause() {
    const VK_MEDIA_PLAY_PAUSE: u16 = 0xB3;
    send_vk(VK_MEDIA_PLAY_PAUSE, false);
    thread::sleep(Duration::from_millis(20));
    send_vk(VK_MEDIA_PLAY_PAUSE, true);
}

pub fn system_mute() {
    const VK_VOLUME_MUTE: u16 = 0xAD;
    send_vk(VK_VOLUME_MUTE, false);
    thread::sleep(Duration::from_millis(20));
    send_vk(VK_VOLUME_MUTE, true);
}

/// Executes IME hold/toggle transitions via Windows `SendInput` using `HotkeyStateMachine`.
#[derive(Debug, Default)]
pub struct WinHotkeyExecutor {
    sm: HotkeyStateMachine,
}

impl WinHotkeyExecutor {
    pub fn new(hotkey: &str, mode: HotkeyMode) -> Self {
        Self {
            sm: HotkeyStateMachine::new(hotkey, mode),
        }
    }

    pub fn is_active(&self) -> bool {
        self.sm.is_active()
    }

    pub fn configure(&mut self, hotkey: &str, mode: HotkeyMode) {
        if let Some(out) = self.sm.configure(hotkey, mode) {
            Self::execute_output(out);
        }
    }

    pub fn on_voice_start(&mut self) {
        if let Some(out) = self.sm.on_voice_start() {
            Self::execute_output(out);
        }
    }

    pub fn on_voice_stop(&mut self) {
        if let Some(out) = self.sm.on_voice_stop() {
            Self::execute_output(out);
        }
    }

    fn execute_output(out: HotkeyOutput) {
        match out {
            HotkeyOutput::PressSequence(vks) => press_vks(&vks),
            HotkeyOutput::ReleaseSequence(vks) => release_vks(&vks),
            HotkeyOutput::Tap(vks) => {
                press_vks(&vks);
                thread::sleep(Duration::from_millis(TAP_HOLD_DELAY_MS));
                let rev: Vec<u16> = vks.into_iter().rev().collect();
                release_vks(&rev);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executor_tracks_hold_and_toggle_without_panic() {
        let mut exec = WinHotkeyExecutor::new("", HotkeyMode::None);
        exec.on_voice_start();
        assert!(!exec.is_active());
        exec.configure("ralt", HotkeyMode::Hold);
        assert!(!exec.is_active());
    }
}
