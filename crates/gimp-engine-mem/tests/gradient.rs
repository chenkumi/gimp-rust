//! 漸層填充:形狀、重複方式、反轉、選取範圍、不透明度與 Undo(數值取自 `gimpoperationgradient.c`)。

use std::sync::Arc;

use gimp_engine::command::{GradientOptions, GradientRepeat, GradientShape, SelectionOp, SelectionShape};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, Gradient, LayerId, PixelFormat, Rect, Rgba, Size};
use gimp_engine_mem::MemEngine;

const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

fn doc(e: &MemEngine, w: u32) -> (DocId, LayerId) {
    let d = e
        .execute(Command::NewDocument {
            size: Size { w, h: 4 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(WHITE),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    (d, e.document(d).unwrap().active_layer.unwrap())
}

fn run(e: &MemEngine, d: DocId, layer: LayerId, start: (f64, f64), end: (f64, f64), options: GradientOptions, opacity: f32) {
    let gradient = Arc::new(Gradient::fg_to_bg());
    e.execute(Command::Gradient { doc: d, layer, gradient, start, end, options, fg: BLACK, bg: WHITE, opacity, mode: Default::default() }).unwrap();
}

/// 第一列每個像素的紅色值。
fn row(e: &MemEngine, d: DocId, layer: LayerId, w: u32) -> Vec<u8> {
    let (px, _) = e.read_layer(d, layer, Rect::new(0, 0, w, 1)).unwrap();
    px.data.chunks_exact(4).map(|p| p[0]).collect()
}

#[test]
fn a_linear_gradient_runs_from_the_start_to_the_end_and_clamps_outside() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 10);
    // 起點 x = 2,終點 x = 8:像素中心 2.5 → 8.5 之間,0.5 / 6 起算。
    run(&e, d, l, (2.0, 0.0), (8.0, 0.0), GradientOptions::default(), 1.0);
    let r = row(&e, d, l, 10);
    assert_eq!((r[0], r[1]), (0, 0), "before the start the first colour holds");
    assert_eq!((r[8], r[9]), (255, 255), "after the end the last colour holds");
    // x = 5 的像素中心 5.5 → (5.5 − 2) / 6。
    let want = ((5.5f64 - 2.0) / 6.0 * 255.0).round() as i32;
    // 像 GIMP 一樣先取樣成表(長度 6 → 24 筆,取表時四捨五入),所以只準到 1/23。
    assert!((r[5] as i32 - want).abs() <= 6, "{} vs {want}", r[5]);
    assert!(r.windows(2).all(|w| w[0] <= w[1]));
    // Undo 回到原圖(全白)。
    e.undo(d).unwrap();
    assert!(row(&e, d, l, 10).iter().all(|&v| v == 255));
}

#[test]
fn reverse_repeat_and_offset_follow_the_options() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 10);
    let o = GradientOptions { reverse: true, ..Default::default() };
    run(&e, d, l, (0.0, 0.0), (10.0, 0.0), o, 1.0);
    let r = row(&e, d, l, 10);
    assert!(r[0] > 200 && r[9] < 50, "{r:?}");

    // 鋸齒重複:終點只到 5,右半再從頭開始。
    let (d, l) = doc(&e, 10);
    let o = GradientOptions { repeat: GradientRepeat::Sawtooth, ..Default::default() };
    run(&e, d, l, (0.0, 0.0), (5.0, 0.0), o, 1.0);
    let r = row(&e, d, l, 10);
    assert!(r[4] > 200 && r[5] < 50, "{r:?}");

    // 三角重複:到終點後折返。
    let (d, l) = doc(&e, 10);
    let o = GradientOptions { repeat: GradientRepeat::Triangular, ..Default::default() };
    run(&e, d, l, (0.0, 0.0), (5.0, 0.0), o, 1.0);
    let r = row(&e, d, l, 10);
    assert!(r[4] > 200 && r[5] > 200 && r[9] < 50, "{r:?}");

    // 截斷:超出 0..1 的像素不畫(留下原本的白)。
    let (d, l) = doc(&e, 10);
    let o = GradientOptions { repeat: GradientRepeat::Truncate, ..Default::default() };
    run(&e, d, l, (2.0, 0.0), (6.0, 0.0), o, 1.0);
    let r = row(&e, d, l, 10);
    assert_eq!((r[0], r[1], r[7], r[9]), (255, 255, 255, 255));
    assert!(r[2] < 40 && r[5] > 150, "{r:?}");

    // Offset 50:前半(到一半距離)都是起點色。
    let (d, l) = doc(&e, 10);
    let o = GradientOptions { offset: 50.0, ..Default::default() };
    run(&e, d, l, (0.0, 0.0), (10.0, 0.0), o, 1.0);
    let r = row(&e, d, l, 10);
    assert!(r[..5].iter().all(|&v| v == 0) && r[9] > 200, "{r:?}");
}

#[test]
fn radial_and_conical_shapes_use_the_distance_and_the_angle() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 10);
    let o = GradientOptions { shape: GradientShape::Radial, ..Default::default() };
    run(&e, d, l, (0.0, 2.0), (8.0, 2.0), o, 1.0);
    let r = row(&e, d, l, 10);
    // 像素中心 (0.5, 0.5) 離起點 (0, 2) 約 1.58,是半徑 8 的 0.2。
    assert!(r[0] < 60 && r[7] > 200 && r[9] == 255, "{r:?}");

    // 錐形對稱:軸線上(角度 0)是起點色,反方向(角度 π)是終點色。
    let (d, l) = doc(&e, 10);
    let o = GradientOptions { shape: GradientShape::ConicalSymmetric, ..Default::default() };
    run(&e, d, l, (5.0, 0.5), (9.0, 0.5), o, 1.0);
    let r = row(&e, d, l, 10);
    assert!(r[9] < 5, "on the axis: {r:?}");
    assert!(r[0] > 250, "behind the start: {r:?}");

    // 長度為 0 的拖曳(dist = 0):因子是 0,全是起點色。
    let (d, l) = doc(&e, 10);
    run(&e, d, l, (3.0, 1.0), (3.0, 1.0), GradientOptions::default(), 1.0);
    assert!(row(&e, d, l, 10).iter().all(|&v| v == 0));
}

#[test]
fn the_selection_and_opacity_limit_the_gradient() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 10);
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(4, 0, 3, 4)) }).unwrap();
    run(&e, d, l, (0.0, 0.0), (10.0, 0.0), GradientOptions::default(), 0.5);
    let r = row(&e, d, l, 10);
    assert!(r[..4].iter().all(|&v| v == 255) && r[7..].iter().all(|&v| v == 255), "outside the selection stays: {r:?}");
    // 選取內:半透明的灰疊在白上,比原本的漸層值亮。
    let plain = ((4.5f64 / 10.0) * 255.0).round() as i32;
    assert!(r[4] as i32 > plain && r[4] < 255, "{r:?}");
}

#[test]
fn shapeburst_follows_the_distance_to_the_edge_of_the_selection() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 20);
    let shape = SelectionShape::Rect(Rect::new(0, 0, 20, 4));
    e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape }).unwrap();
    let o = GradientOptions { shape: GradientShape::ShapeburstAngular, ..Default::default() };
    // 起點終點不影響形狀(只決定取樣表的長度)。
    run(&e, d, l, (0.0, 0.0), (20.0, 0.0), o, 1.0);
    let (px, _) = e.read_layer(d, l, Rect::new(0, 0, 20, 4)).unwrap();
    let red = |x: usize, y: usize| px.data[(y * 20 + x) * 4];
    // 邊緣距離 1、中間兩列距離 2(最大):angular 的因子是 1 − 正規化距離,中間是起點色。
    assert_eq!(red(10, 1), 0);
    assert!((i32::from(red(10, 0)) - 128).abs() <= 3, "{}", red(10, 0));
    assert_eq!(red(10, 0), red(10, 3));
    assert_eq!(red(0, 1), red(19, 2));
}

#[test]
fn dithering_varies_a_flat_step_and_supersampling_smooths_a_hard_edge() {
    let e = MemEngine::new();
    let (d, l) = doc(&e, 64);
    let o = GradientOptions { dither: true, ..Default::default() };
    run(&e, d, l, (0.0, 0.0), (6400.0, 0.0), o, 1.0);
    let r = row(&e, d, l, 64);
    assert!(r.windows(2).any(|w| w[1] < w[0]), "noise breaks the steps: {r:?}");
    assert!(r.iter().all(|&v| v <= 4), "but stays within half a level: {r:?}");

    // 鋸齒重複的接縫落在像素中間:超取樣後那個像素是兩端的平均。
    let o = GradientOptions { repeat: GradientRepeat::Sawtooth, supersample: Some((3, 0.2)), ..Default::default() };
    let (d, l) = doc(&e, 64);
    run(&e, d, l, (0.0, 0.0), (10.5, 0.0), o, 1.0);
    let r = row(&e, d, l, 64);
    assert!((64..192).contains(&r[10]), "{r:?}");
}
