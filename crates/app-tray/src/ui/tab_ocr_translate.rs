use std::path::PathBuf;

use eframe::egui::{self, CornerRadius, RichText};
use ocr_engine::{ModelMirror, ModelStore, ocr_lines_to_csv, ocr_lines_to_markdown};

use crate::ui::UiState;
use crate::ui::theme::{
    ACCENT_CYAN, BG_ELEVATED, M3_ON_PRIMARY_CONTAINER, M3_ON_SURFACE, M3_PRIMARY_CONTAINER,
    SECTION_GAP, STATUS_OK, STATUS_OK_BG, STATUS_WARN, STATUS_WARN_BG, TEXT_MUTED, alert_banner,
    card_frame, compact_outlined_button, compact_tonal_button, m3_filled_card, m3_filter_chip,
    outlined_button, page_header_banner, pill_badge, primary_button, tonal_button,
};

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    let store = ModelStore::from_ocr_config(&state.config.ocr);
    let missing = store.missing_files();

    // 1. Unified M3 Page Header Banner
    let badge = if missing.is_empty() {
        Some(("PP-OCRv4 已就绪", STATUS_OK, STATUS_OK_BG))
    } else {
        Some(("WinRT OCR 兜底", STATUS_WARN, STATUS_WARN_BG))
    };
    let mut quick_action: Option<&'static str> = None;
    page_header_banner(
        ui,
        "截图、OCR 与翻译",
        "原生 DXGI / GDI 截图标注、置顶贴图、滚动长图、GIF 录屏、离线 OCR 与划词翻译。",
        badge,
        |ui| {
            if ui.add(primary_button("区域截图")).clicked() {
                quick_action = Some("region");
            }
            if ui.add(tonal_button("截图翻译")).clicked() {
                quick_action = Some("translate");
            }
            if ui.add(tonal_button("截图 OCR")).clicked() {
                quick_action = Some("ocr");
            }
        },
    );
    if let Some(act) = quick_action {
        state.send_trigger_capture(act);
    }

    ui.add_space(SECTION_GAP);

    // 2. M3 Filled Quick Capture Action Strip
    m3_filled_card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("快捷触发：")
                    .size(12.8)
                    .strong()
                    .color(M3_ON_SURFACE),
            );
            for (act, label) in [
                ("pin", "截图置顶贴图"),
                ("repeat_last", "重复上次区域"),
                ("delayed", "延时截图"),
                ("scroll", "滚动长截图"),
                ("pin_clipboard", "剪贴板贴图"),
                ("selection_translate", "划词翻译"),
                ("record_gif", "区域录 GIF"),
            ] {
                if ui.add(compact_outlined_button(label)).clicked() {
                    state.send_trigger_capture(act);
                }
            }
        });
    });

    ui.add_space(SECTION_GAP);

    // 3. Global Hotkeys & Capture Settings Card
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("全局快捷键与截图偏好")
                    .size(15.5)
                    .strong()
                    .color(M3_ON_SURFACE),
            );
            pill_badge(ui, "支持任意组合键", TEXT_MUTED, BG_ELEVATED);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary_button("保存截图设置")).clicked() {
                    let cap = state.config.capture.clone();
                    state.send_config_patch(serde_json::json!({ "capture": cap }));
                }
            });
        });
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(8.0);

        let field_w = ((ui.available_width() - 230.0) / 2.0).clamp(170.0, 290.0);
        egui::Grid::new("capture_cfg_grid")
            .num_columns(4)
            .spacing([14.0, 10.0])
            .show(ui, |ui| {
                ui.label(RichText::new("区域截图：").size(12.8).color(TEXT_MUTED));
                ui.add_sized(
                    [field_w, 28.0],
                    egui::TextEdit::singleline(&mut state.config.capture.hotkey_region)
                        .hint_text("如 ctrl+alt+a"),
                );
                ui.label(RichText::new("截图 OCR：").size(12.8).color(TEXT_MUTED));
                ui.add_sized(
                    [field_w, 28.0],
                    egui::TextEdit::singleline(&mut state.config.capture.hotkey_ocr)
                        .hint_text("如 ctrl+alt+o"),
                );
                ui.end_row();

                ui.label(RichText::new("截图翻译：").size(12.8).color(TEXT_MUTED));
                ui.add_sized(
                    [field_w, 28.0],
                    egui::TextEdit::singleline(&mut state.config.capture.hotkey_translate)
                        .hint_text("如 ctrl+alt+t"),
                );
                ui.label(RichText::new("划词翻译：").size(12.8).color(TEXT_MUTED));
                ui.add_sized(
                    [field_w, 28.0],
                    egui::TextEdit::singleline(
                        &mut state.config.capture.hotkey_selection_translate,
                    )
                    .hint_text("如 ctrl+alt+d"),
                );
                ui.end_row();

                ui.label(RichText::new("重复上次：").size(12.8).color(TEXT_MUTED));
                ui.add_sized(
                    [field_w, 28.0],
                    egui::TextEdit::singleline(&mut state.config.capture.hotkey_repeat_last)
                        .hint_text("留空不绑定"),
                );
                ui.label(RichText::new("延时截图：").size(12.8).color(TEXT_MUTED));
                ui.add_sized(
                    [field_w, 28.0],
                    egui::TextEdit::singleline(&mut state.config.capture.hotkey_delayed)
                        .hint_text("留空不绑定"),
                );
                ui.end_row();

                ui.label(RichText::new("滚动长图：").size(12.8).color(TEXT_MUTED));
                ui.add_sized(
                    [field_w, 28.0],
                    egui::TextEdit::singleline(&mut state.config.capture.hotkey_scroll)
                        .hint_text("留空不绑定"),
                );
                ui.label(RichText::new("贴剪贴板 / 录GIF：").size(12.8).color(TEXT_MUTED));
                let half_w = ((field_w - 8.0) / 2.0).max(80.0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [half_w, 28.0],
                        egui::TextEdit::singleline(&mut state.config.capture.hotkey_pin_clipboard)
                            .hint_text("贴剪贴板"),
                    );
                    ui.add_sized(
                        [half_w, 28.0],
                        egui::TextEdit::singleline(&mut state.config.capture.hotkey_record_gif)
                            .hint_text("录 GIF"),
                    );
                });
                ui.end_row();
            });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("截图保存目录：").size(12.8).color(TEXT_MUTED));
            let dir_w = (ui.available_width() - 12.0).max(280.0);
            ui.add_sized(
                [dir_w, 28.0],
                egui::TextEdit::singleline(&mut state.config.capture.save_dir)
                    .hint_text("留空默认 Pictures\\DangbeiScreenshots"),
            );
        });

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        let mut cap_changed = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .checkbox(
                    &mut state.config.capture.auto_snap_windows,
                    "自动吸附窗口边缘 (DWM)",
                )
                .changed()
            {
                cap_changed = true;
            }
            if ui
                .checkbox(
                    &mut state.config.capture.copy_to_clipboard,
                    "保存时同时复制到剪贴板",
                )
                .changed()
            {
                cap_changed = true;
            }
            if ui
                .checkbox(
                    &mut state.config.capture.show_floating_popup,
                    "识别 / 翻译后弹出浮窗",
                )
                .changed()
            {
                cap_changed = true;
            }
            ui.add_space(6.0);
            ui.label(RichText::new("延时：").size(12.5).color(TEXT_MUTED));
            for s in [3u32, 5u32] {
                if m3_filter_chip(ui, state.config.capture.delayed_secs == s, &format!("{s}秒"))
                    .clicked()
                {
                    state.config.capture.delayed_secs = s;
                    cap_changed = true;
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new("GIF 帧率：").size(12.5).color(TEXT_MUTED));
            let fps_resp = ui.add(
                egui::DragValue::new(&mut state.config.capture.gif_fps)
                    .range(5..=20)
                    .suffix(" fps"),
            );
            if fps_resp.drag_stopped() || fps_resp.lost_focus() {
                cap_changed = true;
            }
        });
        if cap_changed {
            let cap = state.config.capture.clone();
            state.send_config_patch(serde_json::json!({ "capture": cap }));
        }
    });

    ui.add_space(SECTION_GAP);

    // 4. OCR Engine & Translation Provider (Balanced 2-Column M3 Cards)
    ui.columns(2, |cols| {
        cols[0].vertical(|ui| {
            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("离线 OCR 引擎")
                            .size(15.0)
                            .strong()
                            .color(M3_ON_SURFACE),
                    );
                    pill_badge(ui, "PP-OCRv4 / WinRT", TEXT_MUTED, BG_ELEVATED);
                });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                if missing.is_empty() {
                    pill_badge(
                        ui,
                        &format!(
                            "✓ PP-OCRv4 + ONNX Runtime 已就绪 ({})",
                            store.model_dir().display()
                        ),
                        STATUS_OK,
                        STATUS_OK_BG,
                    );
                } else {
                    alert_banner(
                        ui,
                        false,
                        &format!(
                            "尚未下载高精度离线模型（缺少 {}），当前自动使用 Windows WinRT OCR 兜底。",
                            missing.join(", ")
                        ),
                    );
                }

                let mut ocr_changed = false;
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("引擎策略：").size(12.5).color(TEXT_MUTED));
                    for (val, label) in [
                        ("auto", "自动 (PP-OCRv4)"),
                        ("rapid_ocr_only", "仅 RapidOCR"),
                        ("winrt_only", "仅 WinRT"),
                    ] {
                        if m3_filter_chip(ui, state.config.ocr.engine == val, label).clicked() {
                            state.config.ocr.engine = val.to_owned();
                            ocr_changed = true;
                        }
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("闲置卸载：").size(12.5).color(TEXT_MUTED));
                    let mut secs = state.config.ocr.idle_unload_secs as u32;
                    let sl = ui.add(egui::Slider::new(&mut secs, 10..=600));
                    if sl.changed() {
                        state.config.ocr.idle_unload_secs = u64::from(secs);
                    }
                    if sl.drag_stopped() {
                        ocr_changed = true;
                    }
                    ui.label(RichText::new("秒").size(12.5).color(TEXT_MUTED));
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("下载镜像：").size(12.5).color(TEXT_MUTED));
                    if m3_filter_chip(
                        ui,
                        state.config.ocr.model_mirror == "huggingface",
                        "HuggingFace",
                    )
                    .clicked()
                    {
                        state.config.ocr.model_mirror = "huggingface".to_owned();
                        ocr_changed = true;
                    }
                    if m3_filter_chip(
                        ui,
                        state.config.ocr.model_mirror == "modelscope",
                        "ModelScope (国内)",
                    )
                    .clicked()
                    {
                        state.config.ocr.model_mirror = "modelscope".to_owned();
                        ocr_changed = true;
                    }
                });

                ui.add_space(6.0);
                if ui
                    .checkbox(
                        &mut state.config.ocr.auto_copy_text,
                        "识别 / 翻译后自动复制文本",
                    )
                    .changed()
                {
                    ocr_changed = true;
                }
                if ocr_changed {
                    let ocr = state.config.ocr.clone();
                    state.send_config_patch(serde_json::json!({ "ocr": ocr }));
                }

                ui.add_space(10.0);
                if state.model_downloading {
                    if let Some(p) = &state.model_progress {
                        let frac = p
                            .total_bytes
                            .filter(|&t| t > 0)
                            .map(|t| (p.downloaded_bytes as f32 / t as f32).clamp(0.0, 1.0))
                            .unwrap_or(0.0);
                        ui.add(egui::ProgressBar::new(frac).text(format!(
                            "[{}/{}] {} ({:.1} MB)",
                            p.file_index + 1,
                            p.total_files,
                            p.file,
                            p.downloaded_bytes as f64 / (1024.0 * 1024.0)
                        )));
                    } else {
                        pill_badge(ui, "正在连接下载源...", STATUS_WARN, STATUS_WARN_BG);
                    }
                } else {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(primary_button("下载 PP-OCRv4 模型")).clicked() {
                            let mirror = ModelMirror::parse(&state.config.ocr.model_mirror);
                            state.start_model_download(store, mirror);
                        }
                        if ui.add(tonal_button("保存 OCR 设置")).clicked() {
                            let ocr = state.config.ocr.clone();
                            state.send_config_patch(serde_json::json!({ "ocr": ocr }));
                        }
                    });
                }

                if !state.model_download_msg.is_empty() {
                    ui.add_space(6.0);
                    pill_badge(ui, &state.model_download_msg, ACCENT_CYAN, BG_ELEVATED);
                }
            });
        });

        cols[1].vertical(|ui| {
            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("翻译引擎配置")
                            .size(15.0)
                            .strong()
                            .color(M3_ON_SURFACE),
                    );
                    pill_badge(ui, "Magpie / LLM / 免费", TEXT_MUTED, BG_ELEVATED);
                });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                let mut tr_changed = false;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("路由模式：").size(12.5).color(TEXT_MUTED));
                    for (val, label) in [
                        ("auto", "自动"),
                        ("magpie", "Magpie 本地"),
                        ("llm", "OpenAI LLM"),
                        ("free", "免费兜底"),
                    ] {
                        if m3_filter_chip(ui, state.config.translation.provider == val, label)
                            .clicked()
                        {
                            state.config.translation.provider = val.to_owned();
                            tr_changed = true;
                        }
                    }
                });

                ui.add_space(6.0);
                egui::Grid::new("trans_cfg_grid")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("目标语言：").size(12.5).color(TEXT_MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.target_lang)
                                .desired_width(140.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Magpie 地址：").size(12.5).color(TEXT_MUTED));
                        ui.add(
                            egui::TextEdit::singleline(
                                &mut state.config.translation.magpie_base_url,
                            )
                            .desired_width(230.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Magpie 模型：").size(12.5).color(TEXT_MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.magpie_model)
                                .desired_width(230.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("LLM Base URL：").size(12.5).color(TEXT_MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.llm_base_url)
                                .desired_width(230.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("LLM API Key：").size(12.5).color(TEXT_MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.llm_api_key)
                                .password(true)
                                .desired_width(230.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("LLM 模型：").size(12.5).color(TEXT_MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.llm_model)
                                .desired_width(230.0),
                        );
                        ui.end_row();
                    });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("免费兜底：").size(12.5).color(TEXT_MUTED));
                    if m3_filter_chip(
                        ui,
                        state.config.translation.free_endpoint == "mymemory",
                        "MyMemory",
                    )
                    .clicked()
                    {
                        state.config.translation.free_endpoint = "mymemory".to_owned();
                        tr_changed = true;
                    }
                    if m3_filter_chip(
                        ui,
                        state.config.translation.free_endpoint == "google_gtx",
                        "Google GTX",
                    )
                    .clicked()
                    {
                        state.config.translation.free_endpoint = "google_gtx".to_owned();
                        tr_changed = true;
                    }
                    if ui
                        .checkbox(&mut state.config.translation.fallback_to_free, "失败自动降级")
                        .changed()
                    {
                        tr_changed = true;
                    }
                });
                if tr_changed {
                    let tr = state.config.translation.clone();
                    state.send_config_patch(serde_json::json!({ "translation": tr }));
                }

                ui.add_space(8.0);
                if ui.add(tonal_button("保存翻译设置")).clicked() {
                    let tr = state.config.translation.clone();
                    state.send_config_patch(serde_json::json!({ "translation": tr }));
                }
            });
        });
    });

    ui.add_space(SECTION_GAP);

    // 5. Live OCR, QR, Table & Formula Workbench Card
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("OCR、二维码、表格与公式工作台")
                    .size(15.5)
                    .strong()
                    .color(M3_ON_SURFACE),
            );
            if !state.ocr_meta_line.is_empty() {
                pill_badge(
                    ui,
                    &state.ocr_meta_line,
                    M3_ON_PRIMARY_CONTAINER,
                    M3_PRIMARY_CONTAINER,
                );
            }
        });

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("图片路径：").size(12.8).color(TEXT_MUTED));
            ui.add_sized(
                [360.0, 28.0],
                egui::TextEdit::singleline(&mut state.ocr_test_image_path)
                    .hint_text("自动同步最近一次截图 (last_capture.png)，或输入任意图片路径"),
            );
            if ui.add(primary_button("识别图片")).clicked() {
                let path = PathBuf::from(state.ocr_test_image_path.trim());
                if !path.as_os_str().is_empty() {
                    state.send_run_ocr(path.display().to_string());
                }
            }
            if ui.add(tonal_button("翻译原文")).clicked() {
                state.send_run_translate();
            }
            if ui.add(outlined_button("置顶此图")).clicked() {
                let p = state.ocr_test_image_path.trim().to_owned();
                if !p.is_empty() {
                    state.send_pin_image_file(p);
                }
            }
            if ui.add(outlined_button("读取最新结果")).clicked() {
                state.send_fetch_last_ocr();
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui.add(compact_tonal_button("复制原文")).clicked()
                && !state.ocr_source_text.is_empty()
            {
                let _ = capture_win::copy_text(&state.ocr_source_text);
                state.set_toast("✓ 已复制识别原文");
            }
            if ui.add(compact_tonal_button("复制译文")).clicked()
                && !state.ocr_translated_text.is_empty()
            {
                let _ = capture_win::copy_text(&state.ocr_translated_text);
                state.set_toast("✓ 已复制翻译结果");
            }
            if ui.add(compact_outlined_button("公式转 LaTeX")).clicked() {
                state.send_run_formula_latex();
            }
            if ui.add(compact_outlined_button("复制 Markdown 表格")).clicked()
                && !state.ocr_lines.is_empty()
            {
                let _ = capture_win::copy_text(&ocr_lines_to_markdown(&state.ocr_lines));
                state.set_toast("✓ 已复制 Markdown 表格");
            }
            if ui.add(compact_outlined_button("复制 CSV")).clicked() && !state.ocr_lines.is_empty()
            {
                let _ = capture_win::copy_text(&ocr_lines_to_csv(&state.ocr_lines));
                state.set_toast("✓ 已复制 CSV 表格");
            }
        });

        if !state.ocr_qr_codes.is_empty() {
            ui.add_space(8.0);
            let mut qr_copied = false;
            egui::Frame::NONE
                .fill(M3_PRIMARY_CONTAINER)
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    for (i, qr) in state.ocr_qr_codes.iter().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("QR #{}: {}", i + 1, qr.content))
                                    .strong()
                                    .color(M3_ON_PRIMARY_CONTAINER),
                            );
                            if ui.add(compact_outlined_button("复制 QR")).clicked() {
                                let _ = capture_win::copy_text(&qr.content);
                                qr_copied = true;
                            }
                            if qr.is_url && ui.add(compact_tonal_button("打开链接")).clicked() {
                                crate::ui::popup::open_url_in_browser(&qr.content);
                            }
                        });
                    }
                });
            if qr_copied {
                state.set_toast("✓ 已复制二维码内容");
            }
        }

        if !state.ocr_error.is_empty() {
            ui.add_space(8.0);
            alert_banner(ui, true, &state.ocr_error);
        }

        ui.add_space(8.0);
        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new("识别原文")
                    .size(13.0)
                    .strong()
                    .color(M3_ON_SURFACE),
            );
            cols[0].add_space(4.0);
            cols[0].add_sized(
                [cols[0].available_width(), 135.0],
                egui::TextEdit::multiline(&mut state.ocr_source_text),
            );

            cols[1].label(
                RichText::new("翻译结果")
                    .size(13.0)
                    .strong()
                    .color(ACCENT_CYAN),
            );
            cols[1].add_space(4.0);
            cols[1].add_sized(
                [cols[1].available_width(), 135.0],
                egui::TextEdit::multiline(&mut state.ocr_translated_text),
            );
        });

        if !state.ocr_latex_formula.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("公式 LaTeX").size(13.0).strong());
                if ui.add(compact_tonal_button("复制 LaTeX")).clicked() {
                    let _ = capture_win::copy_text(&state.ocr_latex_formula);
                    state.set_toast("✓ 已复制 LaTeX 公式");
                }
            });
            ui.add_space(4.0);
            ui.add_sized(
                [ui.available_width(), 52.0],
                egui::TextEdit::multiline(&mut state.ocr_latex_formula).code_editor(),
            );
        }
    });
}
