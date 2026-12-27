//! Despeckle、Destripe、NL Filter、Hot、Gradient / Palette Map、Grid、Tileable Blur、Tile。
use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, LayerId, PixelFormat, ProcedureCall, Rect, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

const W: u32 = 8;

fn rgb(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
}

/// 8×8 的影像,背景單色,`paint` 依序填入矩形。
fn image(background: Rgba, paint: &[(Rect, Rgba)]) -> (MemEngine, gimp_engine::DocId, LayerId) {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: W, h: W }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(background), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    for &(rect, color) in paint {
        e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(rect) }).unwrap();
        e.execute(Command::Fill { doc, layer, color }).unwrap();
    }
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    (e, doc, layer)
}

fn run(e: &MemEngine, doc: gimp_engine::DocId, layer: LayerId, filter: ProcedureCall) -> Vec<[u8; 4]> {
    e.execute(Command::ApplyFilter { doc, layer, filter, region: None }).unwrap();
    e.read_layer(doc, layer, Rect::new(0, 0, W, W)).unwrap().0.data.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect()
}

fn at(px: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    px[(y * W + x) as usize]
}

#[test]
fn despeckle_median_removes_a_speck() {
    let (e, doc, layer) = image(rgb(200, 200, 200), &[(Rect::new(3, 3, 1, 1), rgb(50, 50, 50))]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:despeckle").arg("type", 0));
    assert!(out.iter().all(|p| *p == [200, 200, 200, 255]));
}

#[test]
fn despeckle_ignores_levels_outside_black_and_white() {
    // 黑點亮度 ≤ black:不進直方圖,但自己仍被周圍的中位數換掉;白底 ≥ white 時整塊沒有可用的值,原樣保留。
    let (e, doc, layer) = image(rgb(255, 255, 255), &[(Rect::new(3, 3, 1, 1), rgb(0, 0, 0))]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:despeckle").arg("type", 0));
    assert_eq!(at(&out, 3, 3), [0, 0, 0, 255]);
}

#[test]
fn destripe_evens_out_the_columns() {
    let stripes: Vec<(Rect, Rgba)> = (0..W as i32).step_by(2).map(|x| (Rect::new(x, 0, 1, W), rgb(100, 100, 100))).collect();
    let (e, doc, layer) = image(rgb(140, 140, 140), &stripes);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:destripe").arg("avg-width", 4));
    assert!((3..5).all(|x| (118..=122).contains(&at(&out, x, 0)[0])), "{:?}", &out[..8]);
}

#[test]
fn nl_filter_mean_keeps_flat_color_and_averages_a_speck() {
    let (e, doc, layer) = image(rgb(200, 200, 200), &[(Rect::new(3, 3, 1, 1), rgb(60, 60, 60))]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:nl-filter").arg("alpha", 0.0).arg("radius", 1.0));
    assert!((199..=201).contains(&at(&out, 0, 0)[0]), "{:?}", at(&out, 0, 0));
    assert!(at(&out, 3, 3)[0] > 60 && at(&out, 3, 3)[0] < 200 && at(&out, 2, 3)[0] < 200);
}

#[test]
fn hot_touches_only_colors_out_of_range() {
    let (e, doc, layer) = image(rgb(128, 128, 128), &[(Rect::new(0, 0, 4, 8), rgb(255, 0, 0))]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:hot").arg("action", 2).arg("mask-only", false));
    assert_eq!((at(&out, 0, 0), at(&out, 7, 0)), ([0, 0, 0, 255], [128, 128, 128, 255]));
}

#[test]
fn gradient_and_palette_map_look_up_luminance() {
    let colors = Value::List(vec![Value::Color(rgb(255, 0, 0)), Value::Color(rgb(0, 0, 255))]);
    let (e, doc, layer) = image(rgb(255, 255, 255), &[(Rect::new(0, 0, 4, 8), rgb(0, 0, 0)), (Rect::new(4, 0, 2, 8), rgb(100, 100, 100))]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:gradient-map").arg("colors", colors.clone()));
    assert_eq!((at(&out, 0, 0), at(&out, 7, 0)), ([255, 0, 0, 255], [0, 0, 255, 255]));
    assert!(at(&out, 4, 0)[0] > 0 && at(&out, 4, 0)[2] > 0, "gradient interpolates");

    let (e, doc, layer) = image(rgb(100, 100, 100), &[]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:palette-map").arg("colors", colors));
    assert_eq!(at(&out, 0, 0), [255, 0, 0, 255], "palette picks an entry");
}

#[test]
fn grid_and_tile_repeat() {
    let (e, doc, layer) = image(rgb(255, 255, 255), &[]);
    e.execute(Command::AddAlphaChannel { doc, layer }).unwrap();
    let out = run(&e, doc, layer, ProcedureCall::new("gegl:grid").arg("x", 4).arg("y", 4).arg("line-width", 1).arg("line-height", 1));
    // 格線畫在原圖上(GIMP 對沒有輸入的產生器以 Normal 合成),格子裡是原圖。
    assert_eq!((at(&out, 4, 1), at(&out, 1, 4), at(&out, 1, 1)), ([0, 0, 0, 255], [0, 0, 0, 255], [255, 255, 255, 255]));

    let (e, doc, layer) = image(rgb(255, 255, 255), &[(Rect::new(0, 0, 1, 1), rgb(9, 9, 9))]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:tile").arg("width", 3).arg("height", 3));
    assert_eq!((at(&out, 3, 6), at(&out, 6, 3), at(&out, 4, 3)), ([9, 9, 9, 255], [9, 9, 9, 255], [255, 255, 255, 255]));
}

#[test]
fn tileable_blur_wraps_around() {
    let (e, doc, layer) = image(rgb(0, 0, 0), &[(Rect::new(0, 0, 1, 8), rgb(255, 255, 255))]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:tile-blur").arg("radius", 4.0));
    assert!(at(&out, 7, 0)[0] > 0 && at(&out, 7, 0)[0] == at(&out, 1, 0)[0], "{:?}", &out[..8]);
}

#[test]
fn filters_match_gimp_on_extents_and_thresholds() {
    // 指定的寬高比圖層小:繞射圖案照公式往外算(原本查表越界)。
    let (e, doc, layer) = image(rgb(0, 0, 0), &[]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:diffraction-patterns").arg("width", 3).arg("height", 3));
    assert_eq!(at(&out, 7, 7)[3], 255);

    // 內光暈:圖層以外是透明,不透明的圖層邊緣也有光暈。
    let (e, doc, layer) = image(rgb(255, 255, 255), &[]);
    e.execute(Command::AddAlphaChannel { doc, layer }).unwrap();
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:inner-glow"));
    assert!(at(&out, 0, 0)[3] > 0, "{:?}", at(&out, 0, 0));

    // 全景投影指定輸出尺寸:矩形以外是透明。
    let (e, doc, layer) = image(rgb(255, 255, 255), &[]);
    e.execute(Command::AddAlphaChannel { doc, layer }).unwrap();
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:panorama-projection").arg("width", 3).arg("height", 3));
    assert_eq!((at(&out, 1, 1)[3], at(&out, 5, 1)[3], at(&out, 1, 5)[3]), (255, 0, 0));
}
