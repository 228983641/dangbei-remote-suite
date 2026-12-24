use std::path::PathBuf;

use eframe::egui::{self, RichText};
use ocr_engine::{ModelMirror, ModelStore};

use crate::ui::UiState;
use crate::ui::theme::{ACCENT_CYAN, STATUS_ERR, STATUS_OK, STATUS_WARN, TEXT_MUTED, card_frame};

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("原生截图与全局快捷键").size(15.5).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("置顶贴图").clicked() {
                    state.send_trigger_capture("pin");
                }
                if ui.button("截图翻译").clicked() {
                    state.send_trigger_capture("translate");
                }
                if ui.button("截图 OCR").clicked() {
                    state.send_trigger_capture("ocr");
                }
                if ui.add(crate::ui::theme::primary_button("区域截图")).clicked() {
                    state.send_trigger_capture("region");
                }
            });
        });
        ui.separator();

        egui::Grid::new("capture_cfg_grid")
            .num_columns(4)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label("区域截图热键:");
                ui.add_sized(
                    [130.0, 26.0],
                    egui::TextEdit::singleline(&mut state.config.capture.hotkey_region),
                );
                ui.label("截图 OCR 热键:");
                ui.add_sized(
                    [130.0, 26.0],
                    egui::TextEdit::singleline(&mut state.config.capture.hotkey_ocr),
                );
                ui.end_row();

                ui.label("截图翻译热键:");
                ui.add_sized(
                    [130.0, 26.0],
                    egui::TextEdit::singleline(&mut state.config.capture.hotkey_translate),
                );
                ui.label("截图保存目录:");
                ui.add_sized(
                    [260.0, 26.0],
                    egui::TextEdit::singleline(&mut state.config.capture.save_dir)
                        .hint_text("留空默认 Pictures\\DangbeiScreenshots"),
                );
                ui.end_row();
            });

        ui.horizontal(|ui| {
            ui.checkbox(&mut state.config.capture.auto_snap_windows, "自动吸附窗口边缘 (DWM)");
            ui.checkbox(&mut state.config.capture.copy_to_clipboard, "保存时同时复制 PNG 到剪贴板");
            if ui.button("保存截图设置").clicked() {
                let cap = state.config.capture.clone();
                state.send_config_patch(serde_json::json!({ "capture": cap }));
            }
        });
    });

    ui.add_space(8.0);

    ui.columns(2, |cols| {
        // Left: OCR Engine + RapidOCR PP-OCRv4 Model Downloader
        cols[0].vertical(|ui| {
            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new("离线 OCR 引擎 (PP-OCRv4 / WinRT)").size(15.0).strong());
                ui.separator();

                let store = ModelStore::from_ocr_config(&state.config.ocr);
                let missing = store.missing_files();
                if missing.is_empty() {
                    ui.colored_label(
                        STATUS_OK,
                        format!(
                            "✓ PP-OCRv4 + ONNX Runtime v1.22.0 已就绪 ({})",
                            store.model_dir().display()
                        ),
                    );
                } else {
                    ui.colored_label(
                        STATUS_WARN,
                        format!("尚未下载离线高精度模型，缺少: {}", missing.join(", ")),
                    );
                    ui.label(
                        RichText::new("提示：未下载前自动使用 Windows 内置 WinRT OCR 兜底。")
                            .color(TEXT_MUTED)
                            .small(),
                    );
                }

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label("引擎策略:");
                    for (val, label) in [
                        ("auto", "自动 (PP-OCRv4)"),
                        ("rapid_ocr_only", "仅 RapidOCR"),
                        ("winrt_only", "仅 WinRT"),
                    ] {
                        if crate::ui::theme::m3_filter_chip(
                            ui,
                            state.config.ocr.engine == val,
                            label,
                        )
                        .clicked()
                        {
                            state.config.ocr.engine = val.to_owned();
                        }
                    }
                });

                ui.horizontal(|ui| {
                    ui.label("闲置自动卸载 (--ocr-worker):");
                    let mut secs = state.config.ocr.idle_unload_secs as u32;
                    if ui.add(egui::Slider::new(&mut secs, 10..=600)).changed() {
                        state.config.ocr.idle_unload_secs = u64::from(secs);
                    }
                    ui.label("秒");
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label("下载源:");
                    if crate::ui::theme::m3_filter_chip(
                        ui,
                        state.config.ocr.model_mirror == "huggingface",
                        "HuggingFace",
                    )
                    .clicked()
                    {
                        state.config.ocr.model_mirror = "huggingface".to_owned();
                    }
                    if crate::ui::theme::m3_filter_chip(
                        ui,
                        state.config.ocr.model_mirror == "modelscope",
                        "ModelScope (国内加速)",
                    )
                    .clicked()
                    {
                        state.config.ocr.model_mirror = "modelscope".to_owned();
                    }
                });

                ui.horizontal(|ui| {
                    ui.checkbox(&mut state.config.ocr.auto_copy_text, "识别/翻译后自动复制文本");
                    if ui.button("保存 OCR 设置").clicked() {
                        let ocr = state.config.ocr.clone();
                        state.send_config_patch(serde_json::json!({ "ocr": ocr }));
                    }
                });

                ui.add_space(4.0);
                if state.model_downloading {
                    if let Some(p) = &state.model_progress {
                        let frac = p
                            .total_bytes
                            .filter(|&t| t > 0)
                            .map(|t| (p.downloaded_bytes as f32 / t as f32).clamp(0.0, 1.0))
                            .unwrap_or(0.0);
                        ui.add(
                            egui::ProgressBar::new(frac).text(format!(
                                "[{}/{}] {} ({:.1} MB)",
                                p.file_index + 1,
                                p.total_files,
                                p.file,
                                p.downloaded_bytes as f64 / (1024.0 * 1024.0)
                            )),
                        );
                    } else {
                        ui.label("正在连接下载源...");
                    }
                } else if ui.add(crate::ui::theme::primary_button("一键下载 PP-OCRv4 + ONNX Runtime v1.22.0")).clicked() {
                    let mirror = ModelMirror::parse(&state.config.ocr.model_mirror);
                    state.start_model_download(store, mirror);
                }

                if !state.model_download_msg.is_empty() {
                    ui.label(
                        RichText::new(&state.model_download_msg)
                            .color(ACCENT_CYAN)
                            .small(),
                    );
                }
            });
        });

        // Right: Translation Provider Configuration
        cols[1].vertical(|ui| {
            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new("翻译引擎配置 (Magpie / LLM / 免费兜底)").size(15.0).strong());
                ui.separator();

                ui.horizontal_wrapped(|ui| {
                    ui.label("路由模式:");
                    for (val, label) in [
                        ("auto", "自动"),
                        ("magpie", "Magpie 本地"),
                        ("llm", "OpenAI LLM"),
                        ("free", "免费兜底"),
                    ] {
                        if crate::ui::theme::m3_filter_chip(
                            ui,
                            state.config.translation.provider == val,
                            label,
                        )
                        .clicked()
                        {
                            state.config.translation.provider = val.to_owned();
                        }
                    }
                });

                egui::Grid::new("trans_cfg_grid")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("目标语言:");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.target_lang)
                                .desired_width(140.0),
                        );
                        ui.end_row();

                        ui.label("Magpie 地址:");
                        ui.add(
                            egui::TextEdit::singleline(
                                &mut state.config.translation.magpie_base_url,
                            )
                            .desired_width(240.0),
                        );
                        ui.end_row();

                        ui.label("Magpie 模型:");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.magpie_model)
                                .desired_width(240.0),
                        );
                        ui.end_row();

                        ui.label("LLM Base URL:");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.llm_base_url)
                                .desired_width(240.0),
                        );
                        ui.end_row();

                        ui.label("LLM API Key:");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.llm_api_key)
                                .password(true)
                                .desired_width(240.0),
                        );
                        ui.end_row();

                        ui.label("LLM 模型:");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.config.translation.llm_model)
                                .desired_width(240.0),
                        );
                        ui.end_row();
                    });

                ui.horizontal_wrapped(|ui| {
                    ui.label("免费兜底接口:");
                    if crate::ui::theme::m3_filter_chip(
                        ui,
                        state.config.translation.free_endpoint == "mymemory",
                        "MyMemory",
                    )
                    .clicked()
                    {
                        state.config.translation.free_endpoint = "mymemory".to_owned();
                    }
                    if crate::ui::theme::m3_filter_chip(
                        ui,
                        state.config.translation.free_endpoint == "google_gtx",
                        "Google GTX",
                    )
                    .clicked()
                    {
                        state.config.translation.free_endpoint = "google_gtx".to_owned();
                    }
                    ui.checkbox(&mut state.config.translation.fallback_to_free, "失败自动降级");
                });

                if ui.button("保存翻译设置").clicked() {
                    let tr = state.config.translation.clone();
                    state.send_config_patch(serde_json::json!({ "translation": tr }));
                }
            });
        });
    });

    ui.add_space(8.0);

    // Bottom: Live OCR & Translation Workbench
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("OCR 与翻译结果工作台").size(15.0).strong());
            if !state.ocr_meta_line.is_empty() {
                ui.label(RichText::new(&state.ocr_meta_line).color(ACCENT_CYAN).small());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("复制译文").clicked() && !state.ocr_translated_text.is_empty() {
                    let _ = capture_win::copy_text(&state.ocr_translated_text);
                }
                if ui.button("复制原文").clicked() && !state.ocr_source_text.is_empty() {
                    let _ = capture_win::copy_text(&state.ocr_source_text);
                }
                if ui.button("翻译当前原文").clicked() {
                    state.send_run_translate();
                }
                if ui.add(crate::ui::theme::primary_button("识别指定图片")).clicked() {
                    let path = PathBuf::from(state.ocr_test_image_path.trim());
                    if !path.as_os_str().is_empty() {
                        state.send_run_ocr(path.display().to_string());
                    }
                }
            });
        });

        ui.horizontal(|ui| {
            ui.label("测试图片路径:");
            ui.add(
                egui::TextEdit::singleline(&mut state.ocr_test_image_path)
                    .desired_width(420.0)
                    .hint_text("自动同步最近一次截图 (last_capture.png)，也可输入任意 PNG/JPG 路径"),
            );
            if ui.button("读取最新截图结果").clicked() {
                state.send_fetch_last_ocr();
            }
        });

        if !state.ocr_error.is_empty() {
            ui.colored_label(STATUS_ERR, &state.ocr_error);
        }

        ui.columns(2, |cols| {
            cols[0].label(RichText::new("识别原文").strong());
            cols[0].add_sized(
                [cols[0].available_width(), 130.0],
                egui::TextEdit::multiline(&mut state.ocr_source_text),
            );

            cols[1].label(RichText::new("翻译结果").strong());
            cols[1].add_sized(
                [cols[1].available_width(), 130.0],
                egui::TextEdit::multiline(&mut state.ocr_translated_text),
            );
        });
    });
}
