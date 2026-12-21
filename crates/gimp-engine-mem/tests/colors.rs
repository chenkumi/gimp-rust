//! Colors 選單的點運算經引擎(`ApplyFilter`):儲存編碼的轉換、選取遮罩與 Undo。
//! 運算本身的數值在 `src/colorprocs.rs` 的單元測試。

use gimp_engine::command::{ProcedureCall, SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Rect, Rgba, Size, Value};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine, color: Rgba) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 8, h: 4 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(color),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    (doc, e.document(doc).unwrap().layers[0].id)
}

fn px(e: &MemEngine, doc: DocId, x: u32, y: u32) -> [u8; 4] {
    let flat = e.flatten(doc).unwrap();
    let i = ((y * flat.size.w + x) * 4) as usize;
    flat.data[i..i + 4].try_into().unwrap()
}

fn apply(e: &MemEngine, doc: DocId, layer: LayerId, name: &str, args: &[(&str, f64)]) {
    let mut c = ProcedureCall::new(name);
    c.args = args.iter().map(|(k, v)| (k.to_string(), Value::Float(*v))).collect();
    e.execute(Command::ApplyFilter { doc, layer, filter: c, region: None }).unwrap();
}

#[test]
fn threshold_and_posterize_work_on_the_stored_values() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 }); // 儲存 128
    apply(&e, d, l, "gimp:threshold", &[]);
    assert_eq!(px(&e, d, 3, 1), [255, 255, 255, 255], "128/255 >= 127/255");
    e.undo(d).unwrap();
    apply(&e, d, l, "gimp:threshold", &[("low", 200.0)]);
    assert_eq!(px(&e, d, 3, 1), [0, 0, 0, 255]);
    e.undo(d).unwrap();
    apply(&e, d, l, "gimp:posterize", &[("levels", 2.0)]);
    assert_eq!(px(&e, d, 3, 1), [255, 255, 255, 255]);
}

#[test]
fn luminance_desaturate_computes_in_linear_light_and_respects_the_selection() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 4, 4)) }).unwrap();
    apply(&e, d, l, "gimp:desaturate", &[("mode", 3.0)]);
    // 線性亮度 0.2224884 編碼回 sRGB ≈ 0.509 → 130;選取外不動。
    let p = px(&e, d, 1, 1);
    assert!((p[0] as i32 - 130).abs() <= 1 && p[0] == p[1] && p[1] == p[2], "{p:?}");
    assert_eq!(px(&e, d, 6, 1), [255, 0, 0, 255]);
    // Luma 直接套在編碼值上:0.2224884 → 57。
    e.undo(d).unwrap();
    apply(&e, d, l, "gimp:desaturate", &[("mode", 1.0)]);
    assert!((px(&e, d, 1, 1)[0] as i32 - 57).abs() <= 1);
}

#[test]
fn whole_layer_operations_and_alpha_operations_run_through_the_engine() {
    let e = MemEngine::new();
    // 白底 → Color to Alpha(預設白)後整層透明;Undo 回來。
    // 背景圖層沒有 alpha 色版,先加上(沒有 alpha 的圖層不會留下透明)。
    let (d, l) = doc(&e, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 });
    e.execute(Command::AddAlphaChannel { doc: d, layer: l }).unwrap();
    apply(&e, d, l, "gimp:color-to-alpha", &[]);
    assert_eq!(px(&e, d, 2, 2)[3], 0);
    e.undo(d).unwrap();
    assert_eq!(px(&e, d, 2, 2), [255, 255, 255, 255]);
    // Threshold Alpha:alpha 1 > 0.5 → 保持不透明、RGB 不動(Stored,不經色彩空間轉換)。
    let (d, l) = doc(&e, Rgba { r: 0.2, g: 0.4, b: 0.6, a: 1.0 });
    let before = px(&e, d, 1, 1);
    apply(&e, d, l, "gimp:threshold-alpha", &[]);
    assert_eq!(px(&e, d, 1, 1), before);
    // Equalize 單色圖:所有像素同值 → 累積 = 1 → 全白。
    apply(&e, d, l, "gimp:equalize", &[]);
    assert_eq!(px(&e, d, 1, 1), [255, 255, 255, 255]);
}

fn wide_doc(e: &MemEngine) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 600, h: 4 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    // 左邊 256 欄(剛好一個儲存分塊)填白。
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 256, 4)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::All }).unwrap();
    (doc, layer)
}

#[test]
fn neighbourhood_filters_have_no_seams_between_storage_tiles() {
    let e = MemEngine::new();
    // Dilate:白色越過分塊交界(x = 255 | 256)長出一像素。
    let (d, l) = wide_doc(&e);
    assert_eq!(px(&e, d, 255, 1), [255, 255, 255, 255]);
    assert_eq!(px(&e, d, 256, 1), [0, 0, 0, 255]);
    apply(&e, d, l, "gimp:dilate", &[]);
    assert_eq!(px(&e, d, 256, 1), [255, 255, 255, 255], "grows across the seam");
    assert_eq!(px(&e, d, 257, 1), [0, 0, 0, 255]);
    // Pixelize 的區塊(300 寬)跨過交界:兩側同一個平均值。
    let (d, l) = wide_doc(&e);
    apply(&e, d, l, "gimp:pixelize", &[("size-x", 300.0), ("size-y", 300.0)]);
    let (a, b) = (px(&e, d, 10, 1), px(&e, d, 290, 1));
    assert_eq!(a, b);
    assert!((a[0] as i32 - 239).abs() <= 1, "linear-light mean of 256 white + 44 black pixels, got {a:?}");
    assert_eq!(px(&e, d, 400, 1), [0, 0, 0, 255], "the second block is all black");
    // Undo 回到原樣。
    e.undo(d).unwrap();
    assert_eq!(px(&e, d, 10, 1), [255, 255, 255, 255]);
}

#[test]
fn sepia_and_saturation_run_through_the_engine() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
    // Sepia in sRGB values: red (1, 0, 0) → (0.393, 0.349, 0.272) · 255.
    apply(&e, d, l, "gegl:sepia", &[]);
    assert_eq!(px(&e, d, 3, 1), [100, 89, 69, 255]);
    e.undo(d).unwrap();
    // Saturation 0 (native, linear light) makes red a grey: all channels equal.
    apply(&e, d, l, "gegl:saturation", &[("scale", 0.0)]);
    let p = px(&e, d, 3, 1);
    assert!(p[0] == p[1] && p[1] == p[2] && p[0] > 0);
}

#[test]
fn color_exchange_and_dither_run_through_the_engine() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 });
    // White → black (the defaults), alpha untouched; Undo restores.
    apply(&e, d, l, "gegl:color-exchange", &[]);
    assert_eq!(px(&e, d, 2, 2), [0, 0, 0, 255]);
    e.undo(d).unwrap();
    assert_eq!(px(&e, d, 2, 2), [255, 255, 255, 255]);
    // Dither a grey to two levels per channel: only 0 and 255 remain, and (the quantiser works on linear values for
    // 2 levels) about 22 % of the 32 pixels end up white (sRGB 128 = 21.6 % linear).
    let (d2, l2) = doc(&e, Rgba { r: 128.0 / 255.0, g: 128.0 / 255.0, b: 128.0 / 255.0, a: 1.0 });
    apply(&e, d2, l2, "gegl:dither", &[("red-levels", 2.0), ("green-levels", 2.0), ("blue-levels", 2.0)]);
    let mut white = 0;
    for y in 0..4 {
        for x in 0..8 {
            let p = px(&e, d2, x, y);
            assert!(p[0] == 0 || p[0] == 255, "{p:?}");
            white += (p[0] == 255) as u32;
        }
    }
    assert!((3..=12).contains(&white), "{white} of 32 pixels are white");
}

#[test]
fn color_to_gray_and_white_balance_run_through_the_engine() {
    let e = MemEngine::new();
    // A flat colour has no envelope range: the grey is the distance from black over itself (1), alpha stays.
    let (d, l) = doc(&e, Rgba { r: 0.6, g: 0.3, b: 0.1, a: 1.0 });
    apply(&e, d, l, "gegl:c2g", &[("radius", 3.0), ("iterations", 2.0)]);
    let p = px(&e, d, 3, 1);
    assert!(p[0] == p[1] && p[1] == p[2] && p[3] == 255, "{p:?}");
    e.undo(d).unwrap();
    assert_ne!(px(&e, d, 3, 1)[0], px(&e, d, 3, 1)[2], "undo restores the colour");
    // White balance on a flat colour: every channel has a single value, so the range is empty and it is only shifted to 0.
    let (d2, l2) = doc(&e, Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 });
    apply(&e, d2, l2, "gimp:white-balance", &[]);
    assert_eq!(px(&e, d2, 0, 0)[3], 255);
}

#[test]
fn the_tone_mapping_filters_run_through_the_engine_and_undo() {
    let e = MemEngine::new();
    // Stress on a flat colour has no envelope range: each channel is pixel / max = 1.
    let (d, l) = doc(&e, Rgba { r: 0.6, g: 0.3, b: 0.1, a: 1.0 });
    apply(&e, d, l, "gegl:stress", &[("radius", 3.0), ("iterations", 2.0)]);
    assert_eq!(px(&e, d, 3, 1), [255, 255, 255, 255]);
    e.undo(d).unwrap();
    // Mantiuk and Fattal take the whole layer (too small for Fattal's pyramid: it still finishes) and leave one undo step.
    for name in ["gegl:mantiuk06", "gegl:fattal02"] {
        let (d, l) = doc(&e, Rgba { r: 0.6, g: 0.3, b: 0.1, a: 1.0 });
        let before = e.undo_state(d).unwrap().steps.len();
        apply(&e, d, l, name, &[]);
        assert_eq!(e.undo_state(d).unwrap().steps.len(), before + 1, "{name}");
        e.undo(d).unwrap();
        assert_eq!(px(&e, d, 3, 1)[..3], [153, 77, 26], "{name} undone");
    }
}
