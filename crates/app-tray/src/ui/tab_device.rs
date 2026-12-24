use core_proto::ime_profiles::find_ime_preset;
use eframe::egui::{self, CornerRadius, Pos2, Rect, RichText, Vec2};

use crate::diagnostics::open_bluetooth_settings;
use crate::ui::theme::{
    M3_HERO_BG, M3_HERO_SUB, M3_ON_PRIMARY_CONTAINER, M3_ON_SURFACE, M3_ON_SURFACE_VARIANT,
    M3_PRIMARY, M3_PRIMARY_CONTAINER, M3_SURFACE_CONTAINER, M3_SURFACE_LOWEST, SECTION_GAP,
    STATUS_ERR, STATUS_ERR_BG, STATUS_OK, STATUS_OK_BG, STATUS_WARN, STATUS_WARN_BG, alert_banner,
    card_frame, danger_soft_button, outlined_button, pill_badge, primary_button, status_badge,
    tonal_button,
};
use crate::ui::{UiState, UiTab};

/// Material Design 3 Tonal Hero Waveform Visualizer
fn draw_m3_hero_waveform(ui: &mut egui::Ui, rms: f32, voice_active: bool) {
    let desired = Vec2::new(220.0, 44.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let p = ui.painter();

    p.rect_filled(rect, CornerRadius::same(22), M3_SURFACE_LOWEST);

    let t = ui.input(|i| i.time) as f32;
    let bars = 24usize;
    let pad_x = 16.0;
    let inner_w = rect.width() - pad_x * 2.0;
    let step = inner_w / bars as f32;
    let bar_w = (step * 0.48).max(2.6);
    let amp = (rms * 4.5).clamp(0.0, 1.0);

    for i in 0..bars {
        let phase = i as f32 * 0.42;
        let h_frac = if voice_active || amp > 0.03 {
            let wave = ((t * 9.0 + phase).sin() * 0.5 + 0.5) * 0.65 + 0.35;
            (0.18 + amp * 0.82 * wave).clamp(0.16, 0.90)
        } else {
            ((t * 2.0 + phase).sin() * 0.5 + 0.5) * 0.10 + 0.16
        };
        let bar_h = (rect.height() - 14.0) * h_frac;
        let x = rect.left() + pad_x + i as f32 * step + (step - bar_w) * 0.5;
        let y = rect.center().y - bar_h * 0.5;
        let color = if voice_active { STATUS_OK } else { M3_PRIMARY };
        p.rect_filled(
            Rect::from_min_size(Pos2::new(x, y), Vec2::new(bar_w, bar_h)),
            CornerRadius::same(2),
            color,
        );
    }
}

fn draw_m3_step_row(
    ui: &mut egui::Ui,
    num: u8,
    done: bool,
    warn: bool,
    title: &str,
    desc: &str,
    first: bool,
    add_actions: impl FnOnce(&mut egui::Ui),
) {
    if !first {
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
    }
    ui.horizontal(|ui| {
        ui.set_min_width(ui.available_width());
        let (c_rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), egui::Sense::hover());
        let p = ui.painter();
        let (bg, fg) = if done {
            (STATUS_OK_BG, STATUS_OK)
        } else if warn {
            (STATUS_WARN_BG, STATUS_WARN)
        } else {
            (M3_SURFACE_CONTAINER, M3_ON_SURFACE_VARIANT)
        };
        p.circle_filled(c_rect.center(), 13.0, bg);
        p.text(
            c_rect.center(),
            egui::Align2::CENTER_CENTER,
            if done { "✓".to_owned() } else { num.to_string() },
            egui::FontId::proportional(12.5),
            fg,
        );

        ui.add_space(8.0);
        ui.allocate_ui_with_layout(
            Vec2::new(82.0, 28.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.label(RichText::new(title).size(13.5).strong().color(M3_ON_SURFACE));
            },
        );

        ui.label(RichText::new(desc).size(12.3).color(M3_ON_SURFACE_VARIANT));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            add_actions(ui);
        });
    });
}

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    let status = state.status.clone();
    let diag = &status.diagnostics;
    let ime_name = find_ime_preset(&state.config.ime_preset)
        .map(|p| p.name)
        .unwrap_or("微信输入法");

    // 1. M3 Tonal Hero Banner (Unified 20px corner radius)
    egui::Frame::NONE
        .fill(M3_HERO_BG)
        .corner_radius(CornerRadius::same(20))
        .inner_margin(egui::Margin::symmetric(22, 16))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("当贝无线麦与截图套件")
                                .size(19.0)
                                .strong()
                                .color(M3_ON_PRIMARY_CONTAINER),
                        );
                        ui.add_space(4.0);
                        if status.service_running {
                            pill_badge(ui, "● 运行中", STATUS_OK, STATUS_OK_BG);
                        } else {
                            pill_badge(ui, "○ 已停止", STATUS_WARN, STATUS_WARN_BG);
                        }
                    });
                    ui.label(
                        RichText::new(format!(
                            "当前输入法：{}  ·  语音帧 {}  ·  按键包 {}  ·  {}",
                            ime_name,
                            status.voice_frames,
                            status.key_reports,
                            if status.last_activity.is_empty() {
                                "40ms 低延迟实时流"
                            } else {
                                &status.last_activity
                            },
                        ))
                        .size(12.3)
                        .color(M3_HERO_SUB),
                    );
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if status.service_running {
                        if ui.add(danger_soft_button("停止连接")).clicked() {
                            state.send_stop_service();
                        }
                    } else if ui.add(primary_button("启动连接")).clicked() {
                        state.send_start_service();
                    }
                    ui.add_space(12.0);
                    draw_m3_hero_waveform(ui, status.current_rms, status.voice_active);
                });
            });

            if !status.last_error.is_empty() {
                ui.add_space(10.0);
                alert_banner(ui, true, &format!("异常：{}", status.last_error));
            }
        });

    ui.add_space(SECTION_GAP);

    // 2. M3 5-Step Connection Diagnostics Card
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("五步连接诊断")
                    .size(16.0)
                    .strong()
                    .color(M3_ON_SURFACE),
            );
            pill_badge(
                ui,
                "当贝遥控器 · HBG RC (1D5A:C081)",
                M3_ON_SURFACE_VARIANT,
                M3_SURFACE_CONTAINER,
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(tonal_button("重新检查")).clicked() {
                    state.send_refresh_status();
                    state.send_list_devices(true);
                }
            });
        });
        ui.add_space(10.0);

        let etw_ok = (status.etw_connected || diag.etw_pipe_connected) && diag.etw_full_enabled;
        let vbc_ok = diag.vbcable.output_found && diag.vbcable.format_ok;

        let bt_desc = if diag.remote_connected {
            "已在 Windows 蓝牙中配对并建立活跃 BLE HID 连接。"
        } else if diag.remote_paired {
            "已配对但未检测到活跃 HID 连接：请按遥控器唤醒，或关闭再打开 Windows 蓝牙。"
        } else {
            "请在 Windows 蓝牙设置中配对并连接当贝蓝牙语音遥控器（Dangbei）。"
        };
        draw_m3_step_row(
            ui,
            1,
            diag.remote_connected,
            diag.remote_paired && !diag.remote_connected,
            "蓝牙连接",
            bt_desc,
            true,
            |ui| {
                if ui.add(outlined_button("蓝牙设置")).clicked() {
                    let _ = open_bluetooth_settings();
                }
                if diag.remote_connected {
                    pill_badge(ui, "已连接", STATUS_OK, STATUS_OK_BG);
                } else if diag.remote_paired {
                    pill_badge(ui, "已配对 · 未连接/休眠", STATUS_WARN, STATUS_WARN_BG);
                } else {
                    pill_badge(ui, "未检测到配对", STATUS_ERR, STATUS_ERR_BG);
                }
            },
        );

        draw_m3_step_row(
            ui,
            2,
            etw_ok,
            !etw_ok,
            "实时桥接",
            "40ms 主动刷新 Windows 原生蓝牙 ETW（SYSTEM 提权隔离），无损解码 60B 语音流。",
            false,
            |ui| {
                if !diag.etw_full_enabled {
                    pill_badge(ui, "需开启完整包", STATUS_WARN, STATUS_WARN_BG);
                } else {
                    status_badge(
                        ui,
                        status.etw_connected || diag.etw_pipe_connected,
                        "ETW 已连接",
                        "ETW 未连接",
                    );
                }
            },
        );

        let mut jump_to_keys = false;
        draw_m3_step_row(
            ui,
            3,
            state.config.ai_key_mapping_enabled,
            false,
            "遥控按键",
            "支持 F5 防误刷新、方向键切软件/翻页、侧边红键一键截图/OCR/翻译。",
            false,
            |ui| {
                if ui.add(tonal_button("可视化配置")).clicked() {
                    jump_to_keys = true;
                }
                pill_badge(ui, "就绪", M3_ON_PRIMARY_CONTAINER, M3_PRIMARY_CONTAINER);
            },
        );
        if jump_to_keys {
            state.active_tab = UiTab::Keys;
        }

        draw_m3_step_row(
            ui,
            4,
            vbc_ok,
            !vbc_ok,
            "虚拟声卡",
            "需安装免费 VB-Cable，并将 CABLE Output 格式设为 1 通道 16 位 48000 Hz。",
            false,
            |ui| {
                if !diag.vbcable.output_found {
                    pill_badge(ui, "未安装 VB-Cable", STATUS_WARN, STATUS_WARN_BG);
                } else if diag.vbcable.format_ok {
                    pill_badge(ui, "1ch · 16-bit · 48kHz", STATUS_OK, STATUS_OK_BG);
                } else {
                    pill_badge(
                        ui,
                        &format!(
                            "格式异常 {}ch {}Hz",
                            diag.vbcable.channels, diag.vbcable.sample_rate
                        ),
                        STATUS_ERR,
                        STATUS_ERR_BG,
                    );
                }
            },
        );

        let wav_ready = !status.mic_test_wav_path.is_empty()
            && std::path::Path::new(&status.mic_test_wav_path).exists()
            && !status.mic_test_recording;
        draw_m3_step_row(
            ui,
            5,
            wav_ready,
            false,
            "话筒试听",
            "点击「开始测试」，按住当贝语音键说 3 秒话后松手验证解码清晰度。",
            false,
            |ui| {
                if status.mic_test_recording {
                    pill_badge(ui, "正在试音录音...", STATUS_WARN, STATUS_WARN_BG);
                } else if ui.add(outlined_button("开始测试")).clicked() {
                    state.send_start_mic_test();
                }
            },
        );
    });

    ui.add_space(SECTION_GAP);

    // 3. M3 Output Device Selection Card
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("虚拟麦克风输出设备")
                        .size(15.5)
                        .strong()
                        .color(M3_ON_SURFACE),
                );
                ui.label(
                    RichText::new("默认自动匹配 VB-Cable 的「CABLE Input」；也可手动指定其他音频输出设备。")
                        .color(M3_ON_SURFACE_VARIANT)
                        .size(12.2),
                );
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut selected = state.config.output_device.clone();
                let display = if selected.is_empty() {
                    "自动匹配 CABLE Input（推荐）".to_owned()
                } else {
                    selected.clone()
                };

                let mut changed = false;
                egui::ComboBox::from_id_salt("output_device_combo")
                    .width(320.0)
                    .selected_text(display)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_value(
                                &mut selected,
                                String::new(),
                                "自动匹配 CABLE Input（推荐）",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        for dev in &state.devices {
                            let label = if dev.is_vbcable {
                                format!("{} ({}ch {}Hz) ★", dev.name, dev.channels, dev.samplerate)
                            } else {
                                format!("{} ({}ch {}Hz)", dev.name, dev.channels, dev.samplerate)
                            };
                            if ui
                                .selectable_value(&mut selected, dev.name.clone(), label)
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });

                if changed {
                    state.config.output_device = selected.clone();
                    state.send_config_patch(serde_json::json!({ "output_device": selected }));
                }
            });
        });
    });
}
