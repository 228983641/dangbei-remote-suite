use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ocr_engine::model_store::{
    CLS_MODEL_NAME, DET_MODEL_NAME, KEYS_FILE_NAME, MODEL_MANIFEST, ORT_DLL_NAME, ORT_ZIP_SHA256,
    REC_MODEL_NAME, extract_onnxruntime_dll_from_bytes, sha256_hex, verify_file_sha256,
};
use ocr_engine::rapid_ocr::{parse_keys_file, preprocess_cls_crop, preprocess_rec_crop, resize_and_pad_det};
use ocr_engine::{
    ModelStore, OcrEngineMode, OcrError, OcrManager, TextBox, WinRtOcr, ctc_greedy_decode,
    extract_db_boxes, sort_text_boxes,
};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "dangbei_ocr_test_{}_{}",
        tag,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp_dir");
    dir
}

/// Renders crisp high-contrast black text on white RGBA8 using Win32 GDI `CreateDIBSection` + `DrawTextW`.
fn render_text_rgba_gdi(text: &str, width: u32, height: u32) -> Vec<u8> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateFontW,
        CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC,
        DeleteObject, DrawTextW, FillRect, GdiFlush, HGDIOBJ, SelectObject, SetBkMode,
        SetTextColor, TRANSPARENT,
    };
    use windows::core::PCWSTR;

    unsafe {
        let hdc = CreateCompatibleDC(None);
        assert!(!hdc.is_invalid(), "CreateCompatibleDC failed");

        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };

        let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbitmap = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
            .expect("CreateDIBSection failed");
        assert!(!bits_ptr.is_null());

        let old_bmp = SelectObject(hdc, HGDIOBJ(hbitmap.0));

        let mut rect = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let white_brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        FillRect(hdc, &rect, white_brush);
        let _ = DeleteObject(HGDIOBJ(white_brush.0));

        let font_name: Vec<u16> = "Microsoft YaHei\0".encode_utf16().collect();
        let hfont = CreateFontW(
            -46,
            0,
            0,
            0,
            700,
            0,
            0,
            0,
            0,
            0,
            0,
            4, // ANTIALIASED_QUALITY
            0,
            PCWSTR(font_name.as_ptr()),
        );
        let old_font = SelectObject(hdc, HGDIOBJ(hfont.0));
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, windows::Win32::Foundation::COLORREF(0x0000_0000));

        let mut text_w: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(
            hdc,
            &mut text_w,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        let _ = GdiFlush();

        let byte_len = (width as usize) * (height as usize) * 4;
        let bgra = std::slice::from_raw_parts(bits_ptr as *const u8, byte_len);
        let mut rgba = Vec::with_capacity(byte_len);
        for px in bgra.chunks_exact(4) {
            rgba.push(px[2]);
            rgba.push(px[1]);
            rgba.push(px[0]);
            rgba.push(255);
        }

        SelectObject(hdc, old_font);
        let _ = DeleteObject(HGDIOBJ(hfont.0));
        SelectObject(hdc, old_bmp);
        let _ = DeleteObject(HGDIOBJ(hbitmap.0));
        let _ = DeleteDC(hdc);

        rgba
    }
}

#[test]
fn ctc_greedy_decode_collapses_blanks_duplicates_and_trailing_space() {
    let dict = parse_keys_file("H\ne\nl\no\n当\n贝\n");
    assert_eq!(dict, vec!['H', 'e', 'l', 'o', '当', '贝']);

    // Classes: 0=blank, 1='H', 2='e', 3='l', 4='o', 5='当', 6='贝', 7=' ' (trailing space)
    let num_classes = dict.len() + 2;
    let seq = [1usize, 1, 2, 0, 3, 3, 0, 3, 4, 7, 5, 6];
    let mut logits = vec![0.01f32; seq.len() * num_classes];
    for (t, &cls) in seq.iter().enumerate() {
        logits[t * num_classes + cls] = 0.95;
    }

    let (text, conf) = ctc_greedy_decode(&logits, seq.len(), num_classes, &dict);
    assert_eq!(text, "Hello 当贝");
    assert!((conf - 0.95).abs() < 1e-4);
}

#[test]
fn dbnet_connected_components_filter_unclip_and_sort() {
    let w = 120usize;
    let h = 80usize;
    let mut prob = vec![0.0f32; w * h];

    // Row 1 right box (should sort AFTER Row 1 left box): x=65..95, y=10..22, prob=0.85
    for y in 10..22 {
        for x in 65..95 {
            prob[y * w + x] = 0.85;
        }
    }
    // Row 1 left box: x=10..40, y=12..24, prob=0.90
    for y in 12..24 {
        for x in 10..40 {
            prob[y * w + x] = 0.90;
        }
    }
    // Row 2 box: x=20..70, y=45..58, prob=0.80
    for y in 45..58 {
        for x in 20..70 {
            prob[y * w + x] = 0.80;
        }
    }
    // Weak noise box below box_thresh=0.5: x=80..100, y=50..62, prob=0.38
    for y in 50..62 {
        for x in 80..100 {
            prob[y * w + x] = 0.38;
        }
    }

    let boxes = extract_db_boxes(&prob, w, h, 0.3, 0.5, 1.5, 3);
    assert_eq!(boxes.len(), 3, "weak box must be filtered out: {boxes:?}");

    // First two boxes are on Row 1 (y within 10px), ordered left-to-right; third is Row 2.
    assert!(boxes[0].x < boxes[1].x);
    assert!(boxes[0].y < boxes[2].y);
    assert!(boxes[1].y < boxes[2].y);

    // Unclip expansion expands beyond the raw 30x12 region
    assert!(boxes[0].w > 30);
    assert!(boxes[0].h > 12);

    // Direct sort_text_boxes test
    let mut manual = vec![
        TextBox { x: 100, y: 50, w: 20, h: 10, score: 0.9 },
        TextBox { x: 80, y: 12, w: 20, h: 10, score: 0.9 },
        TextBox { x: 10, y: 15, w: 20, h: 10, score: 0.9 },
    ];
    sort_text_boxes(&mut manual);
    assert_eq!(manual[0].x, 10);
    assert_eq!(manual[1].x, 80);
    assert_eq!(manual[2].x, 100);
}

#[test]
fn preprocessing_tensor_shapes_match_ppocr_v4() {
    let img = image::RgbaImage::new(1000, 500);
    let (det_tensor, scale_x, scale_y, rw, rh) = resize_and_pad_det(&img, 960);
    assert_eq!(rw, 960);
    assert_eq!(rh, 480);
    assert_eq!(det_tensor.shape(), &[1, 3, 480, 960]); // both already multiples of 32
    assert!((scale_x - 1000.0 / 960.0).abs() < 1e-4);
    assert!((scale_y - 500.0 / 480.0).abs() < 1e-4);

    let crop = image::RgbaImage::new(120, 30);
    let cls_tensor = preprocess_cls_crop(&crop);
    assert_eq!(cls_tensor.shape(), &[1, 3, 48, 192]);

    let rec_tensor = preprocess_rec_crop(&crop);
    assert_eq!(rec_tensor.shape()[0], 1);
    assert_eq!(rec_tensor.shape()[1], 3);
    assert_eq!(rec_tensor.shape()[2], 48);
    assert_eq!(rec_tensor.shape()[3] % 8, 0);
}

#[test]
fn model_store_sha256_zip_extraction_and_readiness() {
    // NIST SHA-256 test vectors
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );

    let dir = temp_dir("model_store");
    let store = ModelStore::new(Some(&dir));
    assert!(!store.is_ready());
    assert_eq!(store.missing_files().len(), 5);

    // Build synthetic ORT zip archive in memory
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut zip_buf);
        zw.start_file(
            "onnxruntime-win-x64-1.22.0/lib/onnxruntime.dll",
            SimpleFileOptions::default(),
        )
        .unwrap();
        zw.write_all(b"MZ_SYNTHETIC_ORT_DLL").unwrap();
        zw.finish().unwrap();
    }

    extract_onnxruntime_dll_from_bytes(zip_buf.get_ref(), &store.ort_dll_path())
        .expect("extract onnxruntime.dll");
    assert_eq!(
        fs::read(store.ort_dll_path()).unwrap(),
        b"MZ_SYNTHETIC_ORT_DLL"
    );
    let expected_hash = sha256_hex(b"MZ_SYNTHETIC_ORT_DLL");
    verify_file_sha256(&store.ort_dll_path(), &expected_hash).expect("sha256 match");
    let mismatch = verify_file_sha256(&store.ort_dll_path(), &"0".repeat(64));
    assert!(matches!(mismatch, Err(OcrError::HashMismatch { .. })));

    // Populate remaining model files
    for name in [
        DET_MODEL_NAME,
        CLS_MODEL_NAME,
        REC_MODEL_NAME,
        KEYS_FILE_NAME,
    ] {
        fs::write(dir.join(name), b"dummy").unwrap();
    }
    assert!(store.is_ready());
    assert!(store.missing_files().is_empty());

    // Pinned manifest and ORT zip SHA-256 invariants
    assert_eq!(ORT_ZIP_SHA256.len(), 64);
    assert!(ORT_ZIP_SHA256.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(MODEL_MANIFEST.len(), 4);
    for asset in MODEL_MANIFEST {
        for src in [asset.huggingface, asset.modelscope] {
            assert!(src.url.starts_with("https://"));
            assert_eq!(src.sha256.len(), 64);
            assert!(src.sha256.chars().all(|c| c.is_ascii_hexdigit()));
        }
    }

    let _ = ORT_DLL_NAME;
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn live_rapid_ocr_onnx_when_model_dir_provided() {
    let Ok(dir_str) = std::env::var("DANGBEI_OCR_TEST_MODEL_DIR") else {
        eprintln!("SKIP live_rapid_ocr_onnx_when_model_dir_provided: DANGBEI_OCR_TEST_MODEL_DIR not set");
        return;
    };
    let store = ModelStore::new(Some(&PathBuf::from(dir_str)));
    assert!(store.is_ready(), "missing: {:?}", store.missing_files());

    let mgr = OcrManager::new(
        OcrEngineMode::RapidOcrOnly,
        store,
        "zh-Hans-CN",
        Duration::from_secs(30),
    );
    let rgba = render_text_rgba_gdi("Hello 当贝 OCR 2026", 680, 160);
    let res = mgr
        .recognize_rgba(&rgba, 680, 160)
        .expect("RapidOCR recognize_rgba");
    eprintln!("RapidOCR recognized: {:?}, lines={:?}", res.text, res.lines);

    assert_eq!(res.engine_used, "rapid_ocr");
    let upper = res.text.to_ascii_uppercase();
    assert!(
        upper.contains("OCR") && upper.contains("2026") && res.text.contains('当') && res.text.contains('贝'),
        "unexpected RapidOCR output: {:?}",
        res.text
    );
    assert!(mgr.is_loaded());
    assert!(mgr.unload());
    assert!(!mgr.is_loaded());
}

#[test]
fn winrt_ocr_fallback_recognizes_synthetic_chinese_and_english_image() {
    let rgba = render_text_rgba_gdi("Hello 当贝 OCR 2026", 680, 160);
    let winrt = WinRtOcr::new("zh-Hans-CN").expect("WinRtOcr init");
    let res = winrt
        .recognize_rgba(&rgba, 680, 160)
        .expect("WinRT recognize_rgba");

    eprintln!(
        "WinRT OCR recognized (lang={}): {:?}, lines={:?}",
        winrt.recognizer_language().unwrap_or_default(),
        res.text,
        res.lines
    );

    assert_eq!(res.engine_used, "winrt");
    assert!(!res.text.trim().is_empty(), "WinRT OCR returned empty text");
    let upper = res.text.to_ascii_uppercase();
    assert!(
        upper.contains("OCR") && upper.contains("2026"),
        "expected OCR and 2026 in WinRT output, got {:?}",
        res.text
    );
    if winrt
        .recognizer_language()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .starts_with("zh")
    {
        assert!(
            res.text.contains('当') && res.text.contains('贝'),
            "expected Chinese characters '当贝' in zh WinRT output, got {:?}",
            res.text
        );
    }
}

#[test]
fn ocr_manager_lazy_load_active_idle_timeout_and_unload() {
    let empty_model_dir = temp_dir("mgr_idle");
    let store = ModelStore::new(Some(&empty_model_dir));
    let manager = Arc::new(OcrManager::new(
        OcrEngineMode::Auto,
        store,
        "zh-Hans-CN",
        Duration::from_millis(100),
    ));

    // Before first use: not loaded
    assert!(!manager.is_loaded());
    assert!(manager.last_used().is_none());
    assert!(manager.active_backend().is_none());

    // First recognition lazy-loads WinRT fallback (models dir is empty)
    let rgba = render_text_rgba_gdi("HELLO 2026 OCR TEST", 640, 140);
    let res = manager
        .recognize_rgba(&rgba, 640, 140)
        .expect("OcrManager recognize_rgba");
    assert_eq!(res.engine_used, "winrt");
    assert!(manager.is_loaded());
    assert!(manager.last_used().is_some());
    assert_eq!(manager.active_backend(), Some("winrt"));

    // Immediately checking idle should NOT unload yet
    assert!(!manager.maybe_unload_if_idle());
    assert!(manager.is_loaded());

    // Wait past 100 ms idle timeout -> maybe_unload_if_idle unloads
    thread::sleep(Duration::from_millis(130));
    assert!(manager.maybe_unload_if_idle());
    assert!(!manager.is_loaded());
    assert!(manager.last_used().is_none());
    assert!(manager.active_backend().is_none());

    // Also verify background idle watcher + explicit unload()
    let _watcher = manager.spawn_idle_watcher(Duration::from_millis(20));
    let _ = manager
        .recognize_rgba(&rgba, 640, 140)
        .expect("second recognize_rgba");
    assert!(manager.is_loaded());

    thread::sleep(Duration::from_millis(180));
    assert!(
        !manager.is_loaded(),
        "background idle watcher should have unloaded OcrManager after 100ms idle"
    );

    // Explicit unload() when already unloaded returns false; when loaded returns true
    assert!(!manager.unload());
    manager.ensure_loaded().expect("ensure_loaded");
    assert!(manager.is_loaded());
    assert!(manager.unload());
    assert!(!manager.is_loaded());

    let _ = fs::remove_dir_all(&empty_model_dir);
}
