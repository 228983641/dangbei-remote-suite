#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyMode {
    Hold,
    Toggle,
    None,
}

impl HotkeyMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Hold => "hold",
            Self::Toggle => "toggle",
            Self::None => "none",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "hold" => Some(Self::Hold),
            "toggle" => Some(Self::Toggle),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImePreset {
    pub id: &'static str,
    pub name: &'static str,
    pub hotkey: &'static str,
    pub mode: HotkeyMode,
    pub tip: &'static str,
}

pub const IME_CYCLE_ORDER: [&str; 3] = ["wetype", "doubao", "win_dictation"];

pub const IME_PRESETS: [ImePreset; 7] = [
    ImePreset {
        id: "wetype",
        name: "微信输入法 (WeType)",
        hotkey: "lalt+z",
        mode: HotkeyMode::Hold,
        tip: "在微信输入法设置中开启「语音输入」并将麦克风选为 CABLE Output。默认按住 Left Alt + Z 说话、松手结束（也可在下方切为点按切换模式）。",
    },
    ImePreset {
        id: "doubao",
        name: "豆包输入法 (Doubao IME)",
        hotkey: "ralt",
        mode: HotkeyMode::Hold,
        tip: "在豆包输入法中将语音输入快捷键设为右 Alt（长按），系统默认麦克风选 CABLE Output。",
    },
    ImePreset {
        id: "sogou",
        name: "搜狗输入法 (Sogou)",
        hotkey: "rctrl",
        mode: HotkeyMode::Hold,
        tip: "在搜狗输入法语音设置中绑定右 Ctrl 为按住说话，并选择 CABLE Output 为录音设备。",
    },
    ImePreset {
        id: "iflytek",
        name: "讯飞输入法 (iFlyTek)",
        hotkey: "f6",
        mode: HotkeyMode::Toggle,
        tip: "在讯飞输入法 PC 版设置语音快捷键为 F6（按下开始、松手自动再按一次结束）。",
    },
    ImePreset {
        id: "win_dictation",
        name: "Windows 系统语音输入 (Win+H)",
        hotkey: "lwin+h",
        mode: HotkeyMode::Toggle,
        tip: "无需安装第三方输入法，直接调用 Windows 11 原生听写，需将系统默认麦克风设为 CABLE Output。",
    },
    ImePreset {
        id: "mic_only",
        name: "纯无线麦克风模式（无热键）",
        hotkey: "",
        mode: HotkeyMode::None,
        tip: "不发送任何键盘热键，仅把当贝遥控器语音实时推流到 VB-Cable，供任意软件直接使用。",
    },
    ImePreset {
        id: "custom",
        name: "自定义快捷键",
        hotkey: "ralt",
        mode: HotkeyMode::Hold,
        tip: "自由填写任意组合键（如 lalt+z / ralt / rctrl / f8），支持按住模式或切换模式。",
    },
];

pub fn find_ime_preset(id: &str) -> Option<&'static ImePreset> {
    IME_PRESETS.iter().find(|p| p.id == id)
}

pub fn vk_from_name(name: &str) -> Option<u16> {
    let norm = name.trim().to_ascii_lowercase();
    if norm.len() == 1 {
        let b = norm.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some(u16::from(b.to_ascii_uppercase()));
        }
        if b.is_ascii_digit() {
            return Some(u16::from(b));
        }
    }
    match norm.as_str() {
        "lalt" => Some(0xA4),
        "ralt" => Some(0xA5),
        "alt" => Some(0x12),
        "lctrl" => Some(0xA2),
        "rctrl" => Some(0xA3),
        "ctrl" => Some(0x11),
        "lshift" => Some(0xA0),
        "rshift" => Some(0xA1),
        "shift" => Some(0x10),
        "lwin" | "win" => Some(0x5B),
        "rwin" => Some(0x5C),
        "enter" => Some(0x0D),
        "esc" => Some(0x1B),
        "space" => Some(0x20),
        "tab" => Some(0x09),
        "backspace" => Some(0x08),
        "up" => Some(0x26),
        "down" => Some(0x28),
        "left" => Some(0x25),
        "right" => Some(0x27),
        "pgup" => Some(0x21),
        "pgdn" => Some(0x22),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "f1" => Some(0x70),
        "f2" => Some(0x71),
        "f3" => Some(0x72),
        "f4" => Some(0x73),
        "f5" => Some(0x74),
        "f6" => Some(0x75),
        "f7" => Some(0x76),
        "f8" => Some(0x77),
        "f9" => Some(0x78),
        "f10" => Some(0x79),
        "f11" => Some(0x7A),
        "f12" => Some(0x7B),
        _ => None,
    }
}

pub fn parse_hotkey(hotkey_str: &str) -> Vec<u16> {
    if hotkey_str.trim().is_empty() {
        return Vec::new();
    }
    hotkey_str
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(vk_from_name)
        .collect()
}

pub fn is_extended_vk(vk: u16) -> bool {
    matches!(
        vk,
        0xA3 | 0xA5 | 0x5B | 0x5C | 0x21 | 0x22 | 0x23 | 0x24 | 0x25 | 0x26 | 0x27 | 0x28
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyOutput {
    PressSequence(Vec<u16>),
    ReleaseSequence(Vec<u16>),
    Tap(Vec<u16>),
}

/// Pure-logic state machine for hold/toggle IME voice hotkeys (testable without SendInput).
#[derive(Debug, Clone)]
pub struct HotkeyStateMachine {
    hotkey: String,
    mode: HotkeyMode,
    active: bool,
    held_vks: Vec<u16>,
}

impl Default for HotkeyStateMachine {
    fn default() -> Self {
        Self::new("lalt+z", HotkeyMode::Hold)
    }
}

impl HotkeyStateMachine {
    pub fn new(hotkey: &str, mode: HotkeyMode) -> Self {
        Self {
            hotkey: hotkey.to_owned(),
            mode,
            active: false,
            held_vks: Vec::new(),
        }
    }

    pub fn hotkey(&self) -> &str {
        &self.hotkey
    }

    pub fn mode(&self) -> HotkeyMode {
        self.mode
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn configure(&mut self, hotkey: &str, mode: HotkeyMode) -> Option<HotkeyOutput> {
        let stop_out = if self.active {
            self.on_voice_stop()
        } else {
            None
        };
        self.hotkey = hotkey.to_owned();
        self.mode = mode;
        stop_out
    }

    pub fn on_voice_start(&mut self) -> Option<HotkeyOutput> {
        if self.active || self.mode == HotkeyMode::None || self.hotkey.trim().is_empty() {
            return None;
        }
        let vks = parse_hotkey(&self.hotkey);
        if vks.is_empty() {
            return None;
        }
        self.active = true;
        match self.mode {
            HotkeyMode::Hold => {
                self.held_vks = vks.clone();
                Some(HotkeyOutput::PressSequence(vks))
            }
            HotkeyMode::Toggle => Some(HotkeyOutput::Tap(vks)),
            HotkeyMode::None => None,
        }
    }

    pub fn on_voice_stop(&mut self) -> Option<HotkeyOutput> {
        if !self.active {
            return None;
        }
        self.active = false;
        match self.mode {
            HotkeyMode::Hold => {
                let mut rev = std::mem::take(&mut self.held_vks);
                rev.reverse();
                Some(HotkeyOutput::ReleaseSequence(rev))
            }
            HotkeyMode::Toggle => {
                let vks = parse_hotkey(&self.hotkey);
                if vks.is_empty() {
                    None
                } else {
                    Some(HotkeyOutput::Tap(vks))
                }
            }
            HotkeyMode::None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_7_presets_parse_cleanly() {
        assert_eq!(IME_PRESETS.len(), 7);
        for p in IME_PRESETS {
            if p.mode != HotkeyMode::None {
                let vks = parse_hotkey(p.hotkey);
                assert!(!vks.is_empty(), "preset {} failed hotkey parse", p.id);
            } else {
                assert!(parse_hotkey(p.hotkey).is_empty());
            }
        }
    }

    #[test]
    fn hold_and_toggle_state_transitions() {
        let mut sm = HotkeyStateMachine::new("lalt+z", HotkeyMode::Hold);
        assert_eq!(
            sm.on_voice_start(),
            Some(HotkeyOutput::PressSequence(vec![0xA4, b'Z' as u16]))
        );
        assert!(sm.is_active());
        assert_eq!(sm.on_voice_start(), None);
        assert_eq!(
            sm.on_voice_stop(),
            Some(HotkeyOutput::ReleaseSequence(vec![b'Z' as u16, 0xA4]))
        );
        assert!(!sm.is_active());

        let stop = sm.configure("lwin+h", HotkeyMode::Toggle);
        assert_eq!(stop, None);
        assert_eq!(
            sm.on_voice_start(),
            Some(HotkeyOutput::Tap(vec![0x5B, b'H' as u16]))
        );
        assert_eq!(
            sm.on_voice_stop(),
            Some(HotkeyOutput::Tap(vec![0x5B, b'H' as u16]))
        );

        sm.configure("", HotkeyMode::None);
        assert_eq!(sm.on_voice_start(), None);
    }

    #[test]
    fn extended_vk_detection() {
        assert!(is_extended_vk(0xA5)); // ralt
        assert!(is_extended_vk(0xA3)); // rctrl
        assert!(is_extended_vk(0x5B)); // lwin
        assert!(is_extended_vk(0x21)); // pgup
        assert!(!is_extended_vk(0xA4)); // lalt
        assert!(!is_extended_vk(b'Z' as u16));
    }
}
