use capture_win::{Annotation, AnnotationStack, CapturedImage, ScreenRect};

#[test]
fn probe_crop_negative_offscreen_inverted_and_disjoint_bounds() {
    let mut img = CapturedImage::from_solid(100, 80, -1920, -1080, [10, 20, 30, 255]).unwrap();
    // Paint marker pixel at local (5, 5) => screen (-1915, -1075)
    let idx = (5 * 100 + 5) * 4;
    img.rgba[idx..idx + 4].copy_from_slice(&[200, 210, 220, 255]);

    // Partially offscreen negative coordinates (clamps cleanly without underflow/panic)
    let partial = img
        .crop(ScreenRect::new(-2500, -1500, -1910, -1070))
        .expect("partial negative overlap should succeed");
    assert_eq!(partial.origin_x, -1920);
    assert_eq!(partial.origin_y, -1080);
    assert_eq!(partial.width, 10);
    assert_eq!(partial.height, 10);
    assert_eq!(partial.pixel_rgba(5, 5), Some([200, 210, 220, 255]));

    // Partially offscreen bottom-right
    let br = img
        .crop(ScreenRect::new(-1830, -1010, 500, 500))
        .expect("partial bottom-right overlap should succeed");
    assert_eq!(br.width, 10);
    assert_eq!(br.height, 10);

    // Inverted coordinates (right < left, bottom < top)
    let inv = img
        .crop(ScreenRect::new(-1910, -1070, -1920, -1080))
        .expect("inverted rect should normalize and crop");
    assert_eq!(inv.width, 10);
    assert_eq!(inv.height, 10);
    assert_eq!(inv.pixel_rgba(5, 5), Some([200, 210, 220, 255]));

    // Completely offscreen disjoint rect -> clean Err
    assert!(img.crop(ScreenRect::new(-3000, -2000, -2500, -1500)).is_err());
    assert!(img.crop(ScreenRect::new(0, 0, 100, 100)).is_err());

    // Zero-width / zero-height rect -> clean Err
    assert!(img.crop(ScreenRect::new(-1915, -1075, -1915, -1050)).is_err());
    assert!(img.crop(ScreenRect::new(-1915, -1075, -1900, -1075)).is_err());
}

#[test]
fn probe_annotations_on_1x1_and_out_of_bounds_coords() {
    let tiny = CapturedImage::from_solid(1, 1, -100, -100, [50, 60, 70, 255]).unwrap();
    let mut stack = AnnotationStack::new();
    stack.push(Annotation::Rect {
        x: -50,
        y: -50,
        w: 200,
        h: 200,
        stroke_width: 5,
        color: [255, 0, 0, 255],
    });
    stack.push(Annotation::Ellipse {
        cx: 0,
        cy: 0,
        rx: 0,
        ry: 0,
        stroke_width: 2,
        color: [0, 255, 0, 255],
    });
    stack.push(Annotation::Arrow {
        x1: -10,
        y1: -10,
        x2: -10,
        y2: -10,
        stroke_width: 2,
        color: [0, 0, 255, 255],
    });
    stack.push(Annotation::Freehand {
        points: vec![],
        stroke_width: 2,
        color: [255, 255, 255, 255],
    });
    stack.push(Annotation::Mosaic {
        x: -5,
        y: -5,
        w: 10,
        h: 10,
        block_size: 0,
    });
    stack.push(Annotation::StepBadge {
        cx: 0,
        cy: 0,
        radius: 0,
        number: 99,
        color: [255, 100, 0, 255],
    });
    let rendered = stack.render_onto(&tiny);
    assert_eq!(rendered.width, 1);
    assert_eq!(rendered.height, 1);
}
