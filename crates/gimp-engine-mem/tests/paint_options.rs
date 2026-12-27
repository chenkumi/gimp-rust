//! 繪畫選項:淡出的重複與反向、Expand layers(`gimp_paint_core_expand_drawable`)。
use gimp_engine::command::{BrushSettings, Dynamics, Expand, Fade, FadeRepeat, StrokeSample};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Point, Rect, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

const W: u32 = 200;

fn doc() -> (MemEngine, DocId, LayerId) {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: W, h: W }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    (e, doc, layer)
}

fn brush() -> BrushSettings {
    BrushSettings {
        view_zoom: 1.0,
        fade: Default::default(),
        expand: None,
        mode: Default::default(),
        dynamics: Dynamics::Off,
        mirror: Default::default(),
        reflect: false,
        jitter: 0.0,
        force: 0.5,
        ramp: None,
        aspect_ratio: 0.0,
        angle: 0.0,
        brush: "round".into(),
        size: 9.0,
        hardness: 1.0,
        spacing: 0.1,
        opacity: 1.0,
        incremental: false,
        hard: true,
        color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
        erase: false,
    }
}

fn stroke(e: &MemEngine, doc: DocId, layer: LayerId, brush: BrushSettings, points: &[(f32, f32)]) {
    let mut tx = e.transaction(doc, "Paint").unwrap();
    tx.execute(Command::StrokeBegin { doc, layer, brush }).unwrap();
    let samples = points.iter().enumerate().map(|(i, &pos)| StrokeSample { pos, pressure: 1.0, tilt: (0.0, 0.0), time_ms: i as u32 * 10 }).collect();
    tx.execute(Command::StrokeSegment { doc, samples }).unwrap();
    tx.execute(Command::StrokeEnd { doc }).unwrap();
    tx.commit().unwrap();
}

#[test]
fn fade_repeats_and_reverses() {
    let at = |fade: Fade, x: usize| {
        let (e, d, l) = doc();
        stroke(&e, d, l, BrushSettings { dynamics: Dynamics::FadeTapering, size: 20.0, fade, ..brush() }, &[(10.0, 100.0), (190.0, 100.0)]);
        // 中心線上方 6 px:大小夠大才蓋得到。
        e.flatten(d).unwrap().data[(94 * W as usize + x) * 4] < 128
    };
    let none = Fade { length: 60.0, reverse: false, repeat: FadeRepeat::None };
    // 淡入到滿:開頭細、60 px 之後一直是滿的。
    assert!(!at(none, 20) && at(none, 100) && at(none, 180));
    // 鋸齒:每 60 px 從頭來。
    assert!(!at(Fade { repeat: FadeRepeat::Sawtooth, ..none }, 142));
    // 反向:開頭粗、之後細。
    assert!(at(Fade { reverse: true, ..none }, 20) && !at(Fade { reverse: true, ..none }, 180));
}

#[test]
fn expand_grows_toward_the_canvas_only_as_far_as_painted() {
    let (e, d, l) = doc();
    // 圖層縮成中間的 40×40。
    e.execute(Command::ResizeLayer { doc: d, layer: l, size: Size { w: 40, h: 40 }, offset: Point { x: -80, y: -80 }, fill: None }).unwrap();
    let rect = |e: &MemEngine| {
        let l = e.document(d).unwrap().layers[0].clone();
        Rect::new(l.offset.x, l.offset.y, l.size.w, l.size.h)
    };
    assert_eq!(rect(&e), Rect::new(80, 80, 40, 40));
    // 沒開:不擴展。
    stroke(&e, d, l, brush(), &[(100.0, 100.0), (150.0, 100.0)]);
    assert_eq!(rect(&e), Rect::new(80, 80, 40, 40));
    let expand = Some(Expand { amount: 30, mask_white: true });
    // 畫在裡面:範圍不變。
    stroke(&e, d, l, BrushSettings { expand, ..brush() }, &[(100.0, 100.0)]);
    assert_eq!(rect(&e), Rect::new(80, 80, 40, 40));
    // 往右超出:右邊長到超出量 + 30,其他邊不動。
    stroke(&e, d, l, BrushSettings { expand, ..brush() }, &[(100.0, 100.0), (130.0, 100.0)]);
    let r = rect(&e);
    assert_eq!((r.x, r.y, r.h), (80, 80, 40), "{r:?}");
    // 第一個超出的印章讓它多長 30,之後仍在範圍內的印章不再長。
    assert!((150..=160).contains(&(r.x + r.w as i32)), "{r:?}");
    // 畫到畫布邊:停在畫布。
    stroke(&e, d, l, BrushSettings { expand, ..brush() }, &[(100.0, 100.0), (199.0, 100.0)]);
    assert_eq!(rect(&e).w, 120);
    // 復原一步回到上一筆之前的大小。
    e.undo(d).unwrap();
    assert_eq!(rect(&e), r);
}
