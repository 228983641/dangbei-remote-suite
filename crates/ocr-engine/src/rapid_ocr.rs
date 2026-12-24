use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use image::imageops::{FilterType, crop_imm, resize, rotate180};
use image::{RgbaImage};
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

use crate::model_store::ModelStore;
use crate::{OcrError, OcrLine, OcrResult};

const DET_LIMIT_SIDE_LEN: u32 = 960;
const DET_THRESH: f32 = 0.3;
const DET_BOX_THRESH: f32 = 0.5;
const DET_UNCLIP_RATIO: f32 = 1.5;
const DET_MIN_SIZE: i32 = 3;

const DET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const DET_STD: [f32; 3] = [0.229, 0.224, 0.225];

const CLS_THRESH: f32 = 0.9;
const CLS_HEIGHT: u32 = 48;
const CLS_WIDTH: u32 = 192;
const REC_HEIGHT: u32 = 48;

static ORT_ENV_INIT: OnceLock<Mutex<Option<Environment>>> = OnceLock::new();

fn ensure_ort_env(dll_path: &Path) -> Result<Environment, OcrError> {
    let lock = ORT_ENV_INIT.get_or_init(|| Mutex::new(None));
    let mut guard = lock
        .lock()
        .map_err(|_| OcrError::Ort("ORT environment mutex poisoned".to_owned()))?;
    if let Some(env) = guard.as_ref() {
        return Ok(env.clone());
    }

    let builder = ort::init_from(dll_path)
        .map_err(|e| OcrError::Ort(format!("failed to load {}: {e}", dll_path.display())))?;
    let env = builder
        .with_name("dangbei_ocr")
        .build()
        .map_err(|e| OcrError::Ort(format!("failed to build ORT environment: {e}")))?;
    *guard = Some(env.clone());
    Ok(env)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBox {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub score: f32,
}

pub fn parse_keys_file(contents: &str) -> Vec<char> {
    contents
        .lines()
        .filter(|line| !line.is_empty())
        .filter_map(|line| line.chars().next())
        .collect()
}

pub fn resize_and_pad_det(
    img: &RgbaImage,
    limit_side_len: u32,
) -> (Array4<f32>, f32, f32, u32, u32) {
    let orig_w = img.width().max(1);
    let orig_h = img.height().max(1);
    let max_side = orig_w.max(orig_h);

    let ratio = if max_side > limit_side_len && limit_side_len > 0 {
        limit_side_len as f32 / max_side as f32
    } else {
        1.0
    };

    let resized_w = ((orig_w as f32 * ratio).round() as u32).max(1);
    let resized_h = ((orig_h as f32 * ratio).round() as u32).max(1);

    let pad_w = resized_w.div_ceil(32).max(1) * 32;
    let pad_h = resized_h.div_ceil(32).max(1) * 32;

    let resized = resize(img, resized_w, resized_h, FilterType::Triangle);
    let mut tensor = Array4::<f32>::zeros((1, 3, pad_h as usize, pad_w as usize));

    for y in 0..resized_h as usize {
        for x in 0..resized_w as usize {
            let p = resized.get_pixel(x as u32, y as u32).0;
            // SWHL/RapidOCR PP-OCRv4 expects OpenCV BGR channel order.
            let bgr = [p[2], p[1], p[0]];
            for c in 0..3 {
                let norm = (bgr[c] as f32 / 255.0 - DET_MEAN[c]) / DET_STD[c];
                tensor[[0, c, y, x]] = norm;
            }
        }
    }

    let scale_x = orig_w as f32 / resized_w as f32;
    let scale_y = orig_h as f32 / resized_h as f32;
    (tensor, scale_x, scale_y, resized_w, resized_h)
}

pub fn extract_db_boxes(
    prob_map: &[f32],
    map_w: usize,
    map_h: usize,
    det_thresh: f32,
    box_thresh: f32,
    unclip_ratio: f32,
    min_size: i32,
) -> Vec<TextBox> {
    if map_w == 0 || map_h == 0 || prob_map.len() < map_w * map_h {
        return Vec::new();
    }

    let total = map_w * map_h;
    let mut visited = vec![false; total];
    let mut queue = VecDeque::new();
    let mut boxes = Vec::new();

    for sy in 0..map_h {
        for sx in 0..map_w {
            let start_idx = sy * map_w + sx;
            if visited[start_idx] || prob_map[start_idx] < det_thresh {
                continue;
            }

            visited[start_idx] = true;
            queue.push_back((sx, sy));

            let mut min_x = sx;
            let mut max_x = sx;
            let mut min_y = sy;
            let mut max_y = sy;

            while let Some((cx, cy)) = queue.pop_front() {
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);

                let y_lo = cy.saturating_sub(1);
                let y_hi = (cy + 1).min(map_h - 1);
                let x_lo = cx.saturating_sub(1);
                let x_hi = (cx + 1).min(map_w - 1);

                for ny in y_lo..=y_hi {
                    for nx in x_lo..=x_hi {
                        let nidx = ny * map_w + nx;
                        if !visited[nidx] && prob_map[nidx] >= det_thresh {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            let raw_w = (max_x - min_x + 1) as f32;
            let raw_h = (max_y - min_y + 1) as f32;

            // DBNet box_score_fast: mean probability inside the bounding box.
            let mut prob_sum = 0.0f32;
            let mut prob_cnt = 0usize;
            for yy in min_y..=max_y {
                let row = yy * map_w;
                for xx in min_x..=max_x {
                    prob_sum += prob_map[row + xx];
                    prob_cnt += 1;
                }
            }
            let score = if prob_cnt > 0 {
                prob_sum / prob_cnt as f32
            } else {
                0.0
            };
            if score < box_thresh {
                continue;
            }

            let perimeter = 2.0 * (raw_w + raw_h);
            let distance = if perimeter > 0.0 {
                (raw_w * raw_h * unclip_ratio) / perimeter
            } else {
                0.0
            };

            let x1 = ((min_x as f32) - distance).floor().max(0.0) as i32;
            let y1 = ((min_y as f32) - distance).floor().max(0.0) as i32;
            let x2 = (((max_x + 1) as f32) + distance)
                .ceil()
                .min(map_w as f32) as i32;
            let y2 = (((max_y + 1) as f32) + distance)
                .ceil()
                .min(map_h as f32) as i32;

            let bw = x2 - x1;
            let bh = y2 - y1;
            if bw >= min_size && bh >= min_size {
                boxes.push(TextBox {
                    x: x1,
                    y: y1,
                    w: bw,
                    h: bh,
                    score,
                });
            }
        }
    }

    sort_text_boxes(&mut boxes);
    boxes
}

pub fn sort_text_boxes(boxes: &mut [TextBox]) {
    boxes.sort_by(|a, b| a.y.cmp(&b.y).then_with(|| a.x.cmp(&b.x)));
    if boxes.len() <= 1 {
        return;
    }

    // RapidOCR / PaddleOCR line-level left-to-right refinement within ~10 px row tolerance.
    for i in 0..boxes.len() {
        for j in (0..i).rev() {
            if (boxes[j + 1].y - boxes[j].y).abs() < 10 && boxes[j + 1].x < boxes[j].x {
                boxes.swap(j, j + 1);
            } else if boxes[j + 1].y >= boxes[j].y + 10 {
                break;
            }
        }
    }
}

pub fn preprocess_cls_crop(crop: &RgbaImage) -> Array4<f32> {
    let cw = crop.width().max(1);
    let ch = crop.height().max(1);
    let ratio = cw as f32 / ch as f32;
    let resized_w = ((CLS_HEIGHT as f32 * ratio).ceil() as u32).clamp(1, CLS_WIDTH);

    let resized = resize(crop, resized_w, CLS_HEIGHT, FilterType::Triangle);
    let mut tensor = Array4::<f32>::zeros((1, 3, CLS_HEIGHT as usize, CLS_WIDTH as usize));
    for y in 0..CLS_HEIGHT as usize {
        for x in 0..resized_w as usize {
            let p = resized.get_pixel(x as u32, y as u32).0;
            let bgr = [p[2], p[1], p[0]];
            for c in 0..3 {
                tensor[[0, c, y, x]] = (bgr[c] as f32 / 255.0 - 0.5) / 0.5;
            }
        }
    }
    tensor
}

pub fn preprocess_rec_crop(crop: &RgbaImage) -> Array4<f32> {
    let cw = crop.width().max(1);
    let ch = crop.height().max(1);
    let ratio = cw as f32 / ch as f32;
    let raw_w = ((REC_HEIGHT as f32 * ratio).ceil() as u32).max(1);
    let pad_w = raw_w.div_ceil(8).max(1) * 8;

    let resized = resize(crop, raw_w, REC_HEIGHT, FilterType::Triangle);
    let mut tensor = Array4::<f32>::zeros((1, 3, REC_HEIGHT as usize, pad_w as usize));
    for y in 0..REC_HEIGHT as usize {
        for x in 0..raw_w as usize {
            let p = resized.get_pixel(x as u32, y as u32).0;
            let bgr = [p[2], p[1], p[0]];
            for c in 0..3 {
                tensor[[0, c, y, x]] = (bgr[c] as f32 / 255.0 - 0.5) / 0.5;
            }
        }
    }
    tensor
}

pub fn ctc_greedy_decode(
    logits: &[f32],
    time_steps: usize,
    num_classes: usize,
    dict: &[char],
) -> (String, f32) {
    if time_steps == 0 || num_classes == 0 || logits.len() < time_steps * num_classes {
        return (String::new(), 0.0);
    }

    let mut out = String::new();
    let mut prev_idx = 0usize;
    let mut score_sum = 0.0f32;
    let mut count = 0usize;

    for t in 0..time_steps {
        let row = &logits[t * num_classes..(t + 1) * num_classes];
        let mut best_idx = 0usize;
        let mut best_val = f32::NEG_INFINITY;
        for (c, &val) in row.iter().enumerate() {
            if val > best_val {
                best_val = val;
                best_idx = c;
            }
        }

        if best_idx != 0 && best_idx != prev_idx {
            let char_pos = best_idx - 1;
            if char_pos < dict.len() {
                out.push(dict[char_pos]);
            } else if char_pos == dict.len() {
                out.push(' ');
            }
            score_sum += best_val;
            count += 1;
        }
        prev_idx = best_idx;
    }

    let avg_conf = if count > 0 {
        (score_sum / count as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (out, avg_conf)
}

pub struct RapidOcrEngine {
    det_session: Session,
    cls_session: Session,
    rec_session: Session,
    dict: Vec<char>,
}

impl RapidOcrEngine {
    pub fn load(store: &ModelStore) -> Result<Self, OcrError> {
        let missing = store.missing_files();
        if !missing.is_empty() {
            return Err(OcrError::ModelsNotReady {
                model_dir: store.model_dir().to_path_buf(),
                missing,
            });
        }

        let env = ensure_ort_env(&store.ort_dll_path())?;

        let det_session = Session::builder(&env)
            .map_err(|e| OcrError::Ort(e.to_string()))?
            .commit_from_file(store.det_model_path())
            .map_err(|e| OcrError::Ort(format!("det session load failed: {e}")))?;

        let cls_session = Session::builder(&env)
            .map_err(|e| OcrError::Ort(e.to_string()))?
            .commit_from_file(store.cls_model_path())
            .map_err(|e| OcrError::Ort(format!("cls session load failed: {e}")))?;

        let rec_session = Session::builder(&env)
            .map_err(|e| OcrError::Ort(e.to_string()))?
            .commit_from_file(store.rec_model_path())
            .map_err(|e| OcrError::Ort(format!("rec session load failed: {e}")))?;

        let keys_raw = fs::read_to_string(store.keys_path())?;
        let dict = parse_keys_file(&keys_raw);
        if dict.is_empty() {
            return Err(OcrError::Config(format!(
                "empty dictionary in {}",
                store.keys_path().display()
            )));
        }

        Ok(Self {
            det_session,
            cls_session,
            rec_session,
            dict,
        })
    }

    pub fn recognize_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<OcrResult, OcrError> {
        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| OcrError::InvalidImage("image dimensions overflow".to_owned()))?;
        if width == 0 || height == 0 || rgba.len() != expected_len {
            return Err(OcrError::InvalidImage(format!(
                "expected {expected_len} RGBA bytes for {width}x{height}, got {}",
                rgba.len()
            )));
        }

        let started = Instant::now();
        let img = RgbaImage::from_raw(width, height, rgba.to_vec())
            .ok_or_else(|| OcrError::InvalidImage("failed to construct RgbaImage".to_owned()))?;

        let mut boxes = self.detect(&img)?;
        if boxes.is_empty() {
            // Single-line tight-crop fallback
            let (text, conf) = self.classify_and_recognize(&img)?;
            let lines = if !text.trim().is_empty() && conf > 0.3 {
                vec![OcrLine {
                    text: text.clone(),
                    confidence: conf,
                    bbox: [0, 0, width as i32, height as i32],
                }]
            } else {
                Vec::new()
            };
            return Ok(OcrResult {
                text: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
                lines,
                engine_used: "rapid_ocr".to_owned(),
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }

        sort_text_boxes(&mut boxes);
        let mut lines = Vec::new();
        for b in boxes {
            let cx = b.x.max(0) as u32;
            let cy = b.y.max(0) as u32;
            let cw = (b.w.max(1) as u32).min(width.saturating_sub(cx));
            let ch = (b.h.max(1) as u32).min(height.saturating_sub(cy));
            if cw == 0 || ch == 0 {
                continue;
            }
            let crop = crop_imm(&img, cx, cy, cw, ch).to_image();
            let (text, conf) = self.classify_and_recognize(&crop)?;
            if !text.trim().is_empty() {
                lines.push(OcrLine {
                    text,
                    confidence: conf,
                    bbox: [cx as i32, cy as i32, cw as i32, ch as i32],
                });
            }
        }

        let joined = lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        Ok(OcrResult {
            text: joined,
            lines,
            engine_used: "rapid_ocr".to_owned(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }

    fn detect(&mut self, img: &RgbaImage) -> Result<Vec<TextBox>, OcrError> {
        let (input, scale_x, scale_y, resized_w, resized_h) =
            resize_and_pad_det(img, DET_LIMIT_SIDE_LEN);
        let input_ref = TensorRef::from_array_view(input.view())
            .map_err(|e| OcrError::Ort(format!("det tensor view error: {e}")))?;
        let outputs = self
            .det_session
            .run(ort::inputs![input_ref])
            .map_err(|e| OcrError::Ort(format!("det run failed: {e}")))?;

        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Ort(format!("det output extract failed: {e}")))?;
        if shape.len() < 4 {
            return Err(OcrError::Ort(format!(
                "unexpected det output rank: {:?}",
                &**shape
            )));
        }

        let map_h = shape[shape.len() - 2] as usize;
        let map_w = shape[shape.len() - 1] as usize;
        let valid_w = (resized_w as usize).min(map_w);
        let valid_h = (resized_h as usize).min(map_h);

        let mut cropped_prob = vec![0.0f32; valid_w * valid_h];
        for y in 0..valid_h {
            let src_row = &data[y * map_w..y * map_w + valid_w];
            let dst_row = &mut cropped_prob[y * valid_w..(y + 1) * valid_w];
            dst_row.copy_from_slice(src_row);
        }

        let mut boxes = extract_db_boxes(
            &cropped_prob,
            valid_w,
            valid_h,
            DET_THRESH,
            DET_BOX_THRESH,
            DET_UNCLIP_RATIO,
            DET_MIN_SIZE,
        );

        let orig_w = img.width() as i32;
        let orig_h = img.height() as i32;
        for b in &mut boxes {
            let x1 = ((b.x as f32) * scale_x).floor().clamp(0.0, orig_w as f32) as i32;
            let y1 = ((b.y as f32) * scale_y).floor().clamp(0.0, orig_h as f32) as i32;
            let x2 = (((b.x + b.w) as f32) * scale_x)
                .ceil()
                .clamp(0.0, orig_w as f32) as i32;
            let y2 = (((b.y + b.h) as f32) * scale_y)
                .ceil()
                .clamp(0.0, orig_h as f32) as i32;
            b.x = x1;
            b.y = y1;
            b.w = (x2 - x1).max(1);
            b.h = (y2 - y1).max(1);
        }

        Ok(boxes)
    }

    fn classify_and_recognize(&mut self, crop: &RgbaImage) -> Result<(String, f32), OcrError> {
        let cls_input = preprocess_cls_crop(crop);
        let cls_ref = TensorRef::from_array_view(cls_input.view())
            .map_err(|e| OcrError::Ort(format!("cls tensor view error: {e}")))?;
        let cls_out = self
            .cls_session
            .run(ort::inputs![cls_ref])
            .map_err(|e| OcrError::Ort(format!("cls run failed: {e}")))?;

        let (_, cls_probs) = cls_out[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Ort(format!("cls output extract failed: {e}")))?;

        let needs_rotate = cls_probs.get(1).copied().unwrap_or(0.0) > CLS_THRESH;
        let oriented = if needs_rotate {
            rotate180(crop)
        } else {
            crop.clone()
        };

        let rec_input = preprocess_rec_crop(&oriented);
        let rec_ref = TensorRef::from_array_view(rec_input.view())
            .map_err(|e| OcrError::Ort(format!("rec tensor view error: {e}")))?;
        let rec_out = self
            .rec_session
            .run(ort::inputs![rec_ref])
            .map_err(|e| OcrError::Ort(format!("rec run failed: {e}")))?;

        let (rec_shape, rec_data) = rec_out[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Ort(format!("rec output extract failed: {e}")))?;
        if rec_shape.len() < 3 {
            return Err(OcrError::Ort(format!(
                "unexpected rec output rank: {:?}",
                &**rec_shape
            )));
        }

        let time_steps = rec_shape[rec_shape.len() - 2] as usize;
        let num_classes = rec_shape[rec_shape.len() - 1] as usize;
        Ok(ctc_greedy_decode(rec_data, time_steps, num_classes, &self.dict))
    }
}
