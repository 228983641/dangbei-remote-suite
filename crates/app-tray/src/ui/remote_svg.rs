use std::collections::HashMap;

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::ui::theme::{ACCENT_BLUE, ACCENT_CYAN, STATUS_WARN, TEXT_MUTED};

pub struct RemoteRenderOutput {
    pub clicked: Option<String>,
    pub hovered: Option<String>,
    pub anchors: HashMap<&'static str, Pos2>,
}

/// Draws a 1:1 white frosted Dangbei HBG RC physical remote with crisp vector icons
/// and returns clicked/hovered button IDs plus exact screen-space anchor coordinates
/// for Cubic Bezier leader lines.
pub fn draw_dangbei_remote(
    ui: &mut egui::Ui,
    selected_id: &str,
    hovered_card_id: Option<&str>,
    learning_id: Option<&str>,
) -> RemoteRenderOutput {
    let desired_size = Vec2::new(196.0, 468.0);
    let (rect, response) = ui.allocate_exact_size(desired_size, Sense::click());
    let painter = ui.painter();

    let cx = rect.center().x - 10.0;
    let body_w = 122.0;
    let body_h = 444.0;
    let body_rect = Rect::from_center_size(Pos2::new(cx, rect.center().y), Vec2::new(body_w, body_h));

    // Soft layered drop shadow (matching original white Dangbei remote)
    painter.rect_filled(
        body_rect.translate(Vec2::new(0.0, 6.0)),
        CornerRadius::same(30),
        Color32::from_rgba_unmultiplied(15, 23, 42, 22),
    );
    painter.rect_filled(
        body_rect.translate(Vec2::new(0.0, 2.0)),
        CornerRadius::same(30),
        Color32::from_rgba_unmultiplied(15, 23, 42, 14),
    );

    // Sleek matte white/pearl remote body
    painter.rect_filled(body_rect, CornerRadius::same(28), Color32::from_rgb(252, 253, 255));
    painter.rect_stroke(
        body_rect,
        CornerRadius::same(28),
        Stroke::new(1.5, Color32::from_rgb(218, 226, 238)),
        egui::StrokeKind::Inside,
    );

    // Top microphone pinhole
    painter.circle_filled(
        Pos2::new(cx, body_rect.top() + 17.0),
        2.6,
        Color32::from_rgb(148, 163, 184),
    );

    let click_pos = if response.clicked() {
        response.interact_pointer_pos()
    } else {
        None
    };
    let hover_pos = response.hover_pos();

    let mut clicked: Option<String> = None;
    let mut hovered_btn: Option<String> = None;
    let mut anchors: HashMap<&'static str, Pos2> = HashMap::with_capacity(14);

    let is_highlighted = |id: &str| -> bool {
        selected_id == id || hovered_card_id == Some(id)
    };

    let mut draw_circle_btn = |id: &'static str,
                               center: Pos2,
                               radius: f32,
                               fill: Color32,
                               text_col: Color32,
                               label: &str| {
        anchors.insert(id, center);
        let is_hov = hover_pos.map(|p| p.distance(center) <= radius).unwrap_or(false);
        if is_hov {
            hovered_btn = Some(id.to_owned());
        }
        let is_sel = is_highlighted(id);
        let is_learn = learning_id == Some(id);

        let stroke = if is_learn {
            Stroke::new(2.4, STATUS_WARN)
        } else if is_sel {
            Stroke::new(2.2, ACCENT_CYAN)
        } else if is_hov {
            Stroke::new(1.8, ACCENT_BLUE)
        } else {
            Stroke::new(1.0, Color32::from_rgb(203, 213, 225))
        };

        let bg = if is_sel || is_hov {
            if fill == Color32::from_rgb(241, 245, 249) {
                Color32::from_rgb(232, 240, 254)
            } else {
                fill
            }
        } else {
            fill
        };

        painter.circle_filled(center, radius, bg);
        painter.circle_stroke(center, radius, stroke);
        if !label.is_empty() {
            painter.text(
                center,
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(11.0),
                text_col,
            );
        }

        if let Some(cp) = click_pos {
            if cp.distance(center) <= radius {
                clicked = Some(id.to_owned());
            }
        }
    };

    let btn_light = Color32::from_rgb(241, 245, 249);
    let icon_dark = Color32::from_rgb(51, 65, 85);

    // 1. Power (left top) with vector power symbol
    let power_c = Pos2::new(cx - 28.0, body_rect.top() + 52.0);
    draw_circle_btn("power", power_c, 15.0, Color32::from_rgb(254, 242, 242), Color32::from_rgb(220, 38, 38), "");
    // Paint crisp power glyph
    painter.circle_stroke(power_c + Vec2::new(0.0, 1.0), 5.5, Stroke::new(1.6, Color32::from_rgb(220, 38, 38)));
    painter.line_segment(
        [power_c + Vec2::new(0.0, -6.5), power_c + Vec2::new(0.0, 0.5)],
        Stroke::new(1.8, Color32::from_rgb(220, 38, 38)),
    );

    // 2. Voice (right top) with vector mic icon
    let voice_c = Pos2::new(cx + 28.0, body_rect.top() + 52.0);
    draw_circle_btn("voice", voice_c, 15.0, Color32::from_rgb(239, 246, 255), ACCENT_CYAN, "");
    painter.rect_filled(
        Rect::from_center_size(voice_c + Vec2::new(0.0, -2.0), Vec2::new(5.5, 8.5)),
        CornerRadius::same(3),
        ACCENT_CYAN,
    );
    painter.line_segment(
        [voice_c + Vec2::new(0.0, 3.0), voice_c + Vec2::new(0.0, 6.5)],
        Stroke::new(1.6, ACCENT_CYAN),
    );
    painter.line_segment(
        [voice_c + Vec2::new(-3.5, 6.5), voice_c + Vec2::new(3.5, 6.5)],
        Stroke::new(1.6, ACCENT_CYAN),
    );

    // 3. D-Pad ring + Up / Down / Left / Right / OK
    let dpad_c = Pos2::new(cx, body_rect.top() + 144.0);
    painter.circle_filled(dpad_c, 47.0, Color32::from_rgb(241, 245, 249));
    painter.circle_stroke(dpad_c, 47.0, Stroke::new(1.2, Color32::from_rgb(203, 213, 225)));

    draw_circle_btn("up", dpad_c + Vec2::new(0.0, -31.0), 12.5, Color32::WHITE, icon_dark, "▲");
    draw_circle_btn("down", dpad_c + Vec2::new(0.0, 31.0), 12.5, Color32::WHITE, icon_dark, "▼");
    draw_circle_btn("left", dpad_c + Vec2::new(-31.0, 0.0), 12.5, Color32::WHITE, icon_dark, "◀");
    draw_circle_btn("right", dpad_c + Vec2::new(31.0, 0.0), 12.5, Color32::WHITE, icon_dark, "▶");
    draw_circle_btn("ok", dpad_c, 17.5, ACCENT_CYAN, Color32::WHITE, "OK");

    // 4. Back (center below D-pad)
    let back_c = Pos2::new(cx, body_rect.top() + 225.0);
    draw_circle_btn("back", back_c, 14.5, btn_light, icon_dark, "←");

    // 5. Home (left) & Menu (right) with crisp vector icons
    let home_c = Pos2::new(cx - 28.0, body_rect.top() + 267.0);
    draw_circle_btn("home", home_c, 14.5, btn_light, icon_dark, "");
    // Vector house roof + body
    let h_roof = [
        home_c + Vec2::new(-6.0, 0.0),
        home_c + Vec2::new(0.0, -5.5),
        home_c + Vec2::new(6.0, 0.0),
    ];
    painter.line_segment([h_roof[0], h_roof[1]], Stroke::new(1.6, icon_dark));
    painter.line_segment([h_roof[1], h_roof[2]], Stroke::new(1.6, icon_dark));
    painter.rect_stroke(
        Rect::from_center_size(home_c + Vec2::new(0.0, 3.0), Vec2::new(8.0, 5.5)),
        CornerRadius::same(1),
        Stroke::new(1.4, icon_dark),
        egui::StrokeKind::Inside,
    );

    let menu_c = Pos2::new(cx + 28.0, body_rect.top() + 267.0);
    draw_circle_btn("menu", menu_c, 14.5, btn_light, icon_dark, "");
    for dy in [-3.5_f32, 0.0, 3.5] {
        painter.line_segment(
            [menu_c + Vec2::new(-5.0, dy), menu_c + Vec2::new(5.0, dy)],
            Stroke::new(1.6, icon_dark),
        );
    }

    // 6. Volume rocker (+ / -) & Side buttons
    drop(draw_circle_btn);
    let mut draw_rect_btn = |id: &'static str,
                             r: Rect,
                             round: u8,
                             fill: Color32,
                             text_col: Color32,
                             label: &str,
                             anchor_override: Option<Pos2>| {
        anchors.insert(id, anchor_override.unwrap_or_else(|| r.center()));
        let is_hov = hover_pos.map(|p| r.contains(p)).unwrap_or(false);
        if is_hov {
            hovered_btn = Some(id.to_owned());
        }
        let is_sel = is_highlighted(id);
        let is_learn = learning_id == Some(id);

        let stroke = if is_learn {
            Stroke::new(2.4, STATUS_WARN)
        } else if is_sel {
            Stroke::new(2.2, ACCENT_CYAN)
        } else if is_hov {
            Stroke::new(1.6, ACCENT_BLUE)
        } else {
            Stroke::new(1.0, Color32::from_rgb(203, 213, 225))
        };

        painter.rect_filled(r, CornerRadius::same(round), fill);
        painter.rect_stroke(r, CornerRadius::same(round), stroke, egui::StrokeKind::Middle);
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.0),
            text_col,
        );

        if let Some(cp) = click_pos {
            if r.contains(cp) {
                clicked = Some(id.to_owned());
            }
        }
    };

    let vol_up_rect = Rect::from_center_size(
        Pos2::new(cx, body_rect.top() + 324.0),
        Vec2::new(42.0, 28.0),
    );
    draw_rect_btn("vol_up", vol_up_rect, 9, btn_light, icon_dark, "Vol +", None);

    let vol_dn_rect = Rect::from_center_size(
        Pos2::new(cx, body_rect.top() + 357.0),
        Vec2::new(42.0, 28.0),
    );
    draw_rect_btn("vol_down", vol_dn_rect, 9, btn_light, icon_dark, "Vol -", None);

    // 7. Side Red & Side White buttons protruding on right edge
    let side_x = body_rect.right() + 11.0;
    let red_rect = Rect::from_center_size(Pos2::new(side_x, body_rect.top() + 186.0), Vec2::new(20.0, 48.0));
    draw_rect_btn(
        "side_red",
        red_rect,
        6,
        Color32::from_rgb(239, 68, 68),
        Color32::WHITE,
        "红",
        Some(Pos2::new(red_rect.right(), red_rect.center().y)),
    );

    let white_rect = Rect::from_center_size(Pos2::new(side_x, body_rect.top() + 244.0), Vec2::new(20.0, 44.0));
    draw_rect_btn(
        "side_white",
        white_rect,
        6,
        Color32::from_rgb(226, 232, 240),
        icon_dark,
        "白",
        Some(Pos2::new(white_rect.right(), white_rect.center().y)),
    );

    // Subtle brand mark at bottom of remote
    painter.text(
        Pos2::new(cx, body_rect.bottom() - 28.0),
        Align2::CENTER_CENTER,
        "Dangbei",
        FontId::proportional(11.5),
        TEXT_MUTED,
    );

    RemoteRenderOutput {
        clicked,
        hovered: hovered_btn,
        anchors,
    }
}
