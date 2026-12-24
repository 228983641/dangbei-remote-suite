use std::path::Path;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, RichText, Shadow, Stroke,
};

// ============================================================================
// Google Material Design 3 (Material You) — Light Baseline Tonal Color System
// ============================================================================
pub const M3_SURFACE: Color32 = Color32::from_rgb(248, 249, 253); // #F8F9FD
pub const M3_SURFACE_LOWEST: Color32 = Color32::from_rgb(255, 255, 255); // #FFFFFF
pub const M3_SURFACE_LOW: Color32 = Color32::from_rgb(243, 246, 252); // #F3F6FC (Nav Rail / Filled Card)
pub const M3_SURFACE_CONTAINER: Color32 = Color32::from_rgb(237, 242, 250); // #EDF2FA
pub const M3_SURFACE_HIGH: Color32 = Color32::from_rgb(227, 234, 245); // #E3EAF5

pub const M3_PRIMARY: Color32 = Color32::from_rgb(11, 87, 208); // #0B57D0 (Google M3 Blue)
pub const M3_PRIMARY_HOVER: Color32 = Color32::from_rgb(8, 66, 160);
pub const M3_PRIMARY_CONTAINER: Color32 = Color32::from_rgb(211, 227, 253); // #D3E3FD (Signature M3 Pill)
pub const M3_ON_PRIMARY_CONTAINER: Color32 = Color32::from_rgb(4, 30, 73); // #041E49
pub const M3_HERO_BG: Color32 = Color32::from_rgb(232, 240, 254); // #E8F0FE (M3 Tonal Page Header)
pub const M3_HERO_SUB: Color32 = Color32::from_rgb(41, 68, 112);

pub const SECTION_GAP: f32 = 14.0;

#[allow(dead_code)]
pub const M3_SECONDARY_CONTAINER: Color32 = Color32::from_rgb(194, 231, 255); // #C2E7FF
#[allow(dead_code)]
pub const M3_ON_SECONDARY_CONTAINER: Color32 = Color32::from_rgb(0, 29, 53); // #001D35

#[allow(dead_code)]
pub const M3_OUTLINE: Color32 = Color32::from_rgb(116, 119, 127); // #74777F
pub const M3_OUTLINE_VARIANT: Color32 = Color32::from_rgb(214, 220, 232); // #D6DCE8

pub const M3_ON_SURFACE: Color32 = Color32::from_rgb(31, 31, 31); // #1F1F1F
pub const M3_ON_SURFACE_VARIANT: Color32 = Color32::from_rgb(95, 99, 104); // #5F6368

// Legacy semantic aliases kept for smooth cross-module compatibility
pub const BG_PRIMARY: Color32 = M3_SURFACE;
pub const BG_CARD: Color32 = M3_SURFACE_LOWEST;
pub const BG_ELEVATED: Color32 = M3_SURFACE_CONTAINER;
pub const BORDER_SUBTLE: Color32 = M3_OUTLINE_VARIANT;
#[allow(dead_code)]
pub const BORDER_STRONG: Color32 = Color32::from_rgb(196, 199, 208);

pub const ACCENT_CYAN: Color32 = M3_PRIMARY;
pub const ACCENT_BLUE: Color32 = M3_PRIMARY_HOVER;
pub const ACCENT_SOFT: Color32 = M3_PRIMARY_CONTAINER;

pub const STATUS_OK: Color32 = Color32::from_rgb(20, 108, 46); // M3 Green #146C2E
pub const STATUS_OK_BG: Color32 = Color32::from_rgb(230, 244, 234); // #E6F4EA
pub const STATUS_WARN: Color32 = Color32::from_rgb(176, 96, 0); // M3 Amber #B06000
pub const STATUS_WARN_BG: Color32 = Color32::from_rgb(254, 247, 224); // #FEF7E0
pub const STATUS_ERR: Color32 = Color32::from_rgb(179, 38, 30); // M3 Error #B3261E
pub const STATUS_ERR_BG: Color32 = Color32::from_rgb(252, 232, 230); // #FCE8E6

pub const TEXT_PRIMARY: Color32 = M3_ON_SURFACE;
pub const TEXT_MUTED: Color32 = M3_ON_SURFACE_VARIANT;

pub fn install_system_cjk_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
    ];

    for path_str in candidates {
        let path = Path::new(path_str);
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("win_cjk".to_owned(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "win_cjk".to_owned());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("win_cjk".to_owned());
            break;
        }
    }

    ctx.set_fonts(fonts);
}

pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::light();
    visuals.window_fill = M3_SURFACE;
    visuals.panel_fill = M3_SURFACE;
    visuals.faint_bg_color = M3_SURFACE_LOW;
    visuals.extreme_bg_color = M3_SURFACE_LOWEST;
    visuals.override_text_color = Some(M3_ON_SURFACE);

    // M3 Non-interactive
    visuals.widgets.noninteractive.bg_fill = M3_SURFACE_LOWEST;
    visuals.widgets.noninteractive.weak_bg_fill = M3_SURFACE_CONTAINER;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, M3_OUTLINE_VARIANT);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, M3_ON_SURFACE);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(12);

    // M3 Outlined Text Fields & base controls (8px radius per M3 spec; pill buttons override to 20px)
    visuals.widgets.inactive.bg_fill = M3_SURFACE_CONTAINER;
    visuals.widgets.inactive.weak_bg_fill = M3_SURFACE_LOWEST;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, M3_OUTLINE_VARIANT);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, M3_ON_SURFACE);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    // M3 Hovered state layer (8% primary tint)
    visuals.widgets.hovered.bg_fill = M3_SURFACE_HIGH;
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(232, 240, 254);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, M3_PRIMARY);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, M3_ON_PRIMARY_CONTAINER);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    // M3 Pressed / Active state (keep dark fg_stroke so RichText::strong() stays legible!)
    visuals.widgets.active.bg_fill = M3_PRIMARY_CONTAINER;
    visuals.widgets.active.weak_bg_fill = M3_PRIMARY_CONTAINER;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2, M3_PRIMARY);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, M3_ON_SURFACE);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    // M3 Selection / Filter Chip selected tint
    visuals.selection.bg_fill = M3_PRIMARY_CONTAINER;
    visuals.selection.stroke = Stroke::new(1.2, M3_PRIMARY);

    visuals.window_corner_radius = CornerRadius::same(16);
    visuals.menu_corner_radius = CornerRadius::same(12);
    visuals.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(15, 23, 42, 26),
    };

    ctx.set_theme(egui::Theme::Light);
    ctx.set_visuals_of(egui::Theme::Light, visuals.clone());
    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        style.spacing.button_padding = egui::vec2(16.0, 8.0);
        style.spacing.interact_size = egui::vec2(40.0, 32.0);
        style.spacing.combo_height = 280.0;
    });
}

/// M3 Elevated / Outlined Card (16px corner radius, Level-1 subtle shadow)
pub fn card_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(M3_SURFACE_LOWEST)
        .stroke(Stroke::new(1.0, M3_OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(16))
        .shadow(Shadow {
            offset: [0, 1],
            blur: 4,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(15, 23, 42, 12),
        })
        .inner_margin(egui::Margin::same(20))
}

/// M3 Filled Surface Card (tonal container, zero border)
pub fn m3_filled_card() -> egui::Frame {
    egui::Frame::NONE
        .fill(M3_SURFACE_LOW)
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::symmetric(18, 14))
}

/// M3 Assist / Status Pill Badge
pub fn pill_badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(fg).size(12.2).strong());
        });
}

pub fn status_badge(ui: &mut egui::Ui, ok: bool, ok_text: &str, bad_text: &str) {
    if ok {
        pill_badge(ui, ok_text, STATUS_OK, STATUS_OK_BG);
    } else {
        pill_badge(ui, bad_text, STATUS_WARN, STATUS_WARN_BG);
    }
}

/// M3 Filled Button (Full Pill, Primary Blue)
pub fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(Color32::WHITE).size(13.0).strong())
        .fill(M3_PRIMARY)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(20))
        .min_size(egui::vec2(0.0, 32.0))
}

/// M3 Filled Tonal Button (Full Pill, Primary Container)
pub fn tonal_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(text)
            .color(M3_ON_PRIMARY_CONTAINER)
            .size(13.0)
            .strong(),
    )
    .fill(M3_PRIMARY_CONTAINER)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(20))
    .min_size(egui::vec2(0.0, 32.0))
}

/// M3 Outlined Button (Full Pill, White Surface + Subtle Outline)
pub fn outlined_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(M3_ON_SURFACE).size(12.8))
        .fill(M3_SURFACE_LOWEST)
        .stroke(Stroke::new(1.0, M3_OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(20))
        .min_size(egui::vec2(0.0, 32.0))
}

/// M3 Compact Tonal Button (for dense toolbars & quick grids)
pub fn compact_tonal_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(text)
            .color(M3_ON_PRIMARY_CONTAINER)
            .size(12.2)
            .strong(),
    )
    .fill(M3_PRIMARY_CONTAINER)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(16))
    .min_size(egui::vec2(0.0, 28.0))
}

/// M3 Compact Outlined Button (for dense toolbars & quick grids)
pub fn compact_outlined_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(M3_ON_SURFACE).size(12.2))
        .fill(M3_SURFACE_LOWEST)
        .stroke(Stroke::new(1.0, M3_OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(16))
        .min_size(egui::vec2(0.0, 28.0))
}

/// M3 Error Tonal Button (Full Pill, Error Container)
pub fn danger_soft_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(STATUS_ERR).size(13.0).strong())
        .fill(STATUS_ERR_BG)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(20))
        .min_size(egui::vec2(0.0, 32.0))
}

/// Unified M3 Tonal Page Header Banner used across all 5 tabs for cohesive visual hierarchy.
pub fn page_header_banner(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    badge: Option<(&str, Color32, Color32)>,
    add_right: impl FnOnce(&mut egui::Ui),
) {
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
                            RichText::new(title)
                                .size(19.0)
                                .strong()
                                .color(M3_ON_PRIMARY_CONTAINER),
                        );
                        if let Some((btxt, bfg, bbg)) = badge {
                            ui.add_space(4.0);
                            pill_badge(ui, btxt, bfg, bbg);
                        }
                    });
                    ui.label(RichText::new(subtitle).size(12.3).color(M3_HERO_SUB));
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    add_right(ui);
                });
            });
        });
}

/// Unified M3 Alert / Status Banner (Warning or Error)
pub fn alert_banner(ui: &mut egui::Ui, is_error: bool, text: &str) {
    let (fg, bg) = if is_error {
        (STATUS_ERR, STATUS_ERR_BG)
    } else {
        (STATUS_WARN, STATUS_WARN_BG)
    };
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(text).color(fg).size(12.5).strong());
        });
}

/// M3 Filter Chip (8px rounded rectangle, tonal fill + checkmark when selected)
pub fn m3_filter_chip(ui: &mut egui::Ui, selected: bool, label: &str) -> egui::Response {
    let text = if selected {
        format!("✓ {label}")
    } else {
        label.to_owned()
    };
    let btn = if selected {
        egui::Button::new(
            RichText::new(text)
                .color(M3_ON_PRIMARY_CONTAINER)
                .size(12.5)
                .strong(),
        )
        .fill(M3_PRIMARY_CONTAINER)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
    } else {
        egui::Button::new(RichText::new(text).color(M3_ON_SURFACE_VARIANT).size(12.5))
            .fill(M3_SURFACE_LOWEST)
            .stroke(Stroke::new(1.0, M3_OUTLINE_VARIANT))
            .corner_radius(CornerRadius::same(8))
    };
    ui.add(btn)
}

/// Floating M3 Inverse-Surface Snackbar (bottom-center overlay, zero layout shift)
pub fn show_snackbar(ctx: &egui::Context, text: &str) {
    if text.is_empty() {
        return;
    }
    egui::Area::new(egui::Id::unique("m3_floating_snackbar"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -18.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(Color32::from_rgb(43, 48, 58))
                .corner_radius(CornerRadius::same(12))
                .shadow(Shadow {
                    offset: [0, 4],
                    blur: 14,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(0, 0, 0, 45),
                })
                .inner_margin(egui::Margin::symmetric(18, 10))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(text)
                            .color(Color32::from_rgb(241, 245, 249))
                            .size(12.8)
                            .strong(),
                    );
                });
        });
}
