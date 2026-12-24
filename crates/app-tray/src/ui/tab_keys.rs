use std::collections::HashMap;

use core_proto::key_mapper::{
    ACTION_CATALOG, REMOTE_BUTTONS, default_button_actions, default_button_double_actions,
    default_button_long_actions,
};
use eframe::egui::{self, Color32, CornerRadius, Pos2, RichText, Stroke, Vec2};

use crate::ui::UiState;
use crate::ui::remote_svg::draw_dangbei_remote;
use crate::ui::theme::{
    ACCENT_CYAN, BG_CARD, BG_ELEVATED, BORDER_SUBTLE, M3_HERO_BG, M3_ON_PRIMARY_CONTAINER,
    M3_PRIMARY, M3_PRIMARY_CONTAINER, M3_SURFACE_LOWEST, SECTION_GAP, STATUS_OK, STATUS_OK_BG,
    STATUS_WARN, STATUS_WARN_BG, TEXT_MUTED, TEXT_PRIMARY, card_frame, compact_tonal_button,
    m3_filled_card, outlined_button, page_header_banner, pill_badge, primary_button, tonal_button,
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
        "screenshot_repeat_last" => "重复截图",
        "screenshot_delayed" => "延时截图",
        "screenshot_scroll" => "滚动长图",
        "pin_clipboard" => "贴剪贴板",
        "selection_translate" => "划词翻译",
        "record_gif" => "录GIF",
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
) -> (bool, Option<&'static str>, bool, Pos2) {
    let selected = state.selected_button_id == btn_id;
    let border_col = if selected { M3_PRIMARY } else { BORDER_SUBTLE };
    let bg_col = if selected { M3_HERO_BG } else { BG_CARD };
    let mut clicked_gesture: Option<&'static str> = None;
    let mut name_clicked = false;

    let resp = egui::Frame::NONE
        .fill(bg_col)
        .stroke(Stroke::new(if selected { 1.6 } else { 1.0 }, border_col))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            let inner_w = (col_width - 18.0).max(200.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            let name_w = 50.0_f32;
            let row_h = 44.0_f32;
            let slots_total_w = (inner_w - name_w - 6.0).max(150.0);

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().button_padding = Vec2::new(4.0, 2.0);
                let name_color = match btn_id {
                    "side_red" => Color32::from_rgb(200, 36, 36),
                    "voice" => ACCENT_CYAN,
                    _ => TEXT_PRIMARY,
                };
                let name_resp = ui
                    .allocate_ui_with_layout(
                        Vec2::new(name_w, row_h),
                        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                        |ui| {
                            ui.add(
                                egui::Button::new(
                                    RichText::new(short_btn_name(btn_id))
                                        .size(11.6)
                                        .strong()
                                        .color(name_color),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .wrap_mode(egui::TextWrapMode::Extend),
                            )
                        },
                    )
                    .inner;
                if name_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    name_clicked = true;
                }

                if btn_id == "voice" {
                    ui.allocate_ui_with_layout(
                        Vec2::new(slots_total_w, row_h),
                        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                        |ui| {
                            egui::Frame::NONE
                                .fill(STATUS_OK_BG)
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.set_min_width((slots_total_w - 16.0).max(120.0));
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new("按住说话 · 40ms 实时语音流")
                                                .size(11.3)
                                                .strong()
                                                .color(STATUS_OK),
                                        );
                                    });
                                });
                        },
                    );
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

                    let slot_w = ((slots_total_w - 8.0) / 3.0).max(56.0);
                    for (gesture_key, gesture_lbl, val) in [
                        ("single", "单击", sv),
                        ("double", "双击", dv),
                        ("long", "长按", lv),
                    ] {
                        let is_set = !val.is_empty() && val != "none";
                        ui.allocate_ui_with_layout(
                            Vec2::new(slot_w, row_h),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.label(
                                    RichText::new(gesture_lbl)
                                        .size(10.0)
                                        .color(TEXT_MUTED),
                                );
                                let (pill_bg, pill_stroke, val_col) = if is_set && selected {
                                    (M3_PRIMARY, Stroke::NONE, Color32::WHITE)
                                } else if is_set {
                                    (
                                        M3_PRIMARY_CONTAINER,
                                        Stroke::NONE,
                                        M3_ON_PRIMARY_CONTAINER,
                                    )
                                } else if selected {
                                    (
                                        M3_SURFACE_LOWEST,
                                        Stroke::new(1.0, BORDER_SUBTLE),
                                        Color32::from_rgb(100, 112, 128),
                                    )
                                } else {
                                    (
                                        BG_ELEVATED,
                                        Stroke::NONE,
                                        Color32::from_rgb(112, 122, 138),
                                    )
                                };
                                let btn = egui::Button::new(
                                    RichText::new(short_action_label(val))
                                        .size(10.6)
                                        .strong()
                                        .color(val_col),
                                )
                                .fill(pill_bg)
                                .stroke(pill_stroke)
                                .corner_radius(CornerRadius::same(8))
                                .wrap_mode(egui::TextWrapMode::Truncate)
                                .min_size(Vec2::new((slot_w - 2.0).max(52.0), 21.0));
                                if ui
                                    .add(btn)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(format!(
                                        "点击设置「{}」的{}动作（当前：{}）",
                                        short_btn_name(btn_id),
                                        gesture_lbl,
                                        action_label(val)
                                    ))
                                    .clicked()
                                {
                                    clicked_gesture = Some(gesture_key);
                                }
                            },
                        );
                    }
                }
            });
        })
        .response;

    let anchor = if is_left {
        Pos2::new(resp.rect.right(), resp.rect.center().y)
    } else {
        Pos2::new(resp.rect.left(), resp.rect.center().y)
    };
    (name_clicked || clicked_gesture.is_some(), clicked_gesture, resp.hovered(), anchor)
}

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    // 1. Unified M3 Page Header Banner
    let subtitle = if state.status.last_activity.is_empty() {
        "点击任意按键卡片的「单击 / 双击 / 长按」胶囊即可一键改绑，支持 HBG RC 硬件码自动兼容与校准。"
            .to_owned()
    } else {
        format!(
            "最近按键活动：{}  ·  点击卡片胶囊即可改绑单击 / 双击 / 长按动作",
            state.status.last_activity
        )
    };
    let badge = if state.config.ai_key_mapping_enabled {
        Some(("映射已启用", STATUS_OK, STATUS_OK_BG))
    } else {
        Some(("映射已暂停", STATUS_WARN, STATUS_WARN_BG))
    };
    let mut reset_defaults = false;
    page_header_banner(ui, "遥控器按键映射", &subtitle, badge, |ui| {
        if ui.add(tonal_button("恢复默认预设")).clicked() {
            reset_defaults = true;
        }
    });

    if reset_defaults {
        let single = default_button_actions();
        let mut dbl = default_button_double_actions();
        let mut lng = default_button_long_actions();
        // Explicitly set non-preset buttons to "none" so merge_json_objects clears stale bindings.
        for b in &REMOTE_BUTTONS {
            if !b.locked {
                dbl.entry(b.id.to_owned())
                    .or_insert_with(|| "none".to_owned());
                lng.entry(b.id.to_owned())
                    .or_insert_with(|| "none".to_owned());
            }
        }
        state.config.button_actions = single.clone();
        state.config.button_double_actions = dbl.clone();
        state.config.button_long_actions = lng.clone();
        state.send_config_patch(serde_json::json!({
            "button_actions": single,
            "button_double_actions": dbl,
            "button_long_actions": lng,
        }));
    }

    ui.add_space(SECTION_GAP);

    // 2. M3 Filled Options Bar
    m3_filled_card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            let mut swallow_f5 = state.config.swallow_f5;
            if ui.checkbox(&mut swallow_f5, "拦截语音键 F5 防误刷新").changed() {
                state.config.swallow_f5 = swallow_f5;
                state.send_config_patch(serde_json::json!({ "swallow_f5": swallow_f5 }));
            }

            ui.add_space(12.0);

            let mut ai_enabled = state.config.ai_key_mapping_enabled;
            if ui
                .checkbox(&mut ai_enabled, "启用全按键智能映射（屏蔽主页键 / 返回键 / F6 / F7 误触）")
                .changed()
            {
                state.config.ai_key_mapping_enabled = ai_enabled;
                state.send_config_patch(serde_json::json!({
                    "ai_key_mapping_enabled": ai_enabled
                }));
            }
        });
    });

    ui.add_space(SECTION_GAP);

    // 3. Original 3-Column Visual Remote Studio Board (Left 7 Cards | Center White Remote | Right 7 Cards + Bezier Lines)
    card_frame().show(ui, |ui| {
        let total_w = ui.available_width().max(720.0);
        ui.set_min_width(total_w);

        let center_w = 186.0_f32;
        let gap_w = 24.0_f32;
        let side_col_w = ((total_w - center_w - gap_w * 2.0) / 2.0).max(230.0);

        let mut card_anchors: HashMap<&'static str, (Pos2, bool)> = HashMap::with_capacity(14);
        let mut clicked_id: Option<String> = None;
        let mut open_picker: Option<(String, String)> = None;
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
                        let (clk, gest, hov, anchor) = draw_key_card(ui, state, bid, true, side_col_w);
                        card_anchors.insert(bid, (anchor, true));
                        if clk {
                            clicked_id = Some(bid.to_owned());
                        }
                        if let Some(g) = gest {
                            open_picker = Some((bid.to_owned(), g.to_owned()));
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
                        let (clk, gest, hov, anchor) = draw_key_card(ui, state, bid, false, side_col_w);
                        card_anchors.insert(bid, (anchor, false));
                        if clk {
                            clicked_id = Some(bid.to_owned());
                        }
                        if let Some(g) = gest {
                            open_picker = Some((bid.to_owned(), g.to_owned()));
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
        if let Some(picker) = open_picker {
            state.key_picker_modal = Some(picker);
        }
    });

    ui.add_space(SECTION_GAP);

    // 4. Bottom Selected Button Config Editor Card (full width, clean horizontal layout)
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
            let code_badge = if btn_def.id == "back" && code == "cc:0x0224" {
                "硬件码：cc:0x0224 / kbd:0x29".to_owned()
            } else {
                format!("硬件码：{code}")
            };
            pill_badge(ui, &code_badge, TEXT_MUTED, BG_ELEVATED);

            if !btn_def.locked {
                let single_act = state
                    .config
                    .button_actions
                    .get(btn_def.id)
                    .cloned()
                    .unwrap_or_else(|| "none".to_owned());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let is_learning = state.status.learning_button.as_deref() == Some(btn_def.id);
                    if is_learning {
                        if ui.add(outlined_button("取消校准")).clicked() {
                            state.send_learn_button(None);
                        }
                        pill_badge(ui, "请按实体遥控器按键...", STATUS_WARN, STATUS_WARN_BG);
                    } else if ui.add(outlined_button("学习 / 校准硬件码")).clicked() {
                        state.send_learn_button(Some(btn_def.id.to_owned()));
                    }
                    if single_act != "none" && !single_act.is_empty() {
                        if ui.add(tonal_button("测试单击动作")).clicked() {
                            state.send_test_action(&single_act);
                        }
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
            ui.horizontal(|ui| {
                let cur_single = state
                    .config
                    .button_actions
                    .get(btn_def.id)
                    .cloned()
                    .unwrap_or_else(|| "none".to_owned());
                if let Some(next) = action_selector(
                    ui,
                    "单击",
                    &format!("single_act_{}", btn_def.id),
                    &cur_single,
                ) {
                    apply_gesture_action(state, btn_def.id, "single", &next);
                }

                ui.add_space(8.0);
                let cur_double = state
                    .config
                    .button_double_actions
                    .get(btn_def.id)
                    .cloned()
                    .unwrap_or_else(|| "none".to_owned());
                if let Some(next) = action_selector(
                    ui,
                    "双击",
                    &format!("double_act_{}", btn_def.id),
                    &cur_double,
                ) {
                    apply_gesture_action(state, btn_def.id, "double", &next);
                }

                ui.add_space(8.0);
                let cur_long = state
                    .config
                    .button_long_actions
                    .get(btn_def.id)
                    .cloned()
                    .unwrap_or_else(|| "none".to_owned());
                if let Some(next) = action_selector(
                    ui,
                    "长按",
                    &format!("long_act_{}", btn_def.id),
                    &cur_long,
                ) {
                    apply_gesture_action(state, btn_def.id, "long", &next);
                }
            });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("快捷绑定为套件功能：").color(TEXT_MUTED).size(12.5));
                if ui.add(primary_button("区域截图")).clicked() {
                    apply_gesture_action(state, btn_def.id, "single", "screenshot_region");
                }
                if ui.add(compact_tonal_button("截图 OCR")).clicked() {
                    apply_gesture_action(state, btn_def.id, "single", "screenshot_ocr");
                }
                if ui.add(compact_tonal_button("截图翻译")).clicked() {
                    apply_gesture_action(state, btn_def.id, "single", "screenshot_translate");
                }
                if ui.add(compact_tonal_button("划词翻译")).clicked() {
                    apply_gesture_action(state, btn_def.id, "single", "selection_translate");
                }
                if ui.add(compact_tonal_button("滚动长图")).clicked() {
                    apply_gesture_action(state, btn_def.id, "single", "screenshot_scroll");
                }
                if ui.add(compact_tonal_button("录 GIF")).clicked() {
                    apply_gesture_action(state, btn_def.id, "single", "record_gif");
                }
                if ui.add(compact_tonal_button("置顶贴图")).clicked() {
                    apply_gesture_action(state, btn_def.id, "single", "pin_capture");
                }
            });
        }
    });

    // 4. Material Design 3 Instant Action Picker Modal (opened by clicking any 单击/双击/长按 pill directly on a key card!)
    if let Some((modal_btn_id, modal_gesture)) = state.key_picker_modal.clone() {
        let mut keep_open = true;
        let gesture_zh = match modal_gesture.as_str() {
            "double" => "双击 (260ms)",
            "long" => "长按 (550ms)",
            _ => "单击",
        };
        let current_action = match modal_gesture.as_str() {
            "double" => state
                .config
                .button_double_actions
                .get(&modal_btn_id)
                .cloned()
                .unwrap_or_else(|| "none".to_owned()),
            "long" => state
                .config
                .button_long_actions
                .get(&modal_btn_id)
                .cloned()
                .unwrap_or_else(|| "none".to_owned()),
            _ => state
                .config
                .button_actions
                .get(&modal_btn_id)
                .cloned()
                .unwrap_or_else(|| "none".to_owned()),
        };

        let mut picked: Option<String> = None;
        egui::Window::new(format!(
            "设置「{}」的{}动作",
            short_btn_name(&modal_btn_id),
            gesture_zh
        ))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .fixed_size(Vec2::new(620.0, 440.0))
        .open(&mut keep_open)
        .show(ui.ctx(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("快捷套件指令：").strong().color(ACCENT_CYAN));
                for (aid, lbl) in [
                    ("screenshot_region", "区域截图"),
                    ("screenshot_repeat_last", "重复上次"),
                    ("screenshot_delayed", "延时截图"),
                    ("screenshot_scroll", "滚动长图"),
                    ("screenshot_ocr", "截图 OCR"),
                    ("screenshot_translate", "截图翻译"),
                    ("selection_translate", "划词翻译"),
                    ("pin_capture", "置顶贴图"),
                    ("pin_clipboard", "贴剪贴板"),
                    ("record_gif", "录 GIF"),
                    ("none", "清除 / 不映射"),
                ] {
                    let is_cur = current_action == aid;
                    let resp = if is_cur {
                        ui.add(primary_button(&format!("✓ {lbl}")))
                    } else {
                        ui.add(tonal_button(lbl))
                    };
                    if resp.clicked() {
                        picked = Some(aid.to_owned());
                    }
                }
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                let mut last_group = "";
                let mut group_items: Vec<&core_proto::key_mapper::ActionDef> = Vec::new();
                let flush_group = |ui: &mut egui::Ui,
                                   grp: &str,
                                   items: &[&core_proto::key_mapper::ActionDef],
                                   cur: &str,
                                   picked: &mut Option<String>| {
                    if items.is_empty() {
                        return;
                    }
                    ui.label(RichText::new(grp).size(12.0).strong().color(TEXT_MUTED));
                    ui.add_space(4.0);
                    egui::Grid::new(("modal_grp", grp))
                        .num_columns(3)
                        .spacing([8.0, 6.0])
                        .show(ui, |ui| {
                            for (i, def) in items.iter().enumerate() {
                                let is_cur = cur == def.id;
                                let label = if is_cur {
                                    format!("✓ {}", def.label)
                                } else {
                                    def.label.to_owned()
                                };
                                let btn = if is_cur {
                                    egui::Button::new(
                                        RichText::new(label)
                                            .size(12.0)
                                            .strong()
                                            .color(M3_ON_PRIMARY_CONTAINER),
                                    )
                                    .fill(M3_PRIMARY_CONTAINER)
                                    .stroke(Stroke::new(1.2, ACCENT_CYAN))
                                    .corner_radius(CornerRadius::same(10))
                                    .min_size(Vec2::new(186.0, 30.0))
                                } else {
                                    egui::Button::new(
                                        RichText::new(label).size(12.0).color(TEXT_PRIMARY),
                                    )
                                    .fill(BG_CARD)
                                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                                    .corner_radius(CornerRadius::same(10))
                                    .min_size(Vec2::new(186.0, 30.0))
                                };
                                if ui.add(btn).clicked() {
                                    *picked = Some(def.id.to_owned());
                                }
                                if i % 3 == 2 {
                                    ui.end_row();
                                }
                            }
                        });
                    ui.add_space(10.0);
                };

                for def in ACTION_CATALOG.iter() {
                    if def.group != last_group {
                        flush_group(ui, last_group, &group_items, &current_action, &mut picked);
                        group_items.clear();
                        last_group = def.group;
                    }
                    group_items.push(def);
                }
                flush_group(ui, last_group, &group_items, &current_action, &mut picked);
            });
        });

        if let Some(new_action) = picked {
            apply_gesture_action(state, &modal_btn_id, &modal_gesture, &new_action);
            state.key_picker_modal = None;
        } else if !keep_open || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.key_picker_modal = None;
        }
    }
}

fn apply_gesture_action(state: &mut UiState, btn_id: &str, gesture: &str, action: &str) {
    match gesture {
        "double" => {
            state
                .config
                .button_double_actions
                .insert(btn_id.to_owned(), action.to_owned());
            state.send_config_patch(serde_json::json!({
                "button_double_actions": { btn_id: action }
            }));
        }
        "long" => {
            state
                .config
                .button_long_actions
                .insert(btn_id.to_owned(), action.to_owned());
            state.send_config_patch(serde_json::json!({
                "button_long_actions": { btn_id: action }
            }));
        }
        _ => {
            state
                .config
                .button_actions
                .insert(btn_id.to_owned(), action.to_owned());
            state.send_config_patch(serde_json::json!({
                "button_actions": { btn_id: action }
            }));
        }
    }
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
                for def in ACTION_CATALOG.iter() {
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
