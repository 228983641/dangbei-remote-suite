use core_proto::ime_profiles::{IME_PRESETS, find_ime_preset};
use eframe::egui::{self, CornerRadius, RichText, Stroke};

use crate::ui::UiState;
use crate::ui::theme::{
    ACCENT_CYAN, ACCENT_SOFT, BG_CARD, BG_ELEVATED, BORDER_SUBTLE, M3_ON_PRIMARY_CONTAINER,
    M3_ON_SURFACE, M3_PRIMARY_CONTAINER, SECTION_GAP, STATUS_OK, STATUS_OK_BG, STATUS_WARN,
    STATUS_WARN_BG, TEXT_MUTED, TEXT_PRIMARY, alert_banner, card_frame, m3_filled_card,
    m3_filter_chip, page_header_banner, pill_badge, primary_button, tonal_button,
};

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    let ime_name = find_ime_preset(&state.config.ime_preset)
        .map(|p| p.name)
        .unwrap_or("自定义快捷键");
    let vbc = state.status.diagnostics.vbcable.clone();

    // 1. Unified M3 Page Header Banner
    let subtitle = format!(
        "当前预设：{}  ·  数字增益 +{:.1} dB  ·  收尾延迟 {} ms",
        ime_name, state.config.gain_db, state.config.voice_stop_timeout_ms
    );
    let badge = if state.status.voice_active {
        Some(("正在收音", STATUS_OK, STATUS_OK_BG))
    } else if state.status.mic_test_recording {
        Some(("试音录音中", STATUS_WARN, STATUS_WARN_BG))
    } else {
        Some((ime_name, M3_ON_PRIMARY_CONTAINER, M3_PRIMARY_CONTAINER))
    };
    let mut start_test = false;
    page_header_banner(ui, "语音输入与麦克风", &subtitle, badge, |ui| {
        if state.status.mic_test_recording {
            pill_badge(ui, "请按住语音键说话 (5s)...", STATUS_WARN, STATUS_WARN_BG);
        } else if ui.add(primary_button("开始 5 秒试音")).clicked() {
            start_test = true;
        }
    });
    if start_test {
        state.send_start_mic_test();
    }

    if vbc.capture_found && !vbc.format_ok {
        ui.add_space(SECTION_GAP);
        alert_banner(
            ui,
            true,
            &format!(
                "VB-Cable 录音格式异常：当前为 {}ch / {}-bit / {} Hz。请在「声音设置 → 录制 → CABLE Output → 高级」中设为「1 声道，16 位，48000 Hz」，否则语音输入法可能无法识别或出现爆音。",
                vbc.channels, vbc.bits_per_sample, vbc.sample_rate
            ),
        );
    }

    ui.add_space(SECTION_GAP);

    // 2. IME Presets Card
    card_frame().show(ui, |ui| {
        let total_w = ui.available_width();
        ui.set_min_width(total_w);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("语音输入法热键预设")
                    .size(15.5)
                    .strong()
                    .color(M3_ON_SURFACE),
            );
            pill_badge(ui, "7 种模式", TEXT_MUTED, BG_ELEVATED);
        });
        ui.add_space(8.0);

        let card_w = ((total_w - 14.0) / 2.0).max(260.0);
        egui::Grid::new("ime_presets_grid")
            .num_columns(2)
            .spacing([12.0, 10.0])
            .show(ui, |ui| {
                for (idx, preset) in IME_PRESETS.iter().enumerate() {
                    let active = state.config.ime_preset == preset.id;
                    let mode_txt = match preset.mode.as_str() {
                        "hold" => "按住说话",
                        "toggle" => "点按切换",
                        _ => "仅推流",
                    };
                    let meta = if preset.hotkey.is_empty() {
                        format!("模式：{mode_txt}")
                    } else {
                        format!("热键：{}  ·  {}", preset.hotkey, mode_txt)
                    };
                    let resp = egui::Frame::NONE
                        .fill(if active { ACCENT_SOFT } else { BG_CARD })
                        .stroke(Stroke::new(
                            if active { 1.6 } else { 1.0 },
                            if active { ACCENT_CYAN } else { BORDER_SUBTLE },
                        ))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_min_width((card_w - 30.0).max(200.0));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(preset.name)
                                            .size(13.5)
                                            .strong()
                                            .color(if active {
                                                M3_ON_PRIMARY_CONTAINER
                                            } else {
                                                TEXT_PRIMARY
                                            }),
                                    );
                                    if active {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new("✓ 当前")
                                                        .size(11.5)
                                                        .strong()
                                                        .color(ACCENT_CYAN),
                                                );
                                            },
                                        );
                                    }
                                });
                                ui.label(RichText::new(meta).size(11.8).color(TEXT_MUTED));
                            });
                        })
                        .response;
                    let inter = ui
                        .interact(
                            resp.rect,
                            ui.make_persistent_id(("ime_card", preset.id)),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if inter.clicked() {
                        state.config.ime_preset = preset.id.to_owned();
                        state.send_apply_preset(preset.id);
                    }
                    if idx % 2 == 1 {
                        ui.end_row();
                    }
                }
            });

        if let Some(p) = find_ime_preset(&state.config.ime_preset) {
            ui.add_space(10.0);
            m3_filled_card().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(p.tip).color(M3_ON_PRIMARY_CONTAINER).size(12.2));
            });
        }

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("触发模式覆盖：").size(12.8).color(TEXT_MUTED));
            for (val, label) in [
                ("auto", "跟随预设"),
                ("hold", "按住说话 (Hold)"),
                ("toggle", "点按切换 (Toggle)"),
                ("none", "仅麦无热键"),
            ] {
                if m3_filter_chip(ui, state.config.ime_mode_override == val, label).clicked() {
                    state.config.ime_mode_override = val.to_owned();
                    state.send_config_patch(serde_json::json!({ "ime_mode_override": val }));
                }
            }
        });

        if state.config.ime_preset == "custom" {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("自定义热键：").size(12.8).color(TEXT_MUTED));
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut state.config.custom_hotkey)
                        .desired_width(160.0)
                        .hint_text("如 lalt+z / ralt"),
                );
                if resp.lost_focus() {
                    let hk = state.config.custom_hotkey.clone();
                    state.send_config_patch(serde_json::json!({ "custom_hotkey": hk }));
                }

                ui.add_space(8.0);
                ui.label(RichText::new("模式：").size(12.8).color(TEXT_MUTED));
                for (m, lbl) in [("hold", "按住说话 (Hold)"), ("toggle", "点按切换 (Toggle)")] {
                    if m3_filter_chip(ui, state.config.custom_mode == m, lbl).clicked() {
                        state.config.custom_mode = m.to_owned();
                        state.send_config_patch(serde_json::json!({ "custom_mode": m }));
                    }
                }
            });
        }
    });

    ui.add_space(SECTION_GAP);

    // 3. Gain, Tail Delay & Auto-Send Card
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            RichText::new("增益、拖尾与极速发送")
                .size(15.5)
                .strong()
                .color(M3_ON_SURFACE),
        );
        ui.add_space(8.0);

        let mut gain = state.config.gain_db;
        ui.horizontal(|ui| {
            ui.label(RichText::new("麦克风数字增益 (dB)：").size(13.0));
            let s_resp = ui.add(egui::Slider::new(&mut gain, 0.0..=30.0).step_by(0.5));
            if s_resp.changed() {
                state.config.gain_db = gain;
            }
            if s_resp.drag_stopped() {
                state.send_config_patch(serde_json::json!({ "gain_db": state.config.gain_db }));
            }
            if ui.add(tonal_button("应用增益")).clicked() {
                state.send_config_patch(serde_json::json!({ "gain_db": state.config.gain_db }));
            }
        });

        let mut tail_ms = state.config.voice_stop_timeout_ms as u32;
        ui.horizontal(|ui| {
            ui.label(RichText::new("松手收尾延迟 (ms)：").size(13.0));
            let s_resp = ui.add(egui::Slider::new(&mut tail_ms, 80..=1500).step_by(20.0));
            if s_resp.changed() {
                state.config.voice_stop_timeout_ms = u64::from(tail_ms);
            }
            if s_resp.drag_stopped() {
                state.send_config_patch(serde_json::json!({
                    "voice_stop_timeout_ms": state.config.voice_stop_timeout_ms
                }));
            }
            if ui.add(tonal_button("应用延迟")).clicked() {
                state.send_config_patch(serde_json::json!({
                    "voice_stop_timeout_ms": state.config.voice_stop_timeout_ms
                }));
            }
        });

        ui.add_space(4.0);
        let mut auto_send = state.config.auto_send_after_voice;
        if ui
            .checkbox(
                &mut auto_send,
                "语音结束后自动发送 Enter（适合 AI 对话连续口述）",
            )
            .changed()
        {
            state.config.auto_send_after_voice = auto_send;
            state.send_config_patch(serde_json::json!({
                "auto_send_after_voice": auto_send
            }));
        }
    });

    ui.add_space(SECTION_GAP);

    // 4. Dual-PC LAN / Tailscale UDP Voice Relay Card (Works seamlessly with Oink KVM)
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            RichText::new("双机局域网语音直传（配合 Oink 键鼠共享）")
                .size(15.5)
                .strong()
                .color(M3_ON_SURFACE),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new("遥控器只需连接主电脑；开启后主电脑解码的语音会通过 UDP (<3ms) 同步推送到副电脑 VB-Cable，配合 Oink 鼠标滑到哪台就在哪台语音打字。")
                .size(12.2)
                .color(TEXT_MUTED),
        );
        ui.add_space(10.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("工作模式：").size(12.8).color(TEXT_MUTED));
            for (val, label) in [
                ("off", "关闭（仅本机）"),
                ("sender", "发射端（主电脑）"),
                ("receiver", "接收端（副电脑）"),
            ] {
                if m3_filter_chip(ui, state.config.lan_audio.mode == val, label).clicked() {
                    state.config.lan_audio.mode = val.to_owned();
                    state.send_config_patch(serde_json::json!({
                        "lan_audio": state.config.lan_audio
                    }));
                }
            }
        });

        if state.config.lan_audio.mode != "off" {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if state.config.lan_audio.mode == "sender" {
                    ui.label(RichText::new("副电脑 IP：").size(12.8).color(TEXT_MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut state.config.lan_audio.target_host)
                            .desired_width(150.0)
                            .hint_text("如 100.69.208.127"),
                    );
                    ui.add_space(8.0);
                }
                ui.label(RichText::new("UDP 端口：").size(12.8).color(TEXT_MUTED));
                let mut port_val = state.config.lan_audio.port as u32;
                if ui
                    .add(egui::DragValue::new(&mut port_val).range(1024..=65535))
                    .changed()
                {
                    state.config.lan_audio.port = port_val as u16;
                }
                ui.add_space(8.0);
                if ui.add(tonal_button("应用双机设置")).clicked() {
                    state.send_config_patch(serde_json::json!({
                        "lan_audio": state.config.lan_audio
                    }));
                }
            });
        }

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            if state.status.mic_test_recording {
                pill_badge(
                    ui,
                    "正在录音试音（请按住遥控器语音键说话）...",
                    STATUS_WARN,
                    STATUS_WARN_BG,
                );
            } else if ui.add(tonal_button("录制 5 秒 16kHz 试音 WAV")).clicked() {
                state.send_start_mic_test();
            }

            if !state.status.mic_test_wav_path.is_empty() {
                let exists = std::path::Path::new(&state.status.mic_test_wav_path).exists();
                if exists {
                    pill_badge(
                        ui,
                        &format!("已保存：{}", state.status.mic_test_wav_path),
                        STATUS_OK,
                        STATUS_OK_BG,
                    );
                } else {
                    pill_badge(
                        ui,
                        &format!("试音输出路径：{}", state.status.mic_test_wav_path),
                        TEXT_MUTED,
                        BG_ELEVATED,
                    );
                }
            }
        });
    });
}
