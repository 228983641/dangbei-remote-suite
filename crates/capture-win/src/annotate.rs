use crate::CapturedImage;

/// Pure-Rust annotation primitives rendered in image-local pixel coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Annotation {
    Rect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        stroke_width: u32,
        color: [u8; 4],
    },
    Ellipse {
        cx: i32,
        cy: i32,
        rx: i32,
        ry: i32,
        stroke_width: u32,
        color: [u8; 4],
    },
    Arrow {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        stroke_width: u32,
        color: [u8; 4],
    },
    Freehand {
        points: Vec<(i32, i32)>,
        stroke_width: u32,
        color: [u8; 4],
    },
    Highlight {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        color: [u8; 4],
    },
    Mosaic {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        block_size: u32,
    },
    Text {
        x: i32,
        y: i32,
        font_size: u32,
        color: [u8; 4],
        text: String,
    },
    StepBadge {
        cx: i32,
        cy: i32,
        radius: u32,
        number: u32,
        color: [u8; 4],
    },
}

#[derive(Debug, Clone, Default)]
pub struct AnnotationStack {
    items: Vec<Annotation>,
    redo_stack: Vec<Annotation>,
}

impl AnnotationStack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, ann: Annotation) {
        self.items.push(ann);
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> Option<Annotation> {
        let item = self.items.pop()?;
        self.redo_stack.push(item.clone());
        Some(item)
    }

    pub fn redo(&mut self) -> Option<Annotation> {
        let item = self.redo_stack.pop()?;
        self.items.push(item.clone());
        Some(item)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.redo_stack.clear();
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn can_undo(&self) -> bool {
        !self.items.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn items(&self) -> &[Annotation] {
        &self.items
    }

    pub fn render_onto(&self, base: &CapturedImage) -> CapturedImage {
        let mut out = base.clone();
        for ann in &self.items {
            rasterize_annotation(&mut out, ann);
        }
        out
    }
}

pub fn rasterize_annotation(img: &mut CapturedImage, ann: &Annotation) {
    match ann {
        Annotation::Rect {
            x,
            y,
            w,
            h,
            stroke_width,
            color,
        } => {
            let (left, top, right, bottom) = normalize_xywh(*x, *y, *w, *h);
            if right <= left || bottom <= top {
                return;
            }
            let sw = (*stroke_width).max(1) as i32;
            fill_rect(img, left, top, right, (top + sw).min(bottom), *color);
            fill_rect(img, left, (bottom - sw).max(top), right, bottom, *color);
            fill_rect(img, left, top, (left + sw).min(right), bottom, *color);
            fill_rect(img, (right - sw).max(left), top, right, bottom, *color);
        }
        Annotation::Ellipse {
            cx,
            cy,
            rx,
            ry,
            stroke_width,
            color,
        } => {
            let rx = rx.abs();
            let ry = ry.abs();
            if rx == 0 || ry == 0 {
                return;
            }
            let sw = (*stroke_width).max(1) as f64;
            let half_sw = (sw * 0.5).max(0.6);
            let min_x = (*cx - rx - sw as i32 - 1).max(0);
            let max_x = (*cx + rx + sw as i32 + 1).min(img.width as i32 - 1);
            let min_y = (*cy - ry - sw as i32 - 1).max(0);
            let max_y = (*cy + ry + sw as i32 + 1).min(img.height as i32 - 1);
            let rx_f = rx as f64;
            let ry_f = ry as f64;

            for py in min_y..=max_y {
                for px in min_x..=max_x {
                    let dx = (px - *cx) as f64;
                    let dy = (py - *cy) as f64;
                    let norm = ((dx / rx_f).powi(2) + (dy / ry_f).powi(2)).sqrt();
                    if norm > 1e-6 {
                        // Approximate radial pixel distance to ellipse boundary.
                        let dist = ((norm - 1.0) / norm) * (dx * dx + dy * dy).sqrt();
                        if dist.abs() <= half_sw {
                            blend_pixel(img, px, py, *color);
                        }
                    }
                }
            }
        }
        Annotation::Arrow {
            x1,
            y1,
            x2,
            y2,
            stroke_width,
            color,
        } => {
            let sw = (*stroke_width).max(1) as f32;
            let radius = (sw * 0.5).max(0.8);
            let dx = (*x2 - *x1) as f32;
            let dy = (*y2 - *y1) as f32;
            let len = (dx * dx + dy * dy).sqrt();
            if len < 0.5 {
                draw_disc(img, *x1, *y1, radius, *color);
                return;
            }
            let ux = dx / len;
            let uy = dy / len;
            let head_len = (sw * 4.0 + 10.0).min(len * 0.45).max(6.0);
            let head_half_w = head_len * 0.48;

            // Shaft stops slightly inside arrowhead base.
            let shaft_end_x = *x2 as f32 - ux * (head_len * 0.65);
            let shaft_end_y = *y2 as f32 - uy * (head_len * 0.65);
            draw_thick_segment(
                img,
                *x1 as f32,
                *y1 as f32,
                shaft_end_x,
                shaft_end_y,
                radius,
                *color,
            );

            // Filled triangular arrowhead.
            let base_x = *x2 as f32 - ux * head_len;
            let base_y = *y2 as f32 - uy * head_len;
            let px = -uy;
            let py = ux;
            let p_tip = (*x2 as f32, *y2 as f32);
            let p_left = (base_x + px * head_half_w, base_y + py * head_half_w);
            let p_right = (base_x - px * head_half_w, base_y - py * head_half_w);
            fill_triangle(img, p_tip, p_left, p_right, *color);
        }
        Annotation::Freehand {
            points,
            stroke_width,
            color,
        } => {
            if points.is_empty() {
                return;
            }
            let radius = ((*stroke_width).max(1) as f32 * 0.5).max(0.8);
            if points.len() == 1 {
                draw_disc(img, points[0].0, points[0].1, radius, *color);
                return;
            }
            for win in points.windows(2) {
                draw_thick_segment(
                    img,
                    win[0].0 as f32,
                    win[0].1 as f32,
                    win[1].0 as f32,
                    win[1].1 as f32,
                    radius,
                    *color,
                );
            }
        }
        Annotation::Highlight { x, y, w, h, color } => {
            let (left, top, right, bottom) = normalize_xywh(*x, *y, *w, *h);
            let mut c = *color;
            if c[3] == 255 {
                c[3] = 100;
            }
            fill_rect(img, left, top, right, bottom, c);
        }
        Annotation::Mosaic {
            x,
            y,
            w,
            h,
            block_size,
        } => {
            let (left, top, right, bottom) = normalize_xywh(*x, *y, *w, *h);
            let left = left.max(0);
            let top = top.max(0);
            let right = right.min(img.width as i32);
            let bottom = bottom.min(img.height as i32);
            if right <= left || bottom <= top {
                return;
            }
            let bs = (*block_size).max(2) as i32;
            let mut by = top;
            while by < bottom {
                let block_bottom = (by + bs).min(bottom);
                let mut bx = left;
                while bx < right {
                    let block_right = (bx + bs).min(right);
                    let mut sum_r = 0u64;
                    let mut sum_g = 0u64;
                    let mut sum_b = 0u64;
                    let mut count = 0u64;
                    for py in by..block_bottom {
                        for px in bx..block_right {
                            let idx = ((py as usize) * (img.width as usize) + (px as usize)) * 4;
                            sum_r += img.rgba[idx] as u64;
                            sum_g += img.rgba[idx + 1] as u64;
                            sum_b += img.rgba[idx + 2] as u64;
                            count += 1;
                        }
                    }
                    if count > 0 {
                        let avg = [
                            (sum_r / count) as u8,
                            (sum_g / count) as u8,
                            (sum_b / count) as u8,
                            255,
                        ];
                        for py in by..block_bottom {
                            for px in bx..block_right {
                                let idx =
                                    ((py as usize) * (img.width as usize) + (px as usize)) * 4;
                                img.rgba[idx..idx + 4].copy_from_slice(&avg);
                            }
                        }
                    }
                    bx += bs;
                }
                by += bs;
            }
        }
        Annotation::Text {
            x,
            y,
            font_size,
            color,
            text,
        } => {
            draw_bitmap_text(img, *x, *y, *font_size, *color, text);
        }
        Annotation::StepBadge {
            cx,
            cy,
            radius,
            number,
            color,
        } => {
            let r = (*radius).max(8) as f32;
            draw_disc(img, *cx, *cy, r + 1.5, [255, 255, 255, color[3]]);
            draw_disc(img, *cx, *cy, r, *color);
            let label = number.to_string();
            let scale = ((r * 1.1) / 7.0).floor().max(1.0) as i32;
            let text_w = (label.len() as i32) * 6 * scale - scale;
            let text_h = 7 * scale;
            draw_bitmap_text_scaled(
                img,
                *cx - text_w / 2,
                *cy - text_h / 2,
                scale,
                [255, 255, 255, 255],
                &label,
            );
        }
    }
}

fn normalize_xywh(x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
    let x2 = x.saturating_add(w);
    let y2 = y.saturating_add(h);
    (x.min(x2), y.min(y2), x.max(x2), y.max(y2))
}

fn fill_rect(img: &mut CapturedImage, left: i32, top: i32, right: i32, bottom: i32, color: [u8; 4]) {
    let l = left.max(0);
    let t = top.max(0);
    let r = right.min(img.width as i32);
    let b = bottom.min(img.height as i32);
    if r <= l || b <= t {
        return;
    }
    for py in t..b {
        for px in l..r {
            blend_pixel(img, px, py, color);
        }
    }
}

fn draw_disc(img: &mut CapturedImage, cx: i32, cy: i32, radius: f32, color: [u8; 4]) {
    let r_ceil = radius.ceil() as i32;
    let r_sq = radius * radius;
    let min_x = (cx - r_ceil).max(0);
    let max_x = (cx + r_ceil).min(img.width as i32 - 1);
    let min_y = (cy - r_ceil).max(0);
    let max_y = (cy + r_ceil).min(img.height as i32 - 1);

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let dx = (px - cx) as f32;
            let dy = (py - cy) as f32;
            if dx * dx + dy * dy <= r_sq {
                blend_pixel(img, px, py, color);
            }
        }
    }
}

fn draw_thick_segment(
    img: &mut CapturedImage,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    radius: f32,
    color: [u8; 4],
) {
    let min_x = (x1.min(x2) - radius - 1.0).floor().max(0.0) as i32;
    let max_x = (x1.max(x2) + radius + 1.0)
        .ceil()
        .min((img.width as i32 - 1) as f32) as i32;
    let min_y = (y1.min(y2) - radius - 1.0).floor().max(0.0) as i32;
    let max_y = (y1.max(y2) + radius + 1.0)
        .ceil()
        .min((img.height as i32 - 1) as f32) as i32;

    let vx = x2 - x1;
    let vy = y2 - y1;
    let v_len_sq = vx * vx + vy * vy;
    let r_sq = radius * radius;

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let wx = px as f32 - x1;
            let wy = py as f32 - y1;
            let t = if v_len_sq > 1e-6 {
                ((wx * vx + wy * vy) / v_len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = x1 + t * vx;
            let cy = y1 + t * vy;
            let dx = px as f32 - cx;
            let dy = py as f32 - cy;
            if dx * dx + dy * dy <= r_sq {
                blend_pixel(img, px, py, color);
            }
        }
    }
}

fn fill_triangle(
    img: &mut CapturedImage,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    color: [u8; 4],
) {
    let min_x = a.0.min(b.0).min(c.0).floor().max(0.0) as i32;
    let max_x = a
        .0
        .max(b.0)
        .max(c.0)
        .ceil()
        .min((img.width as i32 - 1) as f32) as i32;
    let min_y = a.1.min(b.1).min(c.1).floor().max(0.0) as i32;
    let max_y = a
        .1
        .max(b.1)
        .max(c.1)
        .ceil()
        .min((img.height as i32 - 1) as f32) as i32;

    let edge = |p0: (f32, f32), p1: (f32, f32), p: (f32, f32)| -> f32 {
        (p.0 - p0.0) * (p1.1 - p0.1) - (p.1 - p0.1) * (p1.0 - p0.0)
    };
    let area = edge(a, b, c);
    if area.abs() < 1e-4 {
        return;
    }

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let p = (px as f32 + 0.5, py as f32 + 0.5);
            let w0 = edge(b, c, p);
            let w1 = edge(c, a, p);
            let w2 = edge(a, b, p);
            if (area > 0.0 && w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0)
                || (area < 0.0 && w0 <= 0.0 && w1 <= 0.0 && w2 <= 0.0)
            {
                blend_pixel(img, px, py, color);
            }
        }
    }
}

#[inline]
fn blend_pixel(img: &mut CapturedImage, x: i32, y: i32, src: [u8; 4]) {
    if x < 0 || y < 0 || x >= img.width as i32 || y >= img.height as i32 {
        return;
    }
    let idx = ((y as usize) * (img.width as usize) + (x as usize)) * 4;
    let a = src[3] as u32;
    if a == 0 {
        return;
    }
    if a == 255 {
        img.rgba[idx..idx + 4].copy_from_slice(&src);
        return;
    }
    let inv = 255 - a;
    img.rgba[idx] = ((src[0] as u32 * a + img.rgba[idx] as u32 * inv) / 255) as u8;
    img.rgba[idx + 1] = ((src[1] as u32 * a + img.rgba[idx + 1] as u32 * inv) / 255) as u8;
    img.rgba[idx + 2] = ((src[2] as u32 * a + img.rgba[idx + 2] as u32 * inv) / 255) as u8;
    img.rgba[idx + 3] = 255;
}

pub fn draw_bitmap_text(
    img: &mut CapturedImage,
    x: i32,
    y: i32,
    font_size: u32,
    color: [u8; 4],
    text: &str,
) {
    let scale = (font_size / 7).max(1) as i32;
    draw_bitmap_text_scaled(img, x, y, scale, color, text);
}

fn draw_bitmap_text_scaled(
    img: &mut CapturedImage,
    x: i32,
    y: i32,
    scale: i32,
    color: [u8; 4],
    text: &str,
) {
    let scale = scale.max(1);
    let mut cursor_x = x;
    let mut cursor_y = y;

    for ch in text.chars() {
        if ch == '\n' {
            cursor_x = x;
            cursor_y += 9 * scale;
            continue;
        }
        let glyph = glyph_5x7(ch);
        for (col_idx, &col_bits) in glyph.iter().enumerate() {
            for row_idx in 0..7 {
                if (col_bits & (1 << row_idx)) != 0 {
                    fill_rect(
                        img,
                        cursor_x + (col_idx as i32) * scale,
                        cursor_y + row_idx * scale,
                        cursor_x + (col_idx as i32 + 1) * scale,
                        cursor_y + (row_idx + 1) * scale,
                        color,
                    );
                }
            }
        }
        cursor_x += 6 * scale;
    }
}

/// Compact 5x7 column-major bitmap font (5 columns, bits 0..6 = top..bottom).
fn glyph_5x7(ch: char) -> [u8; 5] {
    match ch {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00],
        '!' => [0x00, 0x00, 0x5F, 0x00, 0x00],
        '"' => [0x00, 0x07, 0x00, 0x07, 0x00],
        '#' => [0x14, 0x7F, 0x14, 0x7F, 0x14],
        '$' => [0x24, 0x2A, 0x7F, 0x2A, 0x12],
        '%' => [0x23, 0x13, 0x08, 0x64, 0x62],
        '&' => [0x36, 0x49, 0x55, 0x22, 0x50],
        '\'' => [0x00, 0x05, 0x03, 0x00, 0x00],
        '(' => [0x00, 0x1C, 0x22, 0x41, 0x00],
        ')' => [0x00, 0x41, 0x22, 0x1C, 0x00],
        '*' => [0x14, 0x08, 0x3E, 0x08, 0x14],
        '+' => [0x08, 0x08, 0x3E, 0x08, 0x08],
        ',' => [0x00, 0x50, 0x30, 0x00, 0x00],
        '-' => [0x08, 0x08, 0x08, 0x08, 0x08],
        '.' => [0x00, 0x60, 0x60, 0x00, 0x00],
        '/' => [0x20, 0x10, 0x08, 0x04, 0x02],
        '0' => [0x3E, 0x51, 0x49, 0x45, 0x3E],
        '1' => [0x00, 0x42, 0x7F, 0x40, 0x00],
        '2' => [0x42, 0x61, 0x51, 0x49, 0x46],
        '3' => [0x21, 0x41, 0x45, 0x4B, 0x31],
        '4' => [0x18, 0x14, 0x12, 0x7F, 0x10],
        '5' => [0x27, 0x45, 0x45, 0x45, 0x39],
        '6' => [0x3C, 0x4A, 0x49, 0x49, 0x30],
        '7' => [0x01, 0x71, 0x09, 0x05, 0x03],
        '8' => [0x36, 0x49, 0x49, 0x49, 0x36],
        '9' => [0x06, 0x49, 0x49, 0x29, 0x1E],
        ':' => [0x00, 0x36, 0x36, 0x00, 0x00],
        ';' => [0x00, 0x56, 0x36, 0x00, 0x00],
        '<' => [0x08, 0x14, 0x22, 0x41, 0x00],
        '=' => [0x14, 0x14, 0x14, 0x14, 0x14],
        '>' => [0x00, 0x41, 0x22, 0x14, 0x08],
        '?' => [0x02, 0x01, 0x51, 0x09, 0x06],
        '@' => [0x32, 0x49, 0x79, 0x41, 0x3E],
        'A' => [0x7E, 0x11, 0x11, 0x11, 0x7E],
        'B' => [0x7F, 0x49, 0x49, 0x49, 0x36],
        'C' => [0x3E, 0x41, 0x41, 0x41, 0x22],
        'D' => [0x7F, 0x41, 0x41, 0x22, 0x1C],
        'E' => [0x7F, 0x49, 0x49, 0x49, 0x41],
        'F' => [0x7F, 0x09, 0x09, 0x09, 0x01],
        'G' => [0x3E, 0x41, 0x49, 0x49, 0x7A],
        'H' => [0x7F, 0x08, 0x08, 0x08, 0x7F],
        'I' => [0x00, 0x41, 0x7F, 0x41, 0x00],
        'J' => [0x20, 0x40, 0x41, 0x3F, 0x01],
        'K' => [0x7F, 0x08, 0x14, 0x22, 0x41],
        'L' => [0x7F, 0x40, 0x40, 0x40, 0x40],
        'M' => [0x7F, 0x02, 0x0C, 0x02, 0x7F],
        'N' => [0x7F, 0x04, 0x08, 0x10, 0x7F],
        'O' => [0x3E, 0x41, 0x41, 0x41, 0x3E],
        'P' => [0x7F, 0x09, 0x09, 0x09, 0x06],
        'Q' => [0x3E, 0x41, 0x51, 0x21, 0x5E],
        'R' => [0x7F, 0x09, 0x19, 0x29, 0x46],
        'S' => [0x46, 0x49, 0x49, 0x49, 0x31],
        'T' => [0x01, 0x01, 0x7F, 0x01, 0x01],
        'U' => [0x3F, 0x40, 0x40, 0x40, 0x3F],
        'V' => [0x1F, 0x20, 0x40, 0x20, 0x1F],
        'W' => [0x3F, 0x40, 0x38, 0x40, 0x3F],
        'X' => [0x63, 0x14, 0x08, 0x14, 0x63],
        'Y' => [0x07, 0x08, 0x70, 0x08, 0x07],
        'Z' => [0x61, 0x51, 0x49, 0x45, 0x43],
        '[' => [0x00, 0x7F, 0x41, 0x41, 0x00],
        '\\' => [0x02, 0x04, 0x08, 0x10, 0x20],
        ']' => [0x00, 0x41, 0x41, 0x7F, 0x00],
        '^' => [0x04, 0x02, 0x01, 0x02, 0x04],
        '_' => [0x40, 0x40, 0x40, 0x40, 0x40],
        '`' => [0x00, 0x01, 0x02, 0x04, 0x00],
        'a' => [0x20, 0x54, 0x54, 0x54, 0x78],
        'b' => [0x7F, 0x48, 0x44, 0x44, 0x38],
        'c' => [0x38, 0x44, 0x44, 0x44, 0x20],
        'd' => [0x38, 0x44, 0x44, 0x48, 0x7F],
        'e' => [0x38, 0x54, 0x54, 0x54, 0x18],
        'f' => [0x08, 0x7E, 0x09, 0x01, 0x02],
        'g' => [0x0C, 0x52, 0x52, 0x52, 0x3E],
        'h' => [0x7F, 0x08, 0x04, 0x04, 0x78],
        'i' => [0x00, 0x44, 0x7D, 0x40, 0x00],
        'j' => [0x20, 0x40, 0x44, 0x3D, 0x00],
        'k' => [0x7F, 0x10, 0x28, 0x44, 0x00],
        'l' => [0x00, 0x41, 0x7F, 0x40, 0x00],
        'm' => [0x7C, 0x04, 0x18, 0x04, 0x78],
        'n' => [0x7C, 0x08, 0x04, 0x04, 0x78],
        'o' => [0x38, 0x44, 0x44, 0x44, 0x38],
        'p' => [0x7C, 0x14, 0x14, 0x14, 0x08],
        'q' => [0x08, 0x14, 0x14, 0x18, 0x7C],
        'r' => [0x7C, 0x08, 0x04, 0x04, 0x08],
        's' => [0x48, 0x54, 0x54, 0x54, 0x20],
        't' => [0x04, 0x3F, 0x44, 0x40, 0x20],
        'u' => [0x3C, 0x40, 0x40, 0x20, 0x7C],
        'v' => [0x1C, 0x20, 0x40, 0x20, 0x1C],
        'w' => [0x3C, 0x40, 0x30, 0x40, 0x3C],
        'x' => [0x44, 0x28, 0x10, 0x28, 0x44],
        'y' => [0x0C, 0x50, 0x50, 0x50, 0x3C],
        'z' => [0x44, 0x64, 0x54, 0x4C, 0x44],
        '{' => [0x00, 0x08, 0x36, 0x41, 0x00],
        '|' => [0x00, 0x00, 0x7F, 0x00, 0x00],
        '}' => [0x00, 0x41, 0x36, 0x08, 0x00],
        '~' => [0x10, 0x08, 0x08, 0x10, 0x08],
        _ => [0x7F, 0x41, 0x41, 0x41, 0x7F],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_annotation_stack_undo_redo_and_rasterize() {
        let base = CapturedImage::from_solid(120, 100, 0, 0, [240, 240, 240, 255]).unwrap();
        let mut stack = AnnotationStack::new();

        stack.push(Annotation::Rect {
            x: 10,
            y: 10,
            w: 40,
            h: 30,
            stroke_width: 2,
            color: [255, 0, 0, 255],
        });
        stack.push(Annotation::Arrow {
            x1: 20,
            y1: 60,
            x2: 90,
            y2: 60,
            stroke_width: 3,
            color: [0, 128, 255, 255],
        });
        stack.push(Annotation::StepBadge {
            cx: 80,
            cy: 25,
            radius: 12,
            number: 1,
            color: [220, 38, 38, 255],
        });

        assert_eq!(stack.len(), 3);
        let rendered = stack.render_onto(&base);
        // Rect border pixel
        assert_eq!(rendered.pixel_rgba(10, 10), Some([255, 0, 0, 255]));
        // Arrow shaft pixel
        assert_eq!(rendered.pixel_rgba(40, 60), Some([0, 128, 255, 255]));
        // StepBadge center has white digit '1' or badge red nearby
        assert_ne!(rendered.pixel_rgba(80, 25), Some([240, 240, 240, 255]));

        // Undo removes StepBadge
        assert!(stack.undo().is_some());
        assert_eq!(stack.len(), 2);
        assert!(stack.can_redo());
        let after_undo = stack.render_onto(&base);
        assert_eq!(after_undo.pixel_rgba(80, 25), Some([240, 240, 240, 255]));

        // Redo restores StepBadge
        assert!(stack.redo().is_some());
        assert_eq!(stack.len(), 3);
        let after_redo = stack.render_onto(&base);
        assert_eq!(after_redo.rgba, rendered.rgba);

        // New push clears redo stack
        stack.undo();
        stack.push(Annotation::Text {
            x: 10,
            y: 80,
            font_size: 14,
            color: [0, 0, 0, 255],
            text: "OK".to_string(),
        });
        assert!(!stack.can_redo());
    }

    #[test]
    fn test_mosaic_and_highlight_deterministic() {
        let mut base = CapturedImage::from_solid(32, 32, 0, 0, [10, 20, 30, 255]).unwrap();
        // Paint half of a 8x8 block white so mosaic averages it.
        for y in 0..8 {
            for x in 0..4 {
                let idx = (y * 32 + x) * 4;
                base.rgba[idx..idx + 4].copy_from_slice(&[210, 220, 230, 255]);
            }
        }
        let mut stack = AnnotationStack::new();
        stack.push(Annotation::Mosaic {
            x: 0,
            y: 0,
            w: 8,
            h: 8,
            block_size: 8,
        });
        stack.push(Annotation::Highlight {
            x: 16,
            y: 16,
            w: 10,
            h: 10,
            color: [255, 255, 0, 128],
        });

        let out1 = stack.render_onto(&base);
        let out2 = stack.render_onto(&base);
        assert_eq!(out1.rgba, out2.rgba);
        // Mosaic averaged (10+210)/2 = 110, (20+220)/2 = 120, (30+230)/2 = 130
        assert_eq!(out1.pixel_rgba(0, 0), Some([110, 120, 130, 255]));
        assert_eq!(out1.pixel_rgba(7, 7), Some([110, 120, 130, 255]));
        // Highlight blended yellow over [10, 20, 30]
        let hl = out1.pixel_rgba(20, 20).unwrap();
        assert!(hl[0] > 100 && hl[1] > 100 && hl[2] < 30);
    }

    #[test]
    fn test_ellipse_and_freehand_rasterize() {
        let base = CapturedImage::from_solid(80, 80, 0, 0, [0, 0, 0, 255]).unwrap();
        let mut stack = AnnotationStack::new();
        stack.push(Annotation::Ellipse {
            cx: 40,
            cy: 40,
            rx: 20,
            ry: 10,
            stroke_width: 2,
            color: [0, 255, 0, 255],
        });
        stack.push(Annotation::Freehand {
            points: vec![(5, 5), (15, 15), (25, 15)],
            stroke_width: 2,
            color: [255, 255, 255, 255],
        });

        let out = stack.render_onto(&base);
        // Top vertex of ellipse (40, 30) should be green
        assert_eq!(out.pixel_rgba(40, 30), Some([0, 255, 0, 255]));
        // Center of ellipse remains black
        assert_eq!(out.pixel_rgba(40, 40), Some([0, 0, 0, 255]));
        // Freehand midpoint (15, 15) is white
        assert_eq!(out.pixel_rgba(15, 15), Some([255, 255, 255, 255]));
    }
}
