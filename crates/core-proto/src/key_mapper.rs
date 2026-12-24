use std::collections::{BTreeMap, HashMap, HashSet};

pub const DOUBLE_CLICK_WINDOW_MS: u64 = 260;
pub const LONG_PRESS_THRESHOLD_MS: u64 = 550;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteButton {
    pub id: &'static str,
    pub name: &'static str,
    pub default_code: &'static str,
    pub default_action: &'static str,
    pub default_double: Option<&'static str>,
    pub default_long: Option<&'static str>,
    pub locked: bool,
    pub desc: &'static str,
}

pub const REMOTE_BUTTONS: [RemoteButton; 14] = [
    RemoteButton {
        id: "power",
        name: "电源键 (多数仅红外)",
        default_code: "cc:0x0030",
        default_action: "blackout_toggle",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "注：多数当贝遥控器电源键为纯红外(不发蓝牙包)；如按下无反应，请用已绑好「全屏纯黑模拟息屏」的主页键！",
    },
    RemoteButton {
        id: "voice",
        name: "语音键",
        default_code: "kbd:0x3e",
        default_action: "voice_ptt",
        default_double: None,
        default_long: None,
        locked: true,
        desc: "内置语音麦克风主按键（按住说话、松手上屏）",
    },
    RemoteButton {
        id: "up",
        name: "方向上",
        default_code: "kbd:0x52",
        default_action: "pgup",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "圆环上键：默认对话向上翻页 (不受鼠标位置影响)",
    },
    RemoteButton {
        id: "down",
        name: "方向下",
        default_code: "kbd:0x51",
        default_action: "pgdn",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "圆环下键：默认对话向下翻页 (不受鼠标位置影响)",
    },
    RemoteButton {
        id: "left",
        name: "方向左",
        default_code: "kbd:0x50",
        default_action: "win_prev",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "圆环左键：原生 Win32 瞬间切换到上一个软件窗口（零延迟、零弹窗）",
    },
    RemoteButton {
        id: "right",
        name: "方向右",
        default_code: "kbd:0x4f",
        default_action: "win_next",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "圆环右键：原生 Win32 瞬间切换到下一个软件窗口（连按依次轮换所有软件）",
    },
    RemoteButton {
        id: "ok",
        name: "OK 确认键",
        default_code: "kbd:0x28",
        default_action: "send",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "圆环中心键：默认发送消息 (Enter)",
    },
    RemoteButton {
        id: "back",
        name: "返回键",
        default_code: "cc:0x0224",
        default_action: "esc",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "方向环下方弧形键：默认返回/取消 (Esc)",
    },
    RemoteButton {
        id: "home",
        name: "主页键",
        default_code: "cc:0x0223",
        default_action: "blackout_toggle",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "左下房子键：已自动屏蔽浏览器首页，默认绑定「全屏纯黑模拟息屏」（按一下全屏黑屏，再按一下恢复）",
    },
    RemoteButton {
        id: "menu",
        name: "菜单键 ☰",
        default_code: "cc:0x0040",
        default_action: "paste",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "右下三横菜单键：默认粘贴 (Ctrl+V)",
    },
    RemoteButton {
        id: "vol_up",
        name: "音量 +",
        default_code: "cc:0x00e9",
        default_action: "none",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "音量加键：默认保持系统音量调节",
    },
    RemoteButton {
        id: "vol_down",
        name: "音量 -",
        default_code: "cc:0x00ea",
        default_action: "none",
        default_double: None,
        default_long: None,
        locked: false,
        desc: "音量减键：默认保持系统音量调节",
    },
    RemoteButton {
        id: "side_red",
        name: "侧边红键",
        default_code: "kbd:0x40",
        default_action: "undo",
        default_double: Some("qq_screenshot"),
        default_long: Some("clear_input"),
        locked: false,
        desc: "右侧上方红色键 (F7 已自动拦截防误触)：默认 单击=撤销重说 / 双击=QQ截图 (Ctrl+Alt+A) / 长按=清空输入框",
    },
    RemoteButton {
        id: "side_white",
        name: "侧边白键",
        default_code: "kbd:0x3f",
        default_action: "wetype_phrases",
        default_double: Some("win_clipboard"),
        default_long: Some("toggle_always_on_top"),
        locked: false,
        desc: "右侧下方白色键 (F6 已自动拦截防误触)：默认 单击=微信输入法常用词 (V3) / 双击=剪贴板 (Win+V) / 长按=置顶",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionDef {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
}

pub const ACTION_CATALOG: [ActionDef; 38] = [
    ActionDef { id: "none", label: "保持系统默认（不映射）", group: "基础" },
    ActionDef { id: "send", label: "发送消息 (Enter)", group: "AI 对话" },
    ActionDef { id: "scroll_up", label: "对话向上滚动 (滚轮上)", group: "AI 对话" },
    ActionDef { id: "scroll_down", label: "对话向下滚动 (滚轮下)", group: "AI 对话" },
    ActionDef { id: "pgup", label: "向上翻页 (PageUp)", group: "AI 对话" },
    ActionDef { id: "pgdn", label: "向下翻页 (PageDown)", group: "AI 对话" },
    ActionDef { id: "new_chat", label: "新建对话 (Ctrl+N)", group: "AI 对话" },
    ActionDef { id: "toggle_auto_send", label: "⚡ 开关「松手自动发送」极速模式", group: "AI 对话" },
    ActionDef { id: "clear_input", label: "🧹 一键清空输入框重说 (Ctrl+A+退格)", group: "AI 对话" },
    ActionDef { id: "wetype_phrases", label: "💬 打开微信输入法常用词 (V3)", group: "AI 对话" },
    ActionDef { id: "wetype_clipboard", label: "📋 打开微信输入法剪贴板 (V2)", group: "AI 对话" },
    ActionDef { id: "switch_ime", label: "🔄 一键切换语音输入法", group: "AI 对话" },
    ActionDef { id: "undo", label: "撤销重说 (Ctrl+Z)", group: "编辑" },
    ActionDef { id: "win_clipboard", label: "📋 打开系统剪贴板 (Win+V)", group: "编辑" },
    ActionDef { id: "copy", label: "复制 (Ctrl+C)", group: "编辑" },
    ActionDef { id: "paste", label: "粘贴 (Ctrl+V)", group: "编辑" },
    ActionDef { id: "esc", label: "返回 / 取消 (Esc)", group: "编辑" },
    ActionDef { id: "win_next", label: "🪟 切换到下一个软件窗口 (原生零延迟)", group: "窗口与系统" },
    ActionDef { id: "win_prev", label: "🪟 切换到上一个软件窗口 (原生零延迟)", group: "窗口与系统" },
    ActionDef { id: "win_task_view", label: "打开 Windows 任务视图 (Win+Tab)", group: "窗口与系统" },
    ActionDef { id: "toggle_always_on_top", label: "📌 当前窗口一键置顶 / 取消置顶", group: "窗口与系统" },
    ActionDef { id: "blackout_toggle", label: "🖤 全屏纯黑模拟息屏 / 退出黑屏", group: "窗口与系统" },
    ActionDef { id: "screen_toggle", label: "🌙 硬件显示器息屏 / 开屏切换", group: "窗口与系统" },
    ActionDef { id: "qq_screenshot", label: "📸 QQ 截图 (Ctrl+Alt+A)", group: "窗口与系统" },
    ActionDef { id: "screenshot", label: "📸 Windows 区域截图 (Win+Shift+S)", group: "窗口与系统" },
    ActionDef { id: "screenshot_region", label: "📸 区域截图（贴图 / 标注 / 复制）", group: "截图与识别" },
    ActionDef { id: "screenshot_ocr", label: "🔍 截图文字识别 (离线 OCR)", group: "截图与识别" },
    ActionDef { id: "screenshot_translate", label: "🌐 截图翻译 (OCR + 翻译)", group: "截图与识别" },
    ActionDef { id: "pin_capture", label: "📌 截图并置顶贴图", group: "截图与识别" },
    ActionDef { id: "screenshot_repeat_last", label: "🔁 重复上次区域截图", group: "截图与识别" },
    ActionDef { id: "screenshot_delayed", label: "⏱️ 延时截图 (3s / 5s)", group: "截图与识别" },
    ActionDef { id: "screenshot_scroll", label: "📜 滚动长截图", group: "截图与识别" },
    ActionDef { id: "pin_clipboard", label: "📋 剪贴板图片置顶贴图", group: "截图与识别" },
    ActionDef { id: "selection_translate", label: "✨ 划词翻译 (Ctrl+C + 浮窗)", group: "截图与识别" },
    ActionDef { id: "record_gif", label: "🎞️ 区域 GIF 录屏", group: "截图与识别" },
    ActionDef { id: "show_desktop", label: "老板键 / 返回桌面 (Win+D)", group: "窗口与系统" },
    ActionDef { id: "system_mute", label: "🔇 系统全局静音 / 取消静音", group: "媒体" },
    ActionDef { id: "media_play_pause", label: "⏯️ 播放 / 暂停媒体", group: "媒体" },
];

pub const AI_CODING_PRESET_BINDINGS: [(&str, &str); 13] = [
    ("power", "blackout_toggle"),
    ("up", "pgup"),
    ("down", "pgdn"),
    ("left", "win_prev"),
    ("right", "win_next"),
    ("ok", "send"),
    ("back", "esc"),
    ("home", "blackout_toggle"),
    ("menu", "paste"),
    ("vol_up", "none"),
    ("vol_down", "none"),
    ("side_red", "undo"),
    ("side_white", "wetype_phrases"),
];

pub const AI_CODING_PRESET_DOUBLE_BINDINGS: [(&str, &str); 2] = [
    ("side_red", "qq_screenshot"),
    ("side_white", "win_clipboard"),
];

pub const AI_CODING_PRESET_LONG_BINDINGS: [(&str, &str); 2] = [
    ("side_red", "clear_input"),
    ("side_white", "toggle_always_on_top"),
];

pub fn default_button_actions() -> BTreeMap<String, String> {
    AI_CODING_PRESET_BINDINGS
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub fn default_button_double_actions() -> BTreeMap<String, String> {
    AI_CODING_PRESET_DOUBLE_BINDINGS
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub fn default_button_long_actions() -> BTreeMap<String, String> {
    AI_CODING_PRESET_LONG_BINDINGS
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub fn default_button_codes() -> BTreeMap<String, String> {
    REMOTE_BUTTONS
        .iter()
        .map(|b| (b.id.to_owned(), b.default_code.to_owned()))
        .collect()
}

/// Hardware code aliases observed across Dangbei remote (HBG RC) firmware revisions.
/// For example, some HBG RC units send HID Keyboard Escape (`kbd:0x29`) for the Back
/// button instead of Consumer Control AC Back (`cc:0x0224`), or HID Application
/// (`kbd:0x65`) / Menu (`kbd:0x76`) for the Menu button.
pub const BUTTON_ALIAS_CODES: [(&str, &[&str]); 8] = [
    ("back", &["cc:0x0224", "kbd:0x29"]),
    ("menu", &["cc:0x0040", "kbd:0x65", "kbd:0x76"]),
    ("home", &["cc:0x0223", "kbd:0x4a"]),
    ("ok", &["kbd:0x28", "cc:0x0041"]),
    ("up", &["kbd:0x52", "cc:0x0042"]),
    ("down", &["kbd:0x51", "cc:0x0043"]),
    ("left", &["kbd:0x50", "cc:0x0044"]),
    ("right", &["kbd:0x4f", "cc:0x0045"]),
];

pub fn button_name(button_id: &str) -> &str {
    REMOTE_BUTTONS
        .iter()
        .find(|b| b.id == button_id)
        .map(|b| b.name)
        .unwrap_or(button_id)
}

pub fn resolve_action_alias(action_id: &str) -> &str {
    match action_id {
        "app_next" | "smart_app_switch" => "win_next",
        "app_prev" => "win_prev",
        "task_view" => "win_task_view",
        other => other,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapperOutput {
    ExecuteAction(String),
    LearnedButton {
        button_id: String,
        code: String,
        name: String,
    },
    KeyActivity {
        code: String,
        button_id: String,
        name: String,
    },
}

#[derive(Debug, Clone)]
struct PendingClick {
    deadline_ms: u64,
    action_id: String,
}

#[derive(Debug, Clone)]
struct PendingLong {
    deadline_ms: u64,
    action_id: String,
}

/// Deterministic single/double (260 ms), long-press (550 ms), and learning-mode state machine.
#[derive(Debug, Clone)]
pub struct KeyMapperEngine {
    pub ai_key_mapping_enabled: bool,
    pub button_actions: BTreeMap<String, String>,
    pub button_double_actions: BTreeMap<String, String>,
    pub button_long_actions: BTreeMap<String, String>,
    pub button_codes: BTreeMap<String, String>,
    learning_button_id: Option<String>,
    pending_clicks: HashMap<String, PendingClick>,
    pending_longs: HashMap<String, PendingLong>,
    held_by_chan: HashMap<String, String>,
    last_pressed_by_chan: HashMap<String, (String, u64)>,
    long_fired: HashSet<String>,
}

impl Default for KeyMapperEngine {
    fn default() -> Self {
        Self::new(
            true,
            default_button_actions(),
            default_button_double_actions(),
            default_button_long_actions(),
            default_button_codes(),
        )
    }
}

impl KeyMapperEngine {
    pub fn new(
        ai_key_mapping_enabled: bool,
        button_actions: BTreeMap<String, String>,
        button_double_actions: BTreeMap<String, String>,
        button_long_actions: BTreeMap<String, String>,
        button_codes: BTreeMap<String, String>,
    ) -> Self {
        let mut merged_codes = default_button_codes();
        for (k, v) in button_codes {
            merged_codes.insert(k, v);
        }
        Self {
            ai_key_mapping_enabled,
            button_actions,
            button_double_actions,
            button_long_actions,
            button_codes: merged_codes,
            learning_button_id: None,
            pending_clicks: HashMap::new(),
            pending_longs: HashMap::new(),
            held_by_chan: HashMap::new(),
            last_pressed_by_chan: HashMap::new(),
            long_fired: HashSet::new(),
        }
    }

    pub fn start_learn_button(&mut self, button_id: Option<String>) -> Option<&str> {
        self.learning_button_id = button_id.filter(|s| !s.is_empty());
        self.learning_button_id.as_deref()
    }

    pub fn learning_button_id(&self) -> Option<&str> {
        self.learning_button_id.as_deref()
    }

    fn is_button_held(&self, btn_id: &str) -> bool {
        self.pending_longs.contains_key(btn_id)
            || self.held_by_chan.values().any(|b| b == btn_id)
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        let c = self
            .pending_clicks
            .iter()
            .filter(|(btn_id, _)| !self.is_button_held(btn_id))
            .map(|(_, p)| p.deadline_ms);
        let l = self.pending_longs.values().map(|p| p.deadline_ms);
        c.chain(l).min()
    }

    pub fn format_raw_notify_code(handle: u16, payload: &[u8]) -> String {
        let mut hex = String::with_capacity(payload.len().min(4) * 2);
        for b in payload.iter().take(4) {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        format!("h{handle:04x}:{hex}")
    }

    pub fn on_key_report(&mut self, report8: &[u8], now_ms: u64) -> Vec<MapperOutput> {
        if report8.len() < 3 {
            return Vec::new();
        }
        let code = report8[2..].iter().copied().find(|&b| b != 0).unwrap_or(0);
        if code == 0x00 {
            self.on_channel_release("kbd", now_ms)
        } else {
            self.on_code(&format!("kbd:0x{code:02x}"), now_ms)
        }
    }

    pub fn on_consumer_report(&mut self, report6: &[u8], now_ms: u64) -> Vec<MapperOutput> {
        if report6.len() < 2 {
            return Vec::new();
        }
        let usage = u16::from_le_bytes([report6[0], report6[1]]);
        if usage == 0 {
            self.on_channel_release("cc", now_ms)
        } else {
            self.on_code(&format!("cc:0x{usage:04x}"), now_ms)
        }
    }

    pub fn on_raw_notify(
        &mut self,
        handle: u16,
        payload: &[u8],
        now_ms: u64,
    ) -> Vec<MapperOutput> {
        let code = Self::format_raw_notify_code(handle, payload);
        self.on_code(&code, now_ms)
    }

    fn find_button_for_code(&self, code_str: &str) -> String {
        if let Some((k, _)) = self
            .button_codes
            .iter()
            .find(|(_, v)| v.eq_ignore_ascii_case(code_str))
        {
            return k.clone();
        }
        for &(btn_id, aliases) in &BUTTON_ALIAS_CODES {
            if aliases.iter().any(|a| a.eq_ignore_ascii_case(code_str)) {
                let current_code = self.button_codes.get(btn_id).map(String::as_str);
                let still_default_family = match current_code {
                    None => true,
                    Some(cur) => aliases.iter().any(|a| a.eq_ignore_ascii_case(cur)),
                };
                if still_default_family {
                    return btn_id.to_owned();
                }
            }
        }
        String::new()
    }

    pub fn on_code(&mut self, code_str: &str, now_ms: u64) -> Vec<MapperOutput> {
        let mut outputs = Vec::new();

        if let Some(btn_id) = self.learning_button_id.as_ref().cloned() {
            if !code_str.eq_ignore_ascii_case("kbd:0x3e") {
                self.learning_button_id = None;
                self.button_codes
                    .insert(btn_id.clone(), code_str.to_owned());
                let bname = button_name(&btn_id).to_owned();
                let label = format!("{bname} (已绑定 {code_str})");
                outputs.push(MapperOutput::KeyActivity {
                    code: code_str.to_owned(),
                    button_id: btn_id.clone(),
                    name: label,
                });
                outputs.push(MapperOutput::LearnedButton {
                    button_id: btn_id,
                    code: code_str.to_owned(),
                    name: bname,
                });
                return outputs;
            }
        }

        let btn_id = self.find_button_for_code(code_str);

        let name = if btn_id.is_empty() {
            format!("按键 {code_str}")
        } else {
            button_name(&btn_id).to_owned()
        };

        outputs.push(MapperOutput::KeyActivity {
            code: code_str.to_owned(),
            button_id: btn_id.clone(),
            name,
        });

        if !self.ai_key_mapping_enabled || btn_id.is_empty() || btn_id == "voice" {
            return outputs;
        }

        let action_id = self
            .button_actions
            .get(&btn_id)
            .map(String::as_str)
            .unwrap_or("none")
            .to_owned();
        let long_action = self
            .button_long_actions
            .get(&btn_id)
            .map(String::as_str)
            .unwrap_or("none")
            .to_owned();
        let chan = code_str.split(':').next().unwrap_or("raw");

        // Deduplicate rapid identical press reports on the same HID channel when no release
        // occurred in between (e.g. duplicate ETW HCI/L2CAP events or HID key-repeat frames),
        // preventing false double-clicks or double-firing.
        if matches!(chan, "kbd" | "cc") {
            if let Some((prev_code, prev_ms)) = self.last_pressed_by_chan.get(chan) {
                if prev_code.eq_ignore_ascii_case(code_str)
                    && now_ms.saturating_sub(*prev_ms) < 80
                {
                    return outputs;
                }
            }
            self.last_pressed_by_chan
                .insert(chan.to_owned(), (code_str.to_owned(), now_ms));
        }

        if !long_action.is_empty() && long_action != "none" && matches!(chan, "kbd" | "cc") {
            if let Some(prev_btn) = self.held_by_chan.insert(chan.to_owned(), btn_id.clone()) {
                if prev_btn != btn_id {
                    self.pending_longs.remove(&prev_btn);
                    self.long_fired.remove(&prev_btn);
                }
            }
            self.long_fired.remove(&btn_id);
            self.pending_longs.insert(
                btn_id,
                PendingLong {
                    deadline_ms: now_ms.saturating_add(LONG_PRESS_THRESHOLD_MS),
                    action_id: long_action,
                },
            );
            return outputs;
        }

        if matches!(chan, "kbd" | "cc") {
            if let Some(prev_btn) = self.held_by_chan.get(chan).cloned() {
                if prev_btn != btn_id {
                    self.held_by_chan.remove(chan);
                    self.pending_longs.remove(&prev_btn);
                    self.long_fired.remove(&prev_btn);
                }
            }
        }

        self.dispatch_tap_or_double(&btn_id, &action_id, now_ms, &mut outputs);
        outputs
    }

    pub fn on_channel_release(&mut self, chan: &str, now_ms: u64) -> Vec<MapperOutput> {
        let mut outputs = Vec::new();
        self.last_pressed_by_chan.remove(chan);
        let Some(btn_id) = self.held_by_chan.remove(chan) else {
            return outputs;
        };
        self.pending_longs.remove(&btn_id);
        if self.long_fired.remove(&btn_id) {
            return outputs;
        }
        let action_id = self
            .button_actions
            .get(&btn_id)
            .map(String::as_str)
            .unwrap_or("none")
            .to_owned();
        self.dispatch_tap_or_double(&btn_id, &action_id, now_ms, &mut outputs);
        outputs
    }

    pub fn tick(&mut self, now_ms: u64) -> Vec<MapperOutput> {
        let mut outputs = Vec::new();

        let expired_longs: Vec<String> = self
            .pending_longs
            .iter()
            .filter(|(_, p)| now_ms >= p.deadline_ms)
            .map(|(k, _)| k.clone())
            .collect();
        for btn_id in expired_longs {
            if let Some(pending) = self.pending_longs.remove(&btn_id) {
                self.pending_clicks.remove(&btn_id);
                self.long_fired.insert(btn_id);
                if !pending.action_id.is_empty() && pending.action_id != "none" {
                    outputs.push(MapperOutput::ExecuteAction(
                        resolve_action_alias(&pending.action_id).to_owned(),
                    ));
                }
            }
        }

        let expired_clicks: Vec<String> = self
            .pending_clicks
            .iter()
            .filter(|(btn_id, p)| now_ms >= p.deadline_ms && !self.is_button_held(btn_id))
            .map(|(k, _)| k.clone())
            .collect();
        for btn_id in expired_clicks {
            if let Some(pending) = self.pending_clicks.remove(&btn_id) {
                if !pending.action_id.is_empty() && pending.action_id != "none" {
                    outputs.push(MapperOutput::ExecuteAction(
                        resolve_action_alias(&pending.action_id).to_owned(),
                    ));
                }
            }
        }

        outputs
    }

    fn dispatch_tap_or_double(
        &mut self,
        btn_id: &str,
        action_id: &str,
        now_ms: u64,
        outputs: &mut Vec<MapperOutput>,
    ) {
        let double_action = self
            .button_double_actions
            .get(btn_id)
            .map(String::as_str)
            .unwrap_or("none")
            .to_owned();

        if !double_action.is_empty() && double_action != "none" {
            if self.pending_clicks.remove(btn_id).is_some() {
                outputs.push(MapperOutput::ExecuteAction(
                    resolve_action_alias(&double_action).to_owned(),
                ));
            } else {
                self.pending_clicks.insert(
                    btn_id.to_owned(),
                    PendingClick {
                        deadline_ms: now_ms.saturating_add(DOUBLE_CLICK_WINDOW_MS),
                        action_id: action_id.to_owned(),
                    },
                );
            }
            return;
        }

        if !action_id.is_empty() && action_id != "none" {
            outputs.push(MapperOutput::ExecuteAction(
                resolve_action_alias(action_id).to_owned(),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_and_buttons_completeness() {
        assert_eq!(REMOTE_BUTTONS.len(), 14);
        assert_eq!(ACTION_CATALOG.len(), 38);
        for required in [
            "screenshot_region",
            "screenshot_ocr",
            "screenshot_translate",
            "pin_capture",
            "screenshot_repeat_last",
            "screenshot_delayed",
            "screenshot_scroll",
            "pin_clipboard",
            "selection_translate",
            "record_gif",
        ] {
            assert!(
                ACTION_CATALOG.iter().any(|a| a.id == required),
                "missing suite action {required}"
            );
        }
    }

    #[test]
    fn single_double_and_long_press_state_machine() {
        let mut engine = KeyMapperEngine::default();
        // side_red = kbd:0x40 -> single=undo, double=qq_screenshot, long=clear_input
        let press1 = engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 100);
        assert!(press1
            .iter()
            .any(|o| matches!(o, MapperOutput::KeyActivity { button_id, .. } if button_id == "side_red")));
        assert!(!press1
            .iter()
            .any(|o| matches!(o, MapperOutput::ExecuteAction(_))));

        // Release quickly at 150ms -> schedules single click at 150 + 260 = 410ms
        let rel1 = engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 150);
        assert!(rel1.is_empty());
        assert_eq!(engine.next_deadline_ms(), Some(410));

        // Wait past 410ms -> single click fires
        let fired_single = engine.tick(415);
        assert_eq!(
            fired_single,
            vec![MapperOutput::ExecuteAction("undo".to_owned())]
        );

        // Double click test: press/release at 1000/1040, press/release at 1120/1160
        engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 1000);
        engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 1040);
        engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 1120);
        let fired_double = engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 1160);
        assert_eq!(
            fired_double,
            vec![MapperOutput::ExecuteAction("qq_screenshot".to_owned())]
        );
        assert!(engine.tick(1500).is_empty());

        // Long press test: press at 2000, hold past 2550, release at 2600 -> suppresses single/double
        engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 2000);
        let fired_long = engine.tick(2560);
        assert_eq!(
            fired_long,
            vec![MapperOutput::ExecuteAction("clear_input".to_owned())]
        );
        let rel_after_long = engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 2600);
        assert!(rel_after_long.is_empty());
        assert!(engine.tick(3000).is_empty());
    }

    #[test]
    fn learn_button_ignores_voice_key_and_updates_mapping() {
        let mut engine = KeyMapperEngine::default();
        engine.start_learn_button(Some("power".to_owned()));
        let ignored = engine.on_key_report(&[0, 0, 0x3E, 0, 0, 0, 0, 0], 100);
        assert!(!ignored
            .iter()
            .any(|o| matches!(o, MapperOutput::LearnedButton { .. })));
        assert_eq!(engine.learning_button_id(), Some("power"));

        let learned = engine.on_consumer_report(&[0x30, 0x00, 0, 0, 0, 0], 200);
        assert!(learned.iter().any(|o| matches!(
            o,
            MapperOutput::LearnedButton { button_id, code, .. }
            if button_id == "power" && code == "cc:0x0030"
        )));
        assert_eq!(engine.learning_button_id(), None);
    }

    #[test]
    fn superseded_long_press_on_same_channel_and_long_after_click() {
        let mut engine = KeyMapperEngine::default();
        // Press side_red (kbd:0x40, long=clear_input) at t=100, then without releasing press side_white (kbd:0x3f, long=toggle_always_on_top) at t=200
        engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 100);
        engine.on_key_report(&[0, 0, 0x3F, 0, 0, 0, 0, 0], 200);
        // At t=660 (> 100+550, < 200+550), side_red must NOT fire because it was superseded
        assert!(engine.tick(660).is_empty());
        // At t=760 (>= 200+550), side_white long action fires
        assert_eq!(
            engine.tick(760),
            vec![MapperOutput::ExecuteAction("toggle_always_on_top".to_owned())]
        );
        // Release cleans up
        assert!(engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 800).is_empty());

        // Now tap side_red once (t=1000..1040 -> pending click at 1300), then press and HOLD past long threshold (t=1100..1700)
        engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 1000);
        engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 1040);
        engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 1100);
        // Tick at t=1350: held, so single click must not expire
        assert!(engine.tick(1350).is_empty());
        // Tick at t=1660: long press fires and cancels pending click
        assert_eq!(
            engine.tick(1660),
            vec![MapperOutput::ExecuteAction("clear_input".to_owned())]
        );
        // Release at t=1700 and subsequent tick must not fire stale single click
        assert!(engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 1700).is_empty());
        assert!(engine.tick(2000).is_empty());
    }

    #[test]
    fn hardware_code_aliases_match_back_kbd_0x29_and_respect_explicit_override() {
        let mut engine = KeyMapperEngine::default();
        engine
            .button_actions
            .insert("back".to_owned(), "screenshot_region".to_owned());
        // Default button_codes["back"] is "cc:0x0224", but physical HBG RC sends kbd:0x29 (HID Esc)
        let outs_kbd = engine.on_key_report(&[0, 0, 0x29, 0, 0, 0, 0, 0], 100);
        assert!(outs_kbd.iter().any(|o| matches!(
            o,
            MapperOutput::KeyActivity { button_id, .. } if button_id == "back"
        )));
        assert!(outs_kbd.iter().any(|o| matches!(
            o,
            MapperOutput::ExecuteAction(act) if act == "screenshot_region"
        )));

        // Consumer Control AC Back (cc:0x0224) also still works
        let outs_cc = engine.on_consumer_report(&[0x24, 0x02, 0, 0, 0, 0], 200);
        assert!(outs_cc.iter().any(|o| matches!(
            o,
            MapperOutput::ExecuteAction(act) if act == "screenshot_region"
        )));

        // Menu alias kbd:0x65 works out of the box
        let outs_menu = engine.on_key_report(&[0, 0, 0x65, 0, 0, 0, 0, 0], 300);
        assert!(outs_menu.iter().any(|o| matches!(
            o,
            MapperOutput::ExecuteAction(act) if act == "paste"
        )));

        // Explicit user-learned override takes precedence over alias
        engine
            .button_codes
            .insert("menu".to_owned(), "kbd:0x29".to_owned());
        let outs_override = engine.on_key_report(&[0, 0, 0x29, 0, 0, 0, 0, 0], 400);
        assert!(outs_override.iter().any(|o| matches!(
            o,
            MapperOutput::KeyActivity { button_id, .. } if button_id == "menu"
        )));
        assert!(outs_override.iter().any(|o| matches!(
            o,
            MapperOutput::ExecuteAction(act) if act == "paste"
        )));
    }

    #[test]
    fn duplicate_press_without_release_does_not_falsely_double_click() {
        let mut engine = KeyMapperEngine::default();
        // side_red has single=undo, double=qq_screenshot; disable long press
        engine
            .button_long_actions
            .insert("side_red".to_owned(), "none".to_owned());

        // Duplicate ETW press frames 5ms apart without release
        let p1 = engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 100);
        let p2 = engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 105);
        assert!(!p1.iter().any(|o| matches!(o, MapperOutput::ExecuteAction(_))));
        assert!(!p2.iter().any(|o| matches!(o, MapperOutput::ExecuteAction(_))));

        // Release and wait for single-click window -> must fire single ("undo"), NOT double ("qq_screenshot")
        engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 140);
        let fired = engine.tick(410);
        assert_eq!(fired, vec![MapperOutput::ExecuteAction("undo".to_owned())]);

        // Genuine double click WITH intervening release still works
        engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 1000);
        engine.on_key_report(&[0, 0, 0x00, 0, 0, 0, 0, 0], 1020);
        let dbl = engine.on_key_report(&[0, 0, 0x40, 0, 0, 0, 0, 0], 1050);
        assert!(dbl.iter().any(|o| matches!(
            o,
            MapperOutput::ExecuteAction(act) if act == "qq_screenshot"
        )));
    }
}
