use core_proto::ime_profiles::{IME_PRESETS, find_ime_preset};
use eframe::egui::{self, RichText};

use crate::ui::UiState;
use crate::ui::theme::{ACCENT_CYAN, STATUS_ERR, STATUS_OK, STATUS_WARN, TEXT_MUTED, card_frame};

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    let vbc = &state.status.diagnostics.vbcable;
    if vbc.capture_found && !vbc.format_ok {
        egui::Frame::NONE
            .fill(crate::ui::theme::STATUS_ERR_BG)
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(252, 165, 165)))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.colored_label(
                    STATUS_ERR,
                    RichText::new(format!(
                        "⚠ VB-Cable 录音格式异常：当前为 {}ch / {}-bit / {} Hz。\
                         请在「声音设置 → 录制 → CABLE Output → 高级」中设为「1 声道，16 位，48000 Hz」，\
                         否则语音输入法可能无法识别或出现爆音。",
                        vbc.channels, vbc.bits_per_sample, vbc.sample_rate
                    ))
                    .strong(),
                );
            });
        ui.add_space(8.0);
    }

    card_frame().show(ui, |ui| {
        let total_w = ui.available_width();
        ui.set_min_width(total_w);
        ui.label(RichText::new("语音输入法热键预设（7 种模式）").size(15.5).strong());
        ui.add_space(6.0);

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
                        .fill(if active {
                            crate::ui::theme::ACCENT_SOFT
                        } else {
                            crate::ui::theme::BG_CARD
                        })
                        .stroke(egui::Stroke::new(
                            if active { 1.6 } else { 1.0 },
                            if active {
                                ACCENT_CYAN
                            } else {
                                crate::ui::theme::BORDER_SUBTLE
                            },
                        ))
                        .corner_radius(egui::CornerRadius::same(11))
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_min_width((card_w - 30.0).max(200.0));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.label(
                                    RichText::new(preset.name)
                                        .size(13.5)
                                        .strong()
                                        .color(if active {
                                            ACCENT_CYAN
                                        } else {
                                            crate::ui::theme::TEXT_PRIMARY
                                        }),
                                );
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
            ui.add_space(6.0);
            ui.label(RichText::new(p.tip).color(ACCENT_CYAN).small());
        }

        ui.separator();

        ui.horizontal(|ui| {
            ui.label("触发模式覆盖:");
            for (val, label) in [
                ("auto", "跟随预设"),
                ("hold", "按住说话 (Hold)"),
                ("toggle", "点按切换 (Toggle)"),
                ("none", "仅麦无热键"),
            ] {
                if crate::ui::theme::m3_filter_chip(
                    ui,
                    state.config.ime_mode_override == val,
                    label,
                )
                .clicked()
                {
                    state.config.ime_mode_override = val.to_owned();
                    state.send_config_patch(serde_json::json!({ "ime_mode_override": val }));
                }
            }
        });

        if state.config.ime_preset == "custom" {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("自定义热键:");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut state.config.custom_hotkey)
                        .desired_width(140.0)
                        .hint_text("如 lalt+z / ralt"),
                );
                if resp.lost_focus() {
                    let hk = state.config.custom_hotkey.clone();
                    state.send_config_patch(serde_json::json!({ "custom_hotkey": hk }));
                }

                ui.label("模式:");
                for m in ["hold", "toggle"] {
                    if ui
                        .selectable_label(state.config.custom_mode == m, m)
                        .clicked()
                    {
                        state.config.custom_mode = m.to_owned();
                        state.send_config_patch(serde_json::json!({ "custom_mode": m }));
                    }
                }
            });
        }
    });

    ui.add_space(8.0);

    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new("增益、拖尾与极速发送").size(15.5).strong());
        ui.add_space(4.0);

        let mut gain = state.config.gain_db;
        ui.horizontal(|ui| {
            ui.label("麦克风数字增益 (dB):");
            if ui
                .add(egui::Slider::new(&mut gain, 0.0..=30.0).step_by(0.5))
                .changed()
            {
                state.config.gain_db = gain;
            }
            if ui.add(crate::ui::theme::tonal_button("应用增益")).clicked() {
                state.send_config_patch(serde_json::json!({ "gain_db": state.config.gain_db }));
            }
        });

        let mut tail_ms = state.config.voice_stop_timeout_ms as u32;
        ui.horizontal(|ui| {
            ui.label("松手收尾延迟 (ms):");
            if ui
                .add(egui::Slider::new(&mut tail_ms, 80..=1500).step_by(20.0))
                .changed()
            {
                state.config.voice_stop_timeout_ms = u64::from(tail_ms);
            }
            if ui.add(crate::ui::theme::tonal_button("应用延迟")).clicked() {
                state.send_config_patch(serde_json::json!({
                    "voice_stop_timeout_ms": state.config.voice_stop_timeout_ms
                }));
            }
        });

        let mut auto_send = state.config.auto_send_after_voice;
        if ui
            .checkbox(&mut auto_send, "语音结束后自动发送 Enter（适合 AI 对话连续口述）")
            .changed()
        {
            state.config.auto_send_after_voice = auto_send;
            state.send_config_patch(serde_json::json!({
                "auto_send_after_voice": auto_send
            }));
        }

        ui.separator();

        ui.horizontal(|ui| {
            if state.status.mic_test_recording {
                ui.colored_label(STATUS_WARN, "正在录音试音（请按住遥控器语音键说话）...");
            } else if ui.add(crate::ui::theme::tonal_button("开始试音（录制 5 秒 16kHz WAV）")).clicked() {
                state.send_start_mic_test();
            }

            if !state.status.mic_test_wav_path.is_empty() {
                let exists = std::path::Path::new(&state.status.mic_test_wav_path).exists();
                if exists {
                    ui.colored_label(
                        STATUS_OK,
                        format!("已保存: {}", state.status.mic_test_wav_path),
                    );
                } else {
                    ui.label(
                        RichText::new(format!("试音路径: {}", state.status.mic_test_wav_path))
                            .color(TEXT_MUTED)
                            .small(),
                    );
                }
            }
        });
    });
}
