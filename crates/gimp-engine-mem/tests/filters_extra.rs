//! 第三批濾鏡:鎖住從 GEGL / GIMP 原始碼讀出的行為。

use gimp_engine::command::ProcedureCall;
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, PixelFormat, Resolution, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine, background: Rgba) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 8, h: 8 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(background),
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    (doc, layer)
}

fn apply(e: &MemEngine, (doc, layer): (DocId, LayerId), name: &str, args: Vec<(&str, Value)>) -> Vec<u8> {
    let mut filter = ProcedureCall::new(name);
    filter.args = args.into_iter().map(|(k, v)| (k.into(), v)).collect();
    e.execute(Command::ApplyFilter { doc, layer, filter, region: None }).unwrap();
    e.flatten(doc).unwrap().data.to_vec()
}

/// 每個新濾鏡都能以預設值套在 8×8 圖層上;下面鎖住幾個從原始碼讀出的行為。
#[test]
fn group_five_filters_run_with_defaults() {
    for name in ["gimp:focus-blur", "gimp:deinterlace", "gimp:edge-neon", "gimp:cell-noise", "gimp:simplex-noise", "gimp:diffraction-patterns", "gimp:linear-sinusoid", "gimp:spiral"] {
        let e = MemEngine::new();
        let ids = doc(&e, RED);
        let data = apply(&e, ids, name, vec![]);
        assert_eq!(data.len(), 8 * 8 * 4, "{name}");
    }
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    assert_eq!(apply(&e, ids, "gimp:deinterlace", vec![])[..4], [255, 0, 0, 255], "flat colour stays");
    // Period 0: a flat value of (offset + .5) everywhere.
    assert_eq!(apply(&e, ids, "gimp:linear-sinusoid", vec![("x-period", Value::Float(0.0))])[..4], [128, 128, 128, 255]);
    // Neon on a flat image: the derivative is zero, so it turns black (alpha stays opaque).
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    assert_eq!(apply(&e, ids, "gimp:edge-neon", vec![])[4 * 27..4 * 28], [0, 0, 0, 255]);
    // Focus blur keeps a flat colour.
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    assert_eq!(apply(&e, ids, "gimp:focus-blur", vec![])[..4], [255, 0, 0, 255]);
}

#[test]
fn artistic_filters_keep_a_flat_colour_as_their_sources_say() {
    for name in ["gimp:tile-glass", "gimp:slic", "gimp:waterpixels"] {
        let e = MemEngine::new();
        let ids = doc(&e, RED);
        let data = apply(&e, ids, name, vec![]);
        assert!(data.chunks(4).all(|p| p == [255, 0, 0, 255]), "{name}: {:?}", &data[..4]);
    }
    // Apply Canvas: depth 4 adds the texture value itself; the first cell of the table is 0, the second +5/255.
    let e = MemEngine::new();
    let ids = doc(&e, Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
    let data = apply(&e, ids, "gimp:apply-canvas", vec![]);
    assert_eq!([data[0], data[4]], [0, 5]);
}

#[test]
fn distort_and_map_filters_run_and_keep_what_their_sources_keep() {
    // Flat colour through filters that only move pixels (or take neighbours) stays flat.
    for name in ["gimp:value-propagate", "gimp:fractal-trace", "gimp:illusion", "gimp:little-planet", "gimp:recursive-transform"] {
        let e = MemEngine::new();
        let ids = doc(&e, RED);
        let data = apply(&e, ids, name, vec![]);
        assert_eq!(data[4 * 27..4 * 28], [255, 0, 0, 255], "{name}");
    }
    for name in ["gimp:apply-lens", "gimp:engrave", "gimp:newsprint", "gimp:panorama-projection", "gimp:tile-paper"] {
        let e = MemEngine::new();
        let ids = doc(&e, RED);
        assert_eq!(apply(&e, ids, name, vec![]).len(), 8 * 8 * 4, "{name}");
    }
    // Paper Tile with one tile covering the layer and an inverted background: the tile moves, the gap shows cyan.
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    let data = apply(&e, ids, "gimp:tile-paper", vec![("move-rate", Value::Float(100.0))]);
    assert!(data.chunks(4).all(|p| p == [255, 0, 0, 255] || p == [0, 255, 255, 255]));
    assert!(data.chunks(4).any(|p| p == [0, 255, 255, 255]));
}

#[test]
fn generic_filters_follow_the_matrix_and_distance_rules() {
    // The default matrix (only the centre) changes nothing.
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    assert_eq!(apply(&e, ids, "gimp:convolution-matrix", vec![])[..4], [255, 0, 0, 255]);
    // A matrix summing to zero is normalised to offset 0.5: a flat layer becomes mid gray (linear), alpha kept at 0.5 offset.
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    let data = apply(&e, ids, "gimp:convolution-matrix", vec![("c3", Value::Float(1.0)), ("c2", Value::Float(-1.0)), ("alpha", Value::Bool(false))]);
    assert_eq!(data[4 * 27..4 * 28], [188, 188, 188, 255]);
    // Distance Map with the abyss below the threshold: the border is 1 step away, the centre of 8×8 is 4, normalised.
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    let data = apply(&e, ids, "gimp:distance-map", vec![("metric", Value::Int(1))]);
    assert!(data[0] < data[4 * 27]);
    assert_eq!(data[4 * 27..4 * 28], [255, 255, 255, 255]);
    // A flat layer has a flat normal map pointing straight up.
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    assert_eq!(apply(&e, ids, "gimp:normal-map", vec![])[4 * 27..4 * 28], [128, 128, 255, 255]);
}

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };

#[test]
fn checkerboard_cells_alternate_from_the_offset() {
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    let data = apply(&e, ids, "gimp:checkerboard", vec![("x", Value::Int(2)), ("y", Value::Int(2)), ("x-offset", Value::Int(1))]);
    let at = |x: usize, y: usize| data[(y * 8 + x) * 4];
    // Offset 1: column 0 belongs to the cell left of the origin (color 2).
    assert_eq!([at(0, 0), at(1, 0), at(2, 0), at(3, 0), at(1, 2)], [255, 0, 0, 255, 255]);
}

#[test]
fn semi_flatten_only_touches_partly_transparent_pixels() {
    let e = MemEngine::new();
    let opaque = doc(&e, RED);
    assert_eq!(apply(&e, opaque, "gimp:semi-flatten", vec![])[..4], [255, 0, 0, 255]);
    let half = doc(&e, Rgba { a: 0.5, ..RED });
    let out = apply(&e, half, "gimp:semi-flatten", vec![]);
    // Mixed with white in linear light.
    assert_eq!((out[0], out[3]), (255, 255));
    assert!((186..=189).contains(&out[1]), "{}", out[1]);
}

#[test]
fn flat_images_are_unchanged_by_shift_antialias_and_snn() {
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    // SNN reads transparent black outside the layer (as GEGL does), so the radius stays smaller than the image.
    for (name, args) in [("gimp:shift", vec![]), ("gimp:antialias", vec![]), ("gimp:snn-mean", vec![("radius", Value::Int(2))])] {
        assert_eq!(apply(&e, ids, name, args)[..4], [255, 0, 0, 255], "{name}");
    }
}

#[test]
fn render_and_edge_filters_follow_their_sources() {
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    // Bayer 2×2: (value + 0.5) / 4 for the matrix {{0, 2}, {3, 1}}.
    let data = apply(&e, ids, "gimp:bayer-matrix", vec![]);
    assert_eq!([data[0], data[4], data[32], data[36]], [32, 159, 223, 96]);
    // A flat image has no gradient and no difference of Gaussians.
    let flat = doc(&e, RED);
    assert_eq!(apply(&e, flat, "gimp:image-gradient", vec![])[..4], [0, 0, 0, 255]);
    let flat = doc(&e, RED);
    assert_eq!(apply(&e, flat, "gimp:difference-of-gaussians", vec![])[..4], [0, 0, 0, 255]);
    let flat = doc(&e, RED);
    assert_eq!(apply(&e, flat, "gimp:tile-seamless", vec![])[..4], [255, 0, 0, 255]);
}

#[test]
fn a_maze_is_carved_from_the_inner_cell_and_the_others_run() {
    let e = MemEngine::new();
    let ids = doc(&e, RED);
    // 8×8 with 1-pixel cells: 7×7 maze, border cells stay walls (background), (1, 1) is a passage (foreground).
    let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let data = apply(&e, ids, "gimp:maze", vec![("x", Value::Int(1)), ("y", Value::Int(1)), ("fg-color", Value::Color(black)), ("bg-color", Value::Color(RED))]);
    assert_eq!(data[..4], [255, 0, 0, 255]);
    assert_eq!(data[(8 + 1) * 4..][..4], [0, 0, 0, 255]);
    for name in ["gimp:sinus", "gimp:softglow", "gimp:photocopy"] {
        let ids = doc(&e, RED);
        assert_eq!(apply(&e, ids, name, vec![]).len(), 8 * 8 * 4, "{name}");
    }
}
