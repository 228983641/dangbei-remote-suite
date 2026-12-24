use std::time::Duration;

use image::RgbaImage;
use ocr_engine::rapid_ocr::{
    ctc_greedy_decode, extract_db_boxes, preprocess_cls_crop, preprocess_rec_crop,
    resize_and_pad_det,
};
use ocr_engine::{ModelStore, OcrEngineMode, OcrError, OcrManager, WinRtOcr};

#[test]
fn probe_1x1_tiny_image_preprocessing_and_postprocessing() {
    let tiny = RgbaImage::from_pixel(1, 1, image::Rgba([128, 64, 32, 255]));

    // DBNet resize & pad: must not divide-by-zero and must pad to >=32x32
    let (det_tensor, sx, sy, rw, rh) = resize_and_pad_det(&tiny, 960);
    assert_eq!(rw, 1);
    assert_eq!(rh, 1);
    assert_eq!(det_tensor.shape(), &[1, 3, 32, 32]);
    assert!(sx.is_finite() && sy.is_finite());
    assert!(det_tensor.iter().all(|v| v.is_finite()));

    // Cls crop: 1x1 -> (1, 3, 48, 192), all finite
    let cls_tensor = preprocess_cls_crop(&tiny);
    assert_eq!(cls_tensor.shape(), &[1, 3, 48, 192]);
    assert!(cls_tensor.iter().all(|v| v.is_finite()));

    // Rec crop: 1x1 -> (1, 3, 48, 48), all finite
    let rec_tensor = preprocess_rec_crop(&tiny);
    assert_eq!(rec_tensor.shape()[0..3], [1, 3, 48]);
    assert_eq!(rec_tensor.shape()[3] % 8, 0);
    assert!(rec_tensor.iter().all(|v| v.is_finite()));

    // DBNet connected components on 1x1 and 0x0 maps
    assert!(extract_db_boxes(&[1.0], 1, 1, 0.3, 0.5, 1.5, 3).is_empty());
    assert!(extract_db_boxes(&[], 0, 0, 0.3, 0.5, 1.5, 3).is_empty());

    // CTC empty / zero timesteps
    assert_eq!(ctc_greedy_decode(&[], 0, 10, &['a']), (String::new(), 0.0));
}

#[test]
fn probe_winrt_1x1_with_com_held() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }
    let winrt = WinRtOcr::new("zh-Hans-CN").expect("WinRtOcr init");
    let px = [255u8, 255, 255, 255];
    let res = winrt
        .recognize_rgba(&px, 1, 1)
        .expect("1x1 image with COM held");
    assert_eq!(res.engine_used, "winrt");
    unsafe {
        windows::Win32::System::Com::CoUninitialize();
    }
}

#[test]
fn probe_1x1_and_invalid_image_winrt_and_manager() {
    let winrt = WinRtOcr::new("zh-Hans-CN").expect("WinRtOcr init");
    let px = [255u8, 255, 255, 255];
    let res = winrt
        .recognize_rgba(&px, 1, 1)
        .expect("1x1 image must not panic or fail WinRT OCR");
    assert_eq!(res.engine_used, "winrt");

    // 0x0 or mismatched buffer returns InvalidImage cleanly
    assert!(matches!(
        winrt.recognize_rgba(&[], 0, 0),
        Err(OcrError::InvalidImage(_))
    ));
    assert!(matches!(
        winrt.recognize_rgba(&[0u8; 3], 1, 1),
        Err(OcrError::InvalidImage(_))
    ));
    drop(winrt);

    // OcrManager on 1x1 image + unload
    let missing_dir = std::env::temp_dir().join(format!("dangbei_ocr_edge_{}", std::process::id()));
    let mgr = OcrManager::new(
        OcrEngineMode::Auto,
        ModelStore::new(Some(&missing_dir)),
        "zh-Hans-CN",
        Duration::from_secs(5),
    );
    let mgr_res = mgr.recognize_rgba(&px, 1, 1).expect("manager 1x1 auto fallback");
    assert_eq!(mgr_res.engine_used, "winrt");
    assert!(mgr.is_loaded());
    assert!(mgr.unload());
    assert!(!mgr.is_loaded());
}
