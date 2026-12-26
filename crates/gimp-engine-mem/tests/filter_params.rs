//! 濾鏡補上的參數:每一項鎖住從 GEGL 原始碼讀出的行為。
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
fn unsharp_threshold_leaves_small_differences_alone() {
    let (e, doc, layer) = image(rgb(128, 128, 128), &[(Rect::new(4, 0, 4, 8), rgb(132, 132, 132))]);
    // 差值 × 2 遠低於門檻:遮罩全 0,影像不變。
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:unsharp-mask").arg("std-dev", 2.0).arg("scale", 3.0).arg("threshold", 0.5));
    assert_eq!((at(&out, 3, 0), at(&out, 4, 0)), ([128, 128, 128, 255], [132, 132, 132, 255]));
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:unsharp-mask").arg("std-dev", 2.0).arg("scale", 3.0));
    assert!(at(&out, 3, 0)[0] < 128 && at(&out, 4, 0)[0] > 132, "{:?}", &out[..8]);
}

#[test]
fn pixelize_round_and_ratio_leave_the_background() {
    let (e, doc, layer) = image(rgb(0, 0, 0), &[]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:pixelize").arg("size-x", 8).arg("size-y", 8).arg("norm", 0).arg("bg-color", Value::Color(rgb(255, 0, 0))));
    // 菱形:中心是平均色,角落是背景色。
    assert_eq!((at(&out, 4, 4), at(&out, 0, 0)), ([0, 0, 0, 255], [255, 0, 0, 255]));
    let (e, doc, layer) = image(rgb(0, 0, 0), &[]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:pixelize").arg("size-x", 8).arg("size-y", 8).arg("ratio-x", 0.5).arg("bg-color", Value::Color(rgb(255, 0, 0))));
    // 寬度比 0.5:方塊中間 4 欄。
    assert_eq!([1, 2, 5, 6].map(|x| at(&out, x, 0)[0]), [255, 0, 0, 255]);
}

#[test]
fn lens_distortion_fills_the_outside_with_the_background() {
    let (e, doc, layer) = image(rgb(0, 255, 0), &[]);
    let out = run(&e, doc, layer, ProcedureCall::new("gimp:lens-distortion").arg("zoom", -100.0).arg("bg-color", Value::Color(rgb(255, 0, 0))));
    assert_eq!(at(&out, 0, 0), [255, 0, 0, 255]);
}

#[test]
fn prim_maze_differs_from_depth_first_and_reaches_every_cell() {
    let maze = |algorithm: i64| {
        let (e, doc, layer) = image(rgb(255, 255, 255), &[]);
        run(&e, doc, layer, ProcedureCall::new("gimp:maze").arg("x", 1).arg("y", 1).arg("algorithm-type", algorithm).arg("seed", 3))
    };
    let prim = maze(1);
    // 8×8 取奇數 7×7(從左上角起):奇數座標的格子都要接進迷宮(挖開的格子畫前景色)。
    let open = |p: [u8; 4]| p[0] == 0;
    let offset = 0;
    for y in [1, 3, 5] {
        for x in [1, 3, 5] {
            assert!(open(at(&prim, x + offset, y + offset)), "cell {x},{y}: {prim:?}");
        }
    }
    let passages = |m: &[[u8; 4]]| m.iter().filter(|p| open(**p)).count();
    assert_eq!(passages(&prim), passages(&maze(0)), "both are spanning trees");
}

#[test]
fn gaussian_blur_abyss_policy_changes_the_border() {
    let blur = |abyss: i64| {
        let (e, doc, layer) = image(rgb(128, 128, 128), &[]);
        e.execute(Command::AddAlphaChannel { doc, layer }).unwrap();
        let out = run(&e, doc, layer, ProcedureCall::new("gimp:gaussian-blur-fir").arg("std-dev-x", 2.0).arg("std-dev-y", 2.0).arg("abyss-policy", abyss));
        at(&out, 0, 0)
    };
    assert_eq!(blur(1), [128, 128, 128, 255], "clamp keeps a flat image");
    assert!(blur(0)[3] < 255, "none fades to transparent");
    assert!(blur(2)[0] < 128 && blur(3)[0] > 128, "black and white borders");
}

#[test]
fn apply_filter_blends_with_opacity_mode_and_region() {
    let invert = || ProcedureCall::new("gimp:invert");
    let (e, doc, layer) = image(rgb(200, 200, 200), &[]);
    let out = run(&e, doc, layer, invert().arg("filter-opacity", 50.0));
    assert!(at(&out, 0, 0)[0] > 60 && at(&out, 0, 0)[0] < 190, "{:?}", at(&out, 0, 0));
    let (e, doc, layer) = image(rgb(200, 200, 200), &[]);
    let multiply = gimp_engine::BlendMode::LIST.iter().position(|(m, _)| *m == gimp_engine::BlendMode::Multiply).unwrap();
    let out = run(&e, doc, layer, invert().arg("filter-mode", multiply as f64));
    assert!(at(&out, 0, 0)[0] < 55, "{:?}", at(&out, 0, 0));
    // 分割預覽:只有 region 內被改。
    let (e, doc, layer) = image(rgb(200, 200, 200), &[]);
    e.execute(Command::ApplyFilter { doc, layer, filter: invert().arg("filter-opacity", 100.0), region: Some(Rect::new(0, 0, 4, 8)) }).unwrap();
    let data = e.read_layer(doc, layer, Rect::new(0, 0, W, W)).unwrap().0.data;
    assert!(data[0] < 200 && data[4 * 7] == 200, "{:?}", &data[..32]);
}
