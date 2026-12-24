use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::Result;
use capture_win::{copy_text, ensure_per_monitor_dpi_aware, render_text_card};
use core_proto::config::AppConfig;
use eframe::egui::{self, CornerRadius, RichText};
use ocr_engine::{QrCodeResult, ocr_lines_to_csv, ocr_lines_to_markdown};
use translator::{TranslateRequest, TranslatorRouter};

use crate::bridge::LastOcrResult;
use crate::control_ipc::ControlPipeClient;
use crate::ui::theme::{
    self, ACCENT_CYAN, M3_HERO_BG, M3_HERO_SUB, M3_ON_PRIMARY_CONTAINER, M3_ON_SURFACE,
    M3_PRIMARY_CONTAINER, STATUS_ERR, STATUS_ERR_BG, STATUS_OK, STATUS_OK_BG, TEXT_MUTED,
    card_frame, compact_outlined_button, compact_tonal_button, m3_filter_chip, outlined_button,
    pill_badge, primary_button, tonal_button,
};

enum PopupEvt {
    TranslateOk {
        translated: String,
        provider: String,
        elapsed_ms: u64,
    },
    FormulaOk {
        latex: String,
        provider: String,
    },
    Error(String),
}

struct FloatingPopupApp {
    source_text: String,
    translated_text: String,
    latex_formula: String,
    qr_codes: Vec<QrCodeResult>,
    lines: Vec<ocr_engine::OcrLine>,
    image_path: String,
    provider: String,
    target_lang: String,
    meta_line: String,
    status_msg: String,
    error_msg: String,
    busy: bool,
    evt_tx: Sender<PopupEvt>,
    evt_rx: Receiver<PopupEvt>,
    pin_handles: Vec<capture_win::PinHandle>,
}

impl FloatingPopupApp {
    fn new(record: LastOcrResult, cfg: AppConfig) -> Self {
        let (evt_tx, evt_rx) = mpsc::channel();
        let meta_line = format!(
            "引擎: {} {} | 耗时: {} ms",
            if record.engine_used.is_empty() {
                "text"
            } else {
                &record.engine_used
            },
            if record.provider_used.is_empty() {
                String::new()
            } else {
                format!("· 翻译: {}", record.provider_used)
            },
            record.elapsed_ms
        );
        Self {
            source_text: record.source_text,
            translated_text: record.translated_text,
            latex_formula: record.latex_formula,
            qr_codes: record.qr_codes,
            lines: record.lines,
            image_path: record.image_path,
            provider: cfg.translation.provider,
            target_lang: cfg.translation.target_lang,
            meta_line,
            status_msg: String::new(),
            error_msg: String::new(),
            busy: false,
            evt_tx,
            evt_rx,
            pin_handles: Vec::new(),
        }
    }

    fn trigger_retranslate(&mut self, ctx: &egui::Context) {
        if self.source_text.trim().is_empty() {
            self.error_msg = "原文为空，无法翻译".to_owned();
            return;
        }
        self.busy = true;
        self.error_msg.clear();
        self.status_msg = "正在翻译...".to_owned();
        let text = self.source_text.clone();
        let provider = self.provider.clone();
        let target_lang = self.target_lang.clone();
        let tx = self.evt_tx.clone();
        let ctx_c = ctx.clone();

        thread::spawn(move || {
            let mut cfg = AppConfig::load_default();
            cfg.translation.provider = provider;
            cfg.translation.target_lang = target_lang.clone();
            let router = TranslatorRouter::from_config(&cfg.translation);
            let req = TranslateRequest::to_target(&text, &target_lang);
            let evt = match router.translate(&req) {
                Ok(tr) => PopupEvt::TranslateOk {
                    translated: tr.translated_text,
                    provider: tr.provider_used,
                    elapsed_ms: tr.elapsed_ms,
                },
                Err(e) => PopupEvt::Error(format!("翻译失败: {e}")),
            };
            let _ = tx.send(evt);
            ctx_c.request_repaint();
        });
    }

    fn trigger_formula_latex(&mut self, ctx: &egui::Context) {
        self.busy = true;
        self.error_msg.clear();
        self.status_msg = "正在识别数学公式为 LaTeX...".to_owned();
        let text = self.source_text.clone();
        let image_path = self.image_path.clone();
        let tx = self.evt_tx.clone();
        let ctx_c = ctx.clone();

        thread::spawn(move || {
            let client = ControlPipeClient::default();
            let opt_path = if image_path.trim().is_empty() {
                None
            } else {
                Some(image_path.as_str())
            };
            let res = client
                .run_formula_latex(opt_path, &text)
                .or_else(|_| {
                    let cfg = AppConfig::load_default();
                    let router = TranslatorRouter::from_config(&cfg.translation);
                    let png_bytes = opt_path.and_then(|p| std::fs::read(Path::new(p)).ok());
                    router
                        .recognize_formula_latex(png_bytes.as_deref(), &text)
                        .map_err(|e| anyhow::anyhow!("{e}"))
                });
            let evt = match res {
                Ok(r) => PopupEvt::FormulaOk {
                    latex: r.translated_text,
                    provider: r.provider_used,
                },
                Err(e) => PopupEvt::Error(format!("公式识别失败: {e}")),
            };
            let _ = tx.send(evt);
            ctx_c.request_repaint();
        });
    }
}

impl eframe::App for FloatingPopupApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        while let Ok(ev) = self.evt_rx.try_recv() {
            self.busy = false;
            match ev {
                PopupEvt::TranslateOk {
                    translated,
                    provider,
                    elapsed_ms,
                } => {
                    self.translated_text = translated;
                    self.meta_line = format!("翻译引擎: {provider} | 耗时: {elapsed_ms} ms");
                    self.status_msg = "✓ 翻译已更新".to_owned();
                    self.error_msg.clear();
                }
                PopupEvt::FormulaOk { latex, provider } => {
                    self.latex_formula = latex;
                    self.status_msg = format!("✓ LaTeX 公式识别完成 ({provider})");
                    self.error_msg.clear();
                }
                PopupEvt::Error(err) => {
                    self.error_msg = err;
                    self.status_msg.clear();
                }
            }
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(theme::M3_SURFACE)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
                // M3 Tonal Header Bar
                egui::Frame::NONE
                    .fill(M3_HERO_BG)
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new("识别与翻译浮窗")
                                        .size(16.0)
                                        .strong()
                                        .color(M3_ON_PRIMARY_CONTAINER),
                                );
                                ui.label(
                                    RichText::new(&self.meta_line)
                                        .size(11.5)
                                        .color(M3_HERO_SUB),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.add(outlined_button("Esc 关闭")).clicked() {
                                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                },
                            );
                        });
                    });

                ui.add_space(10.0);

                // Provider switcher + Target Lang + Re-translate
                ui.horizontal_wrapped(|ui| {
                    for (val, lbl) in [
                        ("auto", "自动"),
                        ("magpie", "Magpie"),
                        ("llm", "LLM"),
                        ("free", "免费"),
                    ] {
                        if m3_filter_chip(ui, self.provider == val, lbl).clicked() {
                            self.provider = val.to_owned();
                        }
                    }
                    ui.label(RichText::new("目标：").size(12.2).color(TEXT_MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.target_lang).desired_width(76.0),
                    );
                    if ui
                        .add_enabled(!self.busy, primary_button("重新翻译"))
                        .clicked()
                    {
                        self.trigger_retranslate(ui.ctx());
                    }
                });

                // QR Code results banner
                if !self.qr_codes.is_empty() {
                    ui.add_space(8.0);
                    egui::Frame::NONE
                        .fill(M3_PRIMARY_CONTAINER)
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            for (idx, qr) in self.qr_codes.iter().enumerate() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!("QR #{}: {}", idx + 1, qr.content))
                                            .size(12.5)
                                            .strong()
                                            .color(M3_ON_PRIMARY_CONTAINER),
                                    );
                                    if ui.add(compact_outlined_button("复制 QR")).clicked() {
                                        let _ = copy_text(&qr.content);
                                        self.status_msg = "✓ 已复制二维码内容".to_owned();
                                    }
                                    if qr.is_url
                                        && ui.add(compact_tonal_button("打开链接")).clicked()
                                    {
                                        open_url_in_browser(&qr.content);
                                    }
                                });
                            }
                        });
                }

                ui.add_space(10.0);

                // Main editable Source & Translation card
                card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.columns(2, |cols| {
                        cols[0].label(
                            RichText::new("原文（可编辑）")
                                .size(12.8)
                                .strong()
                                .color(M3_ON_SURFACE),
                        );
                        cols[0].add_space(4.0);
                        cols[0].add_sized(
                            [cols[0].available_width(), 165.0],
                            egui::TextEdit::multiline(&mut self.source_text),
                        );

                        cols[1].label(
                            RichText::new("译文")
                                .size(12.8)
                                .strong()
                                .color(ACCENT_CYAN),
                        );
                        cols[1].add_space(4.0);
                        cols[1].add_sized(
                            [cols[1].available_width(), 165.0],
                            egui::TextEdit::multiline(&mut self.translated_text),
                        );
                    });

                    if !self.latex_formula.is_empty() {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("LaTeX 公式").size(12.5).strong());
                            if ui.add(compact_tonal_button("复制 LaTeX")).clicked() {
                                let _ = copy_text(&self.latex_formula);
                                self.status_msg = "✓ 已复制 LaTeX 公式".to_owned();
                            }
                        });
                        ui.add_space(4.0);
                        ui.add_sized(
                            [ui.available_width(), 44.0],
                            egui::TextEdit::multiline(&mut self.latex_formula).code_editor(),
                        );
                    }
                });

                ui.add_space(10.0);

                // Bottom action strip
                ui.horizontal_wrapped(|ui| {
                    if ui.add(tonal_button("复制原文")).clicked() && !self.source_text.is_empty()
                    {
                        let _ = copy_text(&self.source_text);
                        self.status_msg = "✓ 已复制原文".to_owned();
                    }
                    if ui.add(primary_button("复制译文")).clicked()
                        && !self.translated_text.is_empty()
                    {
                        let _ = copy_text(&self.translated_text);
                        self.status_msg = "✓ 已复制译文".to_owned();
                    }
                    if ui.add(tonal_button("置顶文本")).clicked() {
                        let txt = if !self.translated_text.trim().is_empty() {
                            format!(
                                "{}\n---\n{}",
                                self.source_text.trim(),
                                self.translated_text.trim()
                            )
                        } else {
                            self.source_text.clone()
                        };
                        if ControlPipeClient::default().pin_text_card(&txt).is_ok() {
                            self.status_msg = "✓ 已置顶文本卡片（关闭浮窗后仍保留）".to_owned();
                            self.error_msg.clear();
                        } else if let Ok(card) = render_text_card(&txt)
                            && let Ok(h) = capture_win::spawn_pin_window(card)
                        {
                            self.pin_handles.push(h);
                            self.status_msg = "✓ 已置顶文本卡片".to_owned();
                            self.error_msg.clear();
                        } else {
                            self.error_msg = "置顶文本失败".to_owned();
                        }
                    }
                    if !self.lines.is_empty() {
                        if ui.add(compact_outlined_button("复制 Markdown 表格")).clicked() {
                            let md = ocr_lines_to_markdown(&self.lines);
                            let _ = copy_text(&md);
                            self.status_msg = "✓ 已复制 Markdown 表格".to_owned();
                        }
                        if ui.add(compact_outlined_button("复制 CSV")).clicked() {
                            let csv = ocr_lines_to_csv(&self.lines);
                            let _ = copy_text(&csv);
                            self.status_msg = "✓ 已复制 CSV 表格".to_owned();
                        }
                    }
                    if ui
                        .add_enabled(!self.busy, compact_outlined_button("公式转 LaTeX"))
                        .clicked()
                    {
                        self.trigger_formula_latex(ui.ctx());
                    }
                });

                if !self.status_msg.is_empty() {
                    ui.add_space(6.0);
                    pill_badge(ui, &self.status_msg, STATUS_OK, STATUS_OK_BG);
                }
                if !self.error_msg.is_empty() {
                    ui.add_space(6.0);
                    pill_badge(ui, &self.error_msg, STATUS_ERR, STATUS_ERR_BG);
                }
            });
    }
}

pub fn open_url_in_browser(url: &str) {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return;
    }
    let _ = std::process::Command::new("explorer.exe")
        .arg(trimmed)
        .spawn();
}

pub fn run_floating_popup(file_path: Option<&str>) -> Result<()> {
    ensure_per_monitor_dpi_aware();
    let path = file_path
        .map(PathBuf::from)
        .unwrap_or_else(LastOcrResult::default_path);
    let record = LastOcrResult::load_from(&path).unwrap_or_default();
    let cfg = AppConfig::load_default();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("当贝识别与翻译浮窗")
        .with_inner_size([580.0, 460.0])
        .with_min_inner_size([460.0, 340.0])
        .with_always_on_top();
    if let Some(icon) = crate::ui::load_window_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let _ = eframe::run_native(
        "当贝识别与翻译浮窗",
        options,
        Box::new(move |cc| {
            theme::install_system_cjk_fonts(&cc.egui_ctx);
            theme::apply_theme(&cc.egui_ctx);
            Ok(Box::new(FloatingPopupApp::new(record, cfg)))
        }),
    );

    Ok(())
}
