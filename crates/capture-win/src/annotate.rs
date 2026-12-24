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
    RoundedRect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: u32,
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
    CurvedArrow {
        x1: i32,
        y1: i32,
        cx: i32,
        cy: i32,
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
    Spotlight {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        dim_alpha: u8,
    },
    Mosaic {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        block_size: u32,
    },
    GaussianBlur {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: u32,
    },
    SolidRedact {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        color: [u8; 4],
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

impl Annotation {
    /// Returns axis-aligned bounding box `(left, top, right, bottom)` in image-local coordinates.
    pub fn bounding_box(&self) -> (i32, i32, i32, i32) {
        match self {
            Annotation::Rect { x, y, w, h, .. }
            | Annotation::RoundedRect { x, y, w, h, .. }
            | Annotation::Highlight { x, y, w, h, .. }
            | Annotation::Spotlight { x, y, w, h, .. }
            | Annotation::Mosaic { x, y, w, h, .. }
            | Annotation::GaussianBlur { x, y, w, h, .. }
            | Annotation::SolidRedact { x, y, w, h, .. } => normalize_xywh(*x, *y, *w, *h),
            Annotation::Ellipse { cx, cy, rx, ry, .. } => {
                let rx = rx.abs();
                let ry = ry.abs();
                (*cx - rx, *cy - ry, *cx + rx, *cy + ry)
            }
            Annotation::Arrow { x1, y1, x2, y2, .. } => {
                ((*x1).min(*x2), (*y1).min(*y2), (*x1).max(*x2), (*y1).max(*y2))
            }
            Annotation::CurvedArrow {
                x1,
                y1,
                cx,
                cy,
                x2,
                y2,
                ..
            } => (
                (*x1).min(*cx).min(*x2),
                (*y1).min(*cy).min(*y2),
                (*x1).max(*cx).max(*x2),
                (*y1).max(*cy).max(*y2),
            ),
            Annotation::Freehand { points, .. } => {
                if points.is_empty() {
                    return (0, 0, 0, 0);
                }
                let mut l = i32::MAX;
                let mut t = i32::MAX;
                let mut r = i32::MIN;
                let mut b = i32::MIN;
                for &(px, py) in points {
                    l = l.min(px);
                    t = t.min(py);
                    r = r.max(px);
                    b = b.max(py);
                }
                (l, t, r, b)
            }
            Annotation::Text {
                x,
                y,
                font_size,
                text,
                ..
            } => {
                let scale = (*font_size / 7).max(1) as i32;
                let mut max_cols = 1i32;
                let mut lines = 1i32;
                let mut cur = 0i32;
                for ch in text.chars() {
                    if ch == '\n' {
                        max_cols = max_cols.max(cur);
                        cur = 0;
                        lines += 1;
                    } else {
                        cur += 1;
                    }
                }
                max_cols = max_cols.max(cur);
                (*x, *y, *x + max_cols * 6 * scale, *y + lines * 9 * scale)
            }
            Annotation::StepBadge { cx, cy, radius, .. } => {
                let r = (*radius).max(8) as i32;
                (*cx - r, *cy - r, *cx + r, *cy + r)
            }
        }
    }

    /// Hit-test whether point `(px, py)` touches this annotation within `tolerance` pixels.
    pub fn hit_test(&self, px: i32, py: i32, tolerance: i32) -> bool {
        let tol = tolerance.max(4);
        match self {
            Annotation::StepBadge { cx, cy, radius, .. } => {
                let r = (*radius).max(8) as i32 + tol;
                let dx = px - *cx;
                let dy = py - *cy;
                dx * dx + dy * dy <= r * r
            }
            Annotation::Arrow { x1, y1, x2, y2, .. } => {
                point_to_segment_dist(px as f32, py as f32, *x1 as f32, *y1 as f32, *x2 as f32, *y2 as f32)
                    <= tol as f32
            }
            Annotation::CurvedArrow {
                x1,
                y1,
                cx,
                cy,
                x2,
                y2,
                ..
            } => {
                let steps = 20;
                let mut prev = (*x1 as f32, *y1 as f32);
                for i in 1..=steps {
                    let t = i as f32 / steps as f32;
                    let pt = quad_bezier((*x1 as f32, *y1 as f32), (*cx as f32, *cy as f32), (*x2 as f32, *y2 as f32), t);
                    if point_to_segment_dist(px as f32, py as f32, prev.0, prev.1, pt.0, pt.1) <= tol as f32 {
                        return true;
                    }
                    prev = pt;
                }
                false
            }
            Annotation::Freehand { points, .. } => {
                if points.len() == 1 {
                    let dx = px - points[0].0;
                    let dy = py - points[0].1;
                    return dx * dx + dy * dy <= tol * tol;
                }
                for win in points.windows(2) {
                    if point_to_segment_dist(
                        px as f32,
                        py as f32,
                        win[0].0 as f32,
                        win[0].1 as f32,
                        win[1].0 as f32,
                        win[1].1 as f32,
                    ) <= tol as f32
                    {
                        return true;
                    }
                }
                false
            }
            _ => {
                let (l, t, r, b) = self.bounding_box();
                px >= l - tol && px <= r + tol && py >= t - tol && py <= b + tol
            }
        }
    }

    /// Translate annotation position by `(dx, dy)` pixels.
    pub fn translate(&mut self, dx: i32, dy: i32) {
        match self {
            Annotation::Rect { x, y, .. }
            | Annotation::RoundedRect { x, y, .. }
            | Annotation::Highlight { x, y, .. }
            | Annotation::Spotlight { x, y, .. }
            | Annotation::Mosaic { x, y, .. }
            | Annotation::GaussianBlur { x, y, .. }
            | Annotation::SolidRedact { x, y, .. }
            | Annotation::Text { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Annotation::Ellipse { cx, cy, .. } | Annotation::StepBadge { cx, cy, .. } => {
                *cx += dx;
                *cy += dy;
            }
            Annotation::Arrow { x1, y1, x2, y2, .. } => {
                *x1 += dx;
                *y1 += dy;
                *x2 += dx;
                *y2 += dy;
            }
            Annotation::CurvedArrow {
                x1,
                y1,
                cx,
                cy,
                x2,
                y2,
                ..
            } => {
                *x1 += dx;
                *y1 += dy;
                *cx += dx;
                *cy += dy;
                *x2 += dx;
                *y2 += dy;
            }
            Annotation::Freehand { points, .. } => {
                for pt in points.iter_mut() {
                    pt.0 += dx;
                    pt.1 += dy;
                }
            }
        }
    }

    /// Resize annotation bottom-right handle / endpoint by `(dx, dy)`.
    pub fn resize_by(&mut self, dx: i32, dy: i32) {
        match self {
            Annotation::Rect { w, h, .. }
            | Annotation::RoundedRect { w, h, .. }
            | Annotation::Highlight { w, h, .. }
            | Annotation::Spotlight { w, h, .. }
            | Annotation::Mosaic { w, h, .. }
            | Annotation::GaussianBlur { w, h, .. }
            | Annotation::SolidRedact { w, h, .. } => {
                *w = (*w + dx).max(4);
                *h = (*h + dy).max(4);
            }
            Annotation::Ellipse { rx, ry, .. } => {
                *rx = (*rx + dx).max(2);
                *ry = (*ry + dy).max(2);
            }
            Annotation::Arrow { x2, y2, .. } => {
                *x2 += dx;
                *y2 += dy;
            }
            Annotation::CurvedArrow { cx, cy, x2, y2, .. } => {
                *cx += dx / 2;
                *cy += dy / 2;
                *x2 += dx;
                *y2 += dy;
            }
            Annotation::StepBadge { radius, .. } => {
                let next = (*radius as i32 + (dx + dy) / 2).clamp(8, 48);
                *radius = next as u32;
            }
            Annotation::Text { font_size, .. } => {
                let next = (*font_size as i32 + dy / 2).clamp(7, 64);
                *font_size = next as u32;
            }
            Annotation::Freehand { .. } => {}
        }
    }
}

#[derive(Debug, Clone)]
enum StackOp {
    Push(Annotation),
    Remove { idx: usize, item: Annotation },
    Clear(Vec<Annotation>),
}

#[derive(Debug, Clone, Default)]
pub struct AnnotationStack {
    items: Vec<Annotation>,
    undo_ops: Vec<StackOp>,
    redo_ops: Vec<StackOp>,
}

impl AnnotationStack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, ann: Annotation) {
        self.items.push(ann.clone());
        self.undo_ops.push(StackOp::Push(ann));
        self.redo_ops.clear();
    }

    pub fn undo(&mut self) -> Option<Annotation> {
        let op = self.undo_ops.pop()?;
        match op {
            StackOp::Push(_) => {
                let item = self.items.pop()?;
                self.redo_ops.push(StackOp::Push(item.clone()));
                Some(item)
            }
            StackOp::Remove { idx, item } => {
                let pos = idx.min(self.items.len());
                self.items.insert(pos, item.clone());
                self.redo_ops.push(StackOp::Remove {
                    idx: pos,
                    item: item.clone(),
                });
                Some(item)
            }
            StackOp::Clear(prev_items) => {
                let first = prev_items.last().cloned();
                self.items = prev_items.clone();
                self.redo_ops.push(StackOp::Clear(prev_items));
                first
            }
        }
    }

    pub fn redo(&mut self) -> Option<Annotation> {
        let op = self.redo_ops.pop()?;
        match op {
            StackOp::Push(item) => {
                self.items.push(item.clone());
                self.undo_ops.push(StackOp::Push(item.clone()));
                Some(item)
            }
            StackOp::Remove { idx, item } => {
                if idx < self.items.len() {
                    let removed = self.items.remove(idx);
                    self.undo_ops.push(StackOp::Remove {
                        idx,
                        item: removed.clone(),
                    });
                    Some(removed)
                } else {
                    Some(item)
                }
            }
            StackOp::Clear(prev_items) => {
                let first = prev_items.last().cloned();
                self.items.clear();
                self.undo_ops.push(StackOp::Clear(prev_items));
                first
            }
        }
    }

    /// Undoable clear-all (restores original image; Ctrl+Z brings all annotations back).
    pub fn clear(&mut self) {
        if !self.items.is_empty() {
            let prev = std::mem::take(&mut self.items);
            self.undo_ops.push(StackOp::Clear(prev));
            self.redo_ops.clear();
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_ops.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_ops.is_empty()
    }

    pub fn items(&self) -> &[Annotation] {
        &self.items
    }

    pub fn get_mut(&mut self, idx: usize) -> Option<&mut Annotation> {
        self.items.get_mut(idx)
    }

    /// Hit-test from top-most annotation down to bottom-most.
    pub fn hit_test(&self, px: i32, py: i32) -> Option<usize> {
        self.hit_test_with_tolerance(px, py, 6)
    }

    /// Hit-test with custom tolerance (e.g. Eraser brush radius).
    pub fn hit_test_with_tolerance(&self, px: i32, py: i32, tolerance: i32) -> Option<usize> {
        for (idx, ann) in self.items.iter().enumerate().rev() {
            if ann.hit_test(px, py, tolerance) {
                return Some(idx);
            }
        }
        None
    }

    pub fn move_item(&mut self, idx: usize, dx: i32, dy: i32) -> bool {
        if let Some(ann) = self.items.get_mut(idx) {
            ann.translate(dx, dy);
            true
        } else {
            false
        }
    }

    pub fn resize_item(&mut self, idx: usize, dx: i32, dy: i32) -> bool {
        if let Some(ann) = self.items.get_mut(idx) {
            ann.resize_by(dx, dy);
            true
        } else {
            false
        }
    }

    /// Update color/stroke of an existing selected annotation in place.
    pub fn update_item_style(
        &mut self,
        idx: usize,
        new_color: Option<[u8; 4]>,
        new_stroke: Option<u32>,
    ) -> bool {
        let Some(ann) = self.items.get_mut(idx) else {
            return false;
        };
        match ann {
            Annotation::Rect {
                stroke_width,
                color,
                ..
            }
            | Annotation::RoundedRect {
                stroke_width,
                color,
                ..
            }
            | Annotation::Ellipse {
                stroke_width,
                color,
                ..
            }
            | Annotation::Arrow {
                stroke_width,
                color,
                ..
            }
            | Annotation::CurvedArrow {
                stroke_width,
                color,
                ..
            }
            | Annotation::Freehand {
                stroke_width,
                color,
                ..
            } => {
                if let Some(c) = new_color {
                    *color = c;
                }
                if let Some(s) = new_stroke {
                    *stroke_width = s;
                }
            }
            Annotation::Highlight { color, .. } => {
                if let Some(mut c) = new_color {
                    c[3] = color[3];
                    *color = c;
                }
            }
            Annotation::SolidRedact { color, .. }
            | Annotation::Text { color, .. }
            | Annotation::StepBadge { color, .. } => {
                if let Some(c) = new_color {
                    *color = c;
                }
            }
            Annotation::Mosaic { block_size, .. } => {
                if let Some(s) = new_stroke {
                    *block_size = (s * 3).clamp(8, 24);
                }
            }
            Annotation::GaussianBlur { radius, .. } => {
                if let Some(s) = new_stroke {
                    *radius = (s * 2).clamp(4, 16);
                }
            }
            Annotation::Spotlight { .. } => {}
        }
        true
    }

    pub fn remove_item(&mut self, idx: usize) -> Option<Annotation> {
        if idx < self.items.len() {
            let removed = self.items.remove(idx);
            self.undo_ops.push(StackOp::Remove {
                idx,
                item: removed.clone(),
            });
            self.redo_ops.clear();
            Some(removed)
        } else {
            None
        }
    }

    pub fn render_onto(&self, base: &CapturedImage) -> CapturedImage {
        self.render_onto_with_preview(base, None)
    }

    /// Render all committed annotations plus an optional live drag preview onto `base`,
    /// ensuring multiple `Spotlight` annotations (including an active preview) union cleanly
    /// without double-dimming.
    pub fn render_onto_with_preview(
        &self,
        base: &CapturedImage,
        preview: Option<&Annotation>,
    ) -> CapturedImage {
        let mut out = base.clone();

        // Collect all Spotlight regions so multiple spotlights combine cleanly (union of bright holes).
        let mut spotlights: Vec<(i32, i32, i32, i32, u8)> = self
            .items
            .iter()
            .chain(preview.into_iter())
            .filter_map(|ann| match ann {
                Annotation::Spotlight {
                    x,
                    y,
                    w,
                    h,
                    dim_alpha,
                } => {
                    let (l, t, r, b) = normalize_xywh(*x, *y, *w, *h);
                    if r > l && b > t {
                        Some((l, t, r, b, *dim_alpha))
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .collect();

        if !spotlights.is_empty() {
            let dim_alpha = spotlights.iter().map(|s| s.4).max().unwrap_or(150);
            apply_spotlights(&mut out, &spotlights, dim_alpha);
            spotlights.clear();
        }

        for ann in self.items.iter().chain(preview.into_iter()) {
            if !matches!(ann, Annotation::Spotlight { .. }) {
                rasterize_annotation(&mut out, ann);
            }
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
        Annotation::RoundedRect {
            x,
            y,
            w,
            h,
            radius,
            stroke_width,
            color,
        } => {
            draw_rounded_rect(img, *x, *y, *w, *h, *radius, *stroke_width, *color);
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
        Annotation::CurvedArrow {
            x1,
            y1,
            cx,
            cy,
            x2,
            y2,
            stroke_width,
            color,
        } => {
            draw_curved_arrow(img, *x1, *y1, *cx, *cy, *x2, *y2, *stroke_width, *color);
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
        Annotation::Spotlight {
            x,
            y,
            w,
            h,
            dim_alpha,
        } => {
            let (l, t, r, b) = normalize_xywh(*x, *y, *w, *h);
            if r > l && b > t {
                apply_spotlights(img, &[(l, t, r, b, *dim_alpha)], *dim_alpha);
            }
        }
        Annotation::GaussianBlur {
            x,
            y,
            w,
            h,
            radius,
        } => {
            apply_gaussian_blur(img, *x, *y, *w, *h, *radius);
        }
        Annotation::SolidRedact { x, y, w, h, color } => {
            let (left, top, right, bottom) = normalize_xywh(*x, *y, *w, *h);
            let mut c = *color;
            c[3] = 255;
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
            if !draw_gdi_text_rgba(img, *x, *y, *font_size, *color, text) {
                draw_bitmap_text(img, *x, *y, *font_size, *color, text);
            }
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

fn quad_bezier(p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    let x = u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0;
    let y = u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1;
    (x, y)
}

fn point_to_segment_dist(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let vx = x2 - x1;
    let vy = y2 - y1;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 1e-6 {
        (((px - x1) * vx + (py - y1) * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cx = x1 + t * vx;
    let cy = y1 + t * vy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn draw_rounded_rect(
    img: &mut CapturedImage,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: u32,
    stroke_width: u32,
    color: [u8; 4],
) {
    let (left, top, right, bottom) = normalize_xywh(x, y, w, h);
    let rw = right - left;
    let rh = bottom - top;
    if rw <= 0 || rh <= 0 {
        return;
    }
    let r = (radius as i32).min(rw / 2).min(rh / 2).max(0) as f32;
    let sw = (stroke_width.max(1)) as f32;
    let half_sw = (sw * 0.5).max(0.6);

    let min_x = (left - sw as i32 - 1).max(0);
    let max_x = (right + sw as i32 + 1).min(img.width as i32 - 1);
    let min_y = (top - sw as i32 - 1).max(0);
    let max_y = (bottom + sw as i32 + 1).min(img.height as i32 - 1);

    let cx = (left + right) as f32 * 0.5;
    let cy = (top + bottom) as f32 * 0.5;
    let bx = (rw as f32 * 0.5 - r).max(0.0);
    let by = (rh as f32 * 0.5 - r).max(0.0);

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let qx = (px as f32 + 0.5 - cx).abs() - bx;
            let qy = (py as f32 + 0.5 - cy).abs() - by;
            let out_dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let in_dist = qx.max(qy).min(0.0);
            let sdf = out_dist + in_dist - r;
            if sdf.abs() <= half_sw {
                blend_pixel(img, px, py, color);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_curved_arrow(
    img: &mut CapturedImage,
    x1: i32,
    y1: i32,
    cx: i32,
    cy: i32,
    x2: i32,
    y2: i32,
    stroke_width: u32,
    color: [u8; 4],
) {
    let sw = stroke_width.max(1) as f32;
    let radius = (sw * 0.5).max(0.8);
    let p0 = (x1 as f32, y1 as f32);
    let p1 = (cx as f32, cy as f32);
    let p2 = (x2 as f32, y2 as f32);

    let chord = ((p2.0 - p0.0).powi(2) + (p2.1 - p0.1).powi(2)).sqrt();
    if chord < 1.0 {
        draw_disc(img, x1, y1, radius, color);
        return;
    }

    let steps = 32usize;
    let mut prev = p0;
    for i in 1..=steps {
        let t = (i as f32 / steps as f32) * 0.94;
        let pt = quad_bezier(p0, p1, p2, t);
        draw_thick_segment(img, prev.0, prev.1, pt.0, pt.1, radius, color);
        prev = pt;
    }

    // Tangent at t = 1 is 2 * (p2 - p1)
    let mut tx = p2.0 - p1.0;
    let mut ty = p2.1 - p1.1;
    let t_len = (tx * tx + ty * ty).sqrt();
    if t_len < 1e-4 {
        tx = p2.0 - p0.0;
        ty = p2.1 - p0.1;
    }
    let norm = (tx * tx + ty * ty).sqrt().max(1e-4);
    let ux = tx / norm;
    let uy = ty / norm;
    let head_len = (sw * 4.0 + 10.0).min(chord * 0.45).max(6.0);
    let head_half_w = head_len * 0.48;
    let base_x = p2.0 - ux * head_len;
    let base_y = p2.1 - uy * head_len;
    let px = -uy;
    let py = ux;
    fill_triangle(
        img,
        p2,
        (base_x + px * head_half_w, base_y + py * head_half_w),
        (base_x - px * head_half_w, base_y - py * head_half_w),
        color,
    );
}

fn apply_spotlights(img: &mut CapturedImage, spots: &[(i32, i32, i32, i32, u8)], dim_alpha: u8) {
    let w = img.width as i32;
    let h = img.height as i32;
    let alpha = dim_alpha.clamp(40, 230) as u32;
    let inv = 255 - alpha;

    for py in 0..h {
        for px in 0..w {
            let inside = spots
                .iter()
                .any(|&(l, t, r, b, _)| px >= l && px < r && py >= t && py < b);
            if !inside {
                let idx = ((py as usize) * (img.width as usize) + (px as usize)) * 4;
                img.rgba[idx] = ((img.rgba[idx] as u32 * inv) / 255) as u8;
                img.rgba[idx + 1] = ((img.rgba[idx + 1] as u32 * inv) / 255) as u8;
                img.rgba[idx + 2] = ((img.rgba[idx + 2] as u32 * inv) / 255) as u8;
            }
        }
    }
}

/// Fast 3-pass separable box blur approximating a Gaussian blur over the specified rectangle.
fn apply_gaussian_blur(
    img: &mut CapturedImage,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: u32,
) {
    let (left, top, right, bottom) = normalize_xywh(x, y, w, h);
    let l = left.max(0) as usize;
    let t = top.max(0) as usize;
    let r = right.min(img.width as i32).max(0) as usize;
    let b = bottom.min(img.height as i32).max(0) as usize;
    if r <= l || b <= t {
        return;
    }

    let rw = r - l;
    let rh = b - t;
    let rad = (radius.clamp(1, 24)) as usize;
    let stride = img.width as usize;

    let mut cur = vec![0u8; rw * rh * 4];
    for row in 0..rh {
        let src_start = ((t + row) * stride + l) * 4;
        let dst_start = row * rw * 4;
        cur[dst_start..dst_start + rw * 4]
            .copy_from_slice(&img.rgba[src_start..src_start + rw * 4]);
    }
    let mut tmp = vec![0u8; rw * rh * 4];

    for _pass in 0..3 {
        // Horizontal pass
        for row in 0..rh {
            for col in 0..rw {
                let c0 = col.saturating_sub(rad);
                let c1 = (col + rad + 1).min(rw);
                let count = (c1 - c0) as u32;
                let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
                for k in c0..c1 {
                    let idx = (row * rw + k) * 4;
                    sr += cur[idx] as u32;
                    sg += cur[idx + 1] as u32;
                    sb += cur[idx + 2] as u32;
                }
                let out = (row * rw + col) * 4;
                tmp[out] = (sr / count) as u8;
                tmp[out + 1] = (sg / count) as u8;
                tmp[out + 2] = (sb / count) as u8;
                tmp[out + 3] = 255;
            }
        }
        // Vertical pass
        for row in 0..rh {
            let r0 = row.saturating_sub(rad);
            let r1 = (row + rad + 1).min(rh);
            let count = (r1 - r0) as u32;
            for col in 0..rw {
                let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
                for k in r0..r1 {
                    let idx = (k * rw + col) * 4;
                    sr += tmp[idx] as u32;
                    sg += tmp[idx + 1] as u32;
                    sb += tmp[idx + 2] as u32;
                }
                let out = (row * rw + col) * 4;
                cur[out] = (sr / count) as u8;
                cur[out + 1] = (sg / count) as u8;
                cur[out + 2] = (sb / count) as u8;
                cur[out + 3] = 255;
            }
        }
    }

    for row in 0..rh {
        let src_start = row * rw * 4;
        let dst_start = ((t + row) * stride + l) * 4;
        img.rgba[dst_start..dst_start + rw * 4]
            .copy_from_slice(&cur[src_start..src_start + rw * 4]);
    }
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

/// Rasterize arbitrary Unicode / Chinese text onto `img` using Win32 GDI `Microsoft YaHei UI`.
/// Draws white anti-aliased glyphs onto a tight black DIB and alpha-composites with `color`.
pub fn draw_gdi_text_rgba(
    img: &mut CapturedImage,
    x: i32,
    y: i32,
    font_size: u32,
    color: [u8; 4],
    text: &str,
) -> bool {
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateFontW,
        DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DeleteDC, DeleteObject, DrawTextW,
        GdiFlush, HGDIOBJ, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows::core::w;

    if text.is_empty() || img.width == 0 || img.height == 0 {
        return true;
    }

    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return false;
    }

    let px_h = -(font_size.clamp(12, 72) as i32);
    let font = unsafe {
        CreateFontW(
            px_h,
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            1,
            0,
            0,
            4, // ANTIALIASED_QUALITY (clean alpha coverage on black mask)
            0,
            w!("Microsoft YaHei UI"),
        )
    };
    let prev_font = if !font.is_invalid() {
        unsafe { SelectObject(dc, HGDIOBJ(font.0)) }
    } else {
        HGDIOBJ::default()
    };

    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut calc_rc = RECT {
        left: 0,
        top: 0,
        right: (img.width as i32).max(64),
        bottom: 0,
    };
    unsafe {
        DrawTextW(dc, &mut wide, &mut calc_rc, DT_CALCRECT | DT_LEFT | DT_NOPREFIX);
    }

    let bw = (calc_rc.right - calc_rc.left + 8).clamp(4, 2048);
    let bh = (calc_rc.bottom - calc_rc.top + 8).clamp(4, 2048);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bw,
            biHeight: -bh,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [Default::default(); 1],
    };

    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let hbm = match unsafe { CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) } {
        Ok(h) if !h.is_invalid() && !bits.is_null() => h,
        _ => {
            unsafe {
                if !prev_font.is_invalid() {
                    SelectObject(dc, prev_font);
                }
                if !font.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
                let _ = DeleteDC(dc);
            }
            return false;
        }
    };

    let prev_bmp = unsafe { SelectObject(dc, HGDIOBJ(hbm.0)) };
    let byte_len = (bw as usize) * (bh as usize) * 4;
    unsafe {
        std::ptr::write_bytes(bits as *mut u8, 0, byte_len);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FFFFFF));
        let mut draw_rc = RECT {
            left: 2,
            top: 2,
            right: bw - 2,
            bottom: bh - 2,
        };
        DrawTextW(dc, &mut wide, &mut draw_rc, DT_LEFT | DT_NOPREFIX);
        let _ = GdiFlush();

        let mask = std::slice::from_raw_parts(bits as *const u8, byte_len);
        let base_a = color[3] as u32;
        for row in 0..(bh as usize) {
            for col in 0..(bw as usize) {
                let off = (row * (bw as usize) + col) * 4;
                let cov = mask[off].max(mask[off + 1]).max(mask[off + 2]) as u32;
                if cov > 0 {
                    let a = ((cov * base_a) / 255) as u8;
                    blend_pixel(
                        img,
                        x + col as i32 - 2,
                        y + row as i32 - 2,
                        [color[0], color[1], color[2], a],
                    );
                }
            }
        }

        SelectObject(dc, prev_bmp);
        if !prev_font.is_invalid() {
            SelectObject(dc, prev_font);
        }
        if !font.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        let _ = DeleteDC(dc);
    }
    true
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

    #[test]
    fn test_v21_annotations_blur_redact_spotlight_curved_rounded_and_hit_test() {
        // Checkerboard base for verifying Gaussian blur & solid redaction & spotlight
        let mut base = CapturedImage::from_solid(80, 80, 0, 0, [200, 200, 200, 255]).unwrap();
        for y in 0..20 {
            for x in 0..20 {
                let v = if (x + y) % 2 == 0 { 0u8 } else { 255u8 };
                let idx = (y * 80 + x) * 4;
                base.rgba[idx..idx + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }

        let mut stack = AnnotationStack::new();
        stack.push(Annotation::Spotlight {
            x: 0,
            y: 0,
            w: 40,
            h: 40,
            dim_alpha: 180,
        });
        stack.push(Annotation::GaussianBlur {
            x: 0,
            y: 0,
            w: 20,
            h: 20,
            radius: 3,
        });
        stack.push(Annotation::SolidRedact {
            x: 22,
            y: 2,
            w: 12,
            h: 12,
            color: [15, 15, 15, 255],
        });
        stack.push(Annotation::RoundedRect {
            x: 45,
            y: 45,
            w: 24,
            h: 20,
            radius: 6,
            stroke_width: 2,
            color: [0, 180, 255, 255],
        });
        stack.push(Annotation::CurvedArrow {
            x1: 5,
            y1: 50,
            cx: 25,
            cy: 35,
            x2: 40,
            y2: 60,
            stroke_width: 2,
            color: [255, 0, 128, 255],
        });

        let out = stack.render_onto(&base);
        // Outside spotlight (75, 75) must be dimmed significantly below 200
        let dim_px = out.pixel_rgba(75, 75).unwrap();
        assert!(dim_px[0] < 90, "expected dimmed pixel outside spotlight, got {dim_px:?}");
        // Inside Gaussian blur center (10, 10) must be averaged near mid-gray (~127)
        let blur_px = out.pixel_rgba(10, 10).unwrap();
        assert!(
            (90..=165).contains(&blur_px[0]),
            "expected blurred mid-gray, got {blur_px:?}"
        );
        // SolidRedact pixel
        assert_eq!(out.pixel_rgba(26, 6), Some([15, 15, 15, 255]));
        // RoundedRect top edge center (57, 45) should be cyan
        assert_eq!(out.pixel_rgba(57, 45), Some([0, 180, 255, 255]));

        // Hit-test, move, resize, delete (B6)
        assert_eq!(stack.hit_test(26, 6), Some(2));
        assert!(stack.move_item(2, 10, 10));
        assert_eq!(stack.hit_test(36, 16), Some(2));
        assert!(stack.resize_item(2, 8, 8));
        if let Annotation::SolidRedact { w, h, .. } = stack.items()[2] {
            assert_eq!((w, h), (20, 20));
        } else {
            panic!("expected SolidRedact at index 2");
        }
        let removed = stack.remove_item(2);
        assert!(removed.is_some());
        assert_eq!(stack.len(), 4);

        // Multi-spotlight preview must union both holes without dimming the first spotlight
        let white = CapturedImage::from_solid(60, 60, 0, 0, [200, 200, 200, 255]).unwrap();
        let mut s_stack = AnnotationStack::new();
        s_stack.push(Annotation::Spotlight {
            x: 5,
            y: 5,
            w: 15,
            h: 15,
            dim_alpha: 160,
        });
        let prev_spot = Annotation::Spotlight {
            x: 35,
            y: 35,
            w: 15,
            h: 15,
            dim_alpha: 160,
        };
        let rendered = s_stack.render_onto_with_preview(&white, Some(&prev_spot));
        assert_eq!(rendered.pixel_rgba(10, 10), Some([200, 200, 200, 255]));
        assert_eq!(rendered.pixel_rgba(40, 40), Some([200, 200, 200, 255]));
        assert!(rendered.pixel_rgba(0, 0).unwrap()[0] < 100);
    }
}
