use std::collections::HashMap;

use core_proto::key_mapper::{
    ACTION_CATALOG, REMOTE_BUTTONS, default_button_actions, default_button_double_actions,
    default_button_long_actions,
};
use eframe::egui::{self, Color32, CornerRadius, Pos2, RichText, Sense, Stroke, Vec2};

use crate::ui::UiState;
use crate::ui::remote_svg::draw_dangbei_remote;
use crate::ui::theme::{
    ACCENT_CYAN, ACCENT_SOFT, BG_CARD, BG_ELEVATED, BORDER_SUBTLE, M3_ON_PRIMARY_CONTAINER,
    M3_PRIMARY_CONTAINER, STATUS_OK, STATUS_OK_BG, STATUS_WARN, STATUS_WARN_BG, TEXT_MUTED,
    TEXT_PRIMARY, card_frame, m3_filled_card, pill_badge, primary_button, tonal_button,
};

const LEFT_KEYS: [&str; 7] = ["power", "up", "left", "down", "back", "home", "vol_down"];
const RIGHT_KEYS: [&str; 7] = ["voice", "ok", "right", "menu", "vol_up", "side_red", "side_white"];

fn short_btn_name(id: &str) -> &'static str {
    match id {
        "power" => "电源",
        "voice" => "语音",
        "up" => "方向上",
        "down" => "方向下",
        "left" => "方向左",
        "right" => "方向右",
        "ok" => "OK 确定",
        "back" => "返回",
        "home" => "主页",
        "menu" => "菜单",
        "vol_up" => "音量 +",
        "vol_down" => "音量 -",
        "side_red" => "侧边红键",
        "side_white" => "侧边白键",
        _ => "按键",
    }
}

fn short_action_label(id: &str) -> &str {
    match id {
        "" | "none" => "未设置",
        "voice_ptt" => "按住说话",
        "send" => "发送",
        "pgup" => "上翻页",
        "pgdn" => "下翻页",
        "scroll_up" => "向上滚",
        "scroll_down" => "向下滚",
        "win_next" => "下个窗口",
        "win_prev" => "上个窗口",
        "win_task_view" => "任务视图",
        "blackout_toggle" => "全屏黑屏",
        "screen_toggle" => "息屏切换",
        "undo" => "撤销重说",
        "qq_screenshot" => "QQ截图",
        "screenshot" => "系统截图",
        "screenshot_region" => "区域截图",
        "screenshot_ocr" => "截图OCR",
        "screenshot_translate" => "截图翻译",
        "pin_capture" => "置顶贴图",
        "wetype_phrases" => "微信常用词",
        "wetype_clipboard" => "微信剪贴板",
        "win_clipboard" => "剪贴板",
        "toggle_auto_send" => "自动发送",
        "clear_input" => "清空重说",
        "switch_ime" => "切输入法",
        "toggle_always_on_top" => "窗口置顶",
        "system_mute" => "全局静音",
        "esc" => "返回Esc",
        "copy" => "复制",
        "paste" => "粘贴",
        "new_chat" => "新对话",
        "show_desktop" => "显示桌面",
        "media_play_pause" => "播放暂停",
        other => other.strip_prefix("custom:").unwrap_or(other),
    }
}

fn action_label(id: &str) -> &str {
    ACTION_CATALOG
        .iter()
        .find(|a| a.id == id)
        .map(|a| a.label)
        .unwrap_or(id)
}

fn draw_key_card(
    ui: &mut egui::Ui,
    state: &UiState,
    btn_id: &'static str,
    is_left: bool,
    col_width: f32,
) -> (bool, bool, Pos2) {
    let selected = state.selected_button_id == btn_id;
    let border_col = if selected { ACCENT_CYAN } else { BORDER_SUBTLE };
    let bg_col = if selected { ACCENT_SOFT } else { BG_CARD };

    let resp = egui::Frame::NONE
        .fill(bg_col)
        .stroke(Stroke::new(if selected { 1.6 } else { 1.0 }, border_col))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_min_width((col_width - 22.0).max(200.0));
            let inner_w = (col_width - 22.0).max(200.0);
            let name_w = 56.0_f32;
            let slots_total_w = (inner_w - name_w - 8.0).max(150.0);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let name_color = match btn_id {
                    "side_red" => Color32::from_rgb(220, 38, 38),
                    "voice" => ACCENT_CYAN,
                    _ => TEXT_PRIMARY,
                };
                ui.allocate_ui_with_layout(
                    Vec2::new(name_w, 36.0),
                    egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                    |ui| {
                        ui.label(
                            RichText::new(short_btn_name(btn_id))
                                .size(12.2)
                                .strong()
                                .color(name_color),
                        );
                    },
                );

                if btn_id == "voice" {
                    egui::Frame::NONE
                        .fill(STATUS_OK_BG)
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(egui::Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.set_min_width((slots_total_w - 16.0).max(120.0));
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("按住说话 · 40ms 实时语音流")
                                        .size(11.5)
                                        .strong()
                                        .color(STATUS_OK),
                                );
                            });
                        });
                } else {
                    let sv = state
                        .config
                        .button_actions
                        .get(btn_id)
                        .map(String::as_str)
                        .unwrap_or("none");
                    let dv = state
                        .config
                        .button_double_actions
                        .get(btn_id)
                        .map(String::as_str)
                        .unwrap_or("none");
                    let lv = state
                        .config
                        .button_long_actions
                        .get(btn_id)
                        .map(String::as_str)
                        .unwrap_or("none");

                    let slot_w = ((slots_total_w - 8.0) / 3.0).max(52.0);
                    for (gesture_lbl, val) in [("单击", sv), ("双击", dv), ("长按", lv)] {
                        let is_set = !val.is_empty() && val != "none";
                        ui.allocate_ui_with_layout(
                            Vec2::new(slot_w, 36.0),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(gesture_lbl)
                                        .size(10.0)
                                        .color(TEXT_MUTED),
                                );
                                let (pill_bg, val_col) = if is_set {
                                    (M3_PRIMARY_CONTAINER, M3_ON_PRIMARY_CONTAINER)
                                } else {
                                    (Color32::TRANSPARENT, Color32::from_rgb(148, 163, 184))
                                };
                                egui::Frame::NONE
                                    .fill(pill_bg)
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(egui::Margin::symmetric(4, 2))
                                    .show(ui, |ui| {
                                        ui.set_min_width((slot_w - 10.0).max(40.0));
                                        ui.vertical_centered(|ui| {
                                            ui.label(
                                                RichText::new(short_action_label(val))
                                                    .size(11.0)
                                                    .strong()
                                                    .color(val_col),
                                            );
                                        });
                                    });
                            },
                        );
                    }
                }
            });
        })
        .response;

    let interact = ui.interact(resp.rect, ui.make_persistent_id(("kcard", btn_id)), Sense::click());
    let anchor = if is_left {
        Pos2::new(resp.rect.right(), resp.rect.center().y)
    } else {
        Pos2::new(resp.rect.left(), resp.rect.center().y)
    };
    (interact.clicked(), interact.hovered() || resp.hovered(), anchor)
}

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    // 1. M3 Filled Top Toolbar Card
    m3_filled_card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("当贝遥控器全按键映射")
                    .size(15.5)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(10.0);

            let mut swallow_f5 = state.config.swallow_f5;
            if ui.checkbox(&mut swallow_f5, "拦截语音键 F5 防刷新").changed() {
                state.config.swallow_f5 = swallow_f5;
                state.send_config_patch(serde_json::json!({ "swallow_f5": swallow_f5 }));
            }

            let mut ai_enabled = state.config.ai_key_mapping_enabled;
            if ui
                .checkbox(&mut ai_enabled, "启用全按键智能映射（屏蔽主页键/F6/F7 误触）")
                .changed()
            {
                state.config.ai_key_mapping_enabled = ai_enabled;
                state.send_config_patch(serde_json::json!({
                    "ai_key_mapping_enabled": ai_enabled
                }));
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(tonal_button("恢复 AI 编程默认预设")).clicked() {
                    let single = default_button_actions();
                    let dbl = default_button_double_actions();
                    let lng = default_button_long_actions();
                    state.config.button_actions = single.clone();
                    state.config.button_double_actions = dbl.clone();
                    state.config.button_long_actions = lng.clone();
                    state.send_config_patch(serde_json::json!({
                        "button_actions": single,
                        "button_double_actions": dbl,
                        "button_long_actions": lng,
                    }));
                }
            });
        });
    });

    ui.add_space(12.0);

    // 2. Original 3-Column Visual Remote Studio Board (Left 7 Cards | Center White Remote | Right 7 Cards + Bezier Lines)
    card_frame().show(ui, |ui| {
        let total_w = ui.available_width().max(760.0);
        ui.set_min_width(total_w);

        let center_w = 216.0_f32;
        let gap_w = 48.0_f32;
        let side_col_w = ((total_w - center_w - gap_w * 2.0) / 2.0).max(240.0);

        let mut card_anchors: HashMap<&'static str, (Pos2, bool)> = HashMap::with_capacity(14);
        let mut clicked_id: Option<String> = None;
        let mut hovered_card_id: Option<&'static str> = None;
        let mut remote_out = None;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            // Left Column: 7 Key Cards
            ui.allocate_ui_with_layout(
                Vec2::new(side_col_w, 476.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for &bid in &LEFT_KEYS {
                        let (clk, hov, anchor) = draw_key_card(ui, state, bid, true, side_col_w);
                        card_anchors.insert(bid, (anchor, true));
                        if clk {
                            clicked_id = Some(bid.to_owned());
                        }
                        if hov {
                            hovered_card_id = Some(bid);
                        }
                    }
                },
            );

            ui.add_space(gap_w);

            // Center Column: 1:1 White Dangbei Remote
            ui.allocate_ui_with_layout(
                Vec2::new(center_w, 476.0),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    let out = draw_dangbei_remote(
                        ui,
                        &state.selected_button_id,
                        hovered_card_id,
                        state.status.learning_button.as_deref(),
                    );
                    if let Some(c) = out.clicked.clone() {
                        clicked_id = Some(c);
                    }
                    remote_out = Some(out);
                },
            );

            ui.add_space(gap_w);

            // Right Column: 7 Key Cards
            ui.allocate_ui_with_layout(
                Vec2::new(side_col_w, 476.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for &bid in &RIGHT_KEYS {
                        let (clk, hov, anchor) = draw_key_card(ui, state, bid, false, side_col_w);
                        card_anchors.insert(bid, (anchor, false));
                        if clk {
                            clicked_id = Some(bid.to_owned());
                        }
                        if hov {
                            hovered_card_id = Some(bid);
                        }
                    }
                },
            );
        });

        // Paint Cubic Bezier Leader Lines connecting each key card to its physical remote button
        if let Some(out) = remote_out {
            let active_id = hovered_card_id
                .or(out.hovered.as_deref())
                .unwrap_or(state.selected_button_id.as_str());
            let painter = ui.painter();

            // Passive lines first
            for (&bid, &(p1, is_left)) in &card_anchors {
                if bid == active_id {
                    continue;
                }
                if let Some(&p2) = out.anchors.get(bid) {
                    let dx = (p2.x - p1.x).abs() * 0.55;
                    let c1 = Pos2::new(if is_left { p1.x + dx } else { p1.x - dx }, p1.y);
                    let c2 = Pos2::new(if is_left { p2.x - dx * 0.45 } else { p2.x + dx * 0.45 }, p2.y);
                    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                        [p1, c1, c2, p2],
                        false,
                        Color32::TRANSPARENT,
                        Stroke::new(1.1, Color32::from_rgba_unmultiplied(148, 163, 184, 115)),
                    ));
                }
            }

            // Active highlighted line on top
            if let (Some(&(p1, is_left)), Some(&p2)) =
                (card_anchors.get(active_id), out.anchors.get(active_id))
            {
                let dx = (p2.x - p1.x).abs() * 0.55;
                let c1 = Pos2::new(if is_left { p1.x + dx } else { p1.x - dx }, p1.y);
                let c2 = Pos2::new(if is_left { p2.x - dx * 0.45 } else { p2.x + dx * 0.45 }, p2.y);
                painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                    [p1, c1, c2, p2],
                    false,
                    Color32::TRANSPARENT,
                    Stroke::new(2.2, ACCENT_CYAN),
                ));
                painter.circle_filled(p1, 3.2, ACCENT_CYAN);
                painter.circle_filled(p2, 4.0, ACCENT_CYAN);
            }
        }

        if let Some(new_sel) = clicked_id {
            state.selected_button_id = new_sel;
        }
    });

    ui.add_space(12.0);

    // 3. Bottom Selected Button Config Editor Card (full width, clean horizontal layout)
    let btn_id = state.selected_button_id.clone();
    let btn_def = REMOTE_BUTTONS
        .iter()
        .find(|b| b.id == btn_id)
        .unwrap_or(&REMOTE_BUTTONS[12]);

    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("当前编辑：{}", btn_def.name))
                    .size(15.5)
                    .strong()
                    .color(ACCENT_CYAN),
            );
            let code = state
                .config
                .button_codes
                .get(btn_def.id)
                .map(String::as_str)
                .unwrap_or(btn_def.default_code);
            pill_badge(ui, &format!("硬件码：{code}"), TEXT_MUTED, BG_ELEVATED);

            if !btn_def.locked {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let is_learning = state.status.learning_button.as_deref() == Some(btn_def.id);
                    if is_learning {
                        if ui.button("取消校准").clicked() {
                            state.send_learn_button(None);
                        }
                        pill_badge(ui, "请按实体遥控器按键...", STATUS_WARN, STATUS_WARN_BG);
                    } else if ui.button("学习 / 校准该键硬件码").clicked() {
                        state.send_learn_button(Some(btn_def.id.to_owned()));
                    }
                });
            }
        });
        ui.label(RichText::new(btn_def.desc).color(TEXT_MUTED).size(12.0));

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        if btn_def.locked {
            pill_badge(
                ui,
                "语音主键已锁定为「按住说话 / 40ms 实时语音推流」，请在「语音输入」页切换输入法预设。",
                STATUS_WARN,
                STATUS_WARN_BG,
            );
        } else {
            ui.horizontal_wrapped(|ui| {
                let cur_single = state
                    .config
                    .button_actions
                    .get(btn_def.id)
                    .cloned()
                    .unwrap_or_else(|| "none".to_owned());
                if let Some(next) = action_selector(ui, "单击", "single_act", &cur_single) {
                    state
                        .config
                        .button_actions
                        .insert(btn_def.id.to_owned(), next.clone());
                    state.send_config_patch(serde_json::json!({
                        "button_actions": { btn_def.id: next }
                    }));
                }

                ui.add_space(8.0);
                let cur_double = state
                    .config
                    .button_double_actions
                    .get(btn_def.id)
                    .cloned()
                    .unwrap_or_else(|| "none".to_owned());
                if let Some(next) = action_selector(ui, "双击 (260ms)", "double_act", &cur_double) {
                    state
                        .config
                        .button_double_actions
                        .insert(btn_def.id.to_owned(), next.clone());
                    state.send_config_patch(serde_json::json!({
                        "button_double_actions": { btn_def.id: next }
                    }));
                }

                ui.add_space(8.0);
                let cur_long = state
                    .config
                    .button_long_actions
                    .get(btn_def.id)
                    .cloned()
                    .unwrap_or_else(|| "none".to_owned());
                if let Some(next) = action_selector(ui, "长按 (550ms)", "long_act", &cur_long) {
                    state
                        .config
                        .button_long_actions
                        .insert(btn_def.id.to_owned(), next.clone());
                    state.send_config_patch(serde_json::json!({
                        "button_long_actions": { btn_def.id: next }
                    }));
                }
            });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("快捷绑定为套件功能：").color(TEXT_MUTED).size(12.5));
                if ui.add(primary_button("区域截图")).clicked() {
                    set_single_action(state, btn_def.id, "screenshot_region");
                }
                if ui.button("截图 OCR").clicked() {
                    set_single_action(state, btn_def.id, "screenshot_ocr");
                }
                if ui.button("截图翻译").clicked() {
                    set_single_action(state, btn_def.id, "screenshot_translate");
                }
                if ui.button("置顶贴图").clicked() {
                    set_single_action(state, btn_def.id, "pin_capture");
                }
            });
        }
    });
}

fn set_single_action(state: &mut UiState, btn_id: &str, action: &str) {
    state
        .config
        .button_actions
        .insert(btn_id.to_owned(), action.to_owned());
    state.send_config_patch(serde_json::json!({
        "button_actions": { btn_id: action }
    }));
}

fn action_selector(
    ui: &mut egui::Ui,
    title: &str,
    salt: &str,
    current: &str,
) -> Option<String> {
    let mut selected = current.to_owned();
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{title}：")).color(TEXT_PRIMARY).size(13.0));
        egui::ComboBox::from_id_salt(salt)
            .width(210.0)
            .selected_text(action_label(&selected))
            .show_ui(ui, |ui| {
                let mut last_group = "";
                for def in ACTION_CATALOG {
                    if def.group != last_group {
                        if !last_group.is_empty() {
                            ui.separator();
                        }
                        ui.label(RichText::new(def.group).color(TEXT_MUTED).small());
                        last_group = def.group;
                    }
                    if ui
                        .selectable_value(&mut selected, def.id.to_owned(), def.label)
                        .changed()
                    {
                        changed = true;
                    }
                }
            });
    });

    if changed { Some(selected) } else { None }
}
