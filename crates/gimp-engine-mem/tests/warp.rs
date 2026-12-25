//! Warp 提交(`gegl:map-relative`):位移圖決定每個像素取樣的位置。

use std::sync::Arc;

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::render::{DisplayFormat, RenderRequest, TilePixels};
use gimp_engine::warp::{WarpBehavior, WarpMap, WarpParams, WarpStroke};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DocId, Engine, Interpolation, LayerId, PixelFormat, Rect, Resolution, Rgba, Size,
};
use gimp_engine_mem::MemEngine;

const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };

/// 64×64 白底,x 20…29 的紅色直條。
fn setup() -> (MemEngine, DocId, LayerId) {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 64, h: 64 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Perceptual,
            background: Some(WHITE),
            resolution: Resolution::default(),
            unit: Default::default(),
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(20, 0, 10, 64)) }).unwrap();
    e.execute(Command::Fill { doc, layer, color: RED }).unwrap();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None }).unwrap();
    (e, doc, layer)
}

fn drag_right() -> Arc<WarpMap> {
    let mut map = WarpMap::new(Rect::new(0, 0, 64, 64));
    let mut stroke = WarpStroke::new(WarpParams { behavior: WarpBehavior::Move, size: 20.0, hardness: 0.5, strength: 100.0, spacing: 10.0 });
    map.stroke(&mut stroke, &[(25.0, 32.0), (31.0, 32.0)]);
    Arc::new(map)
}

fn red(e: &MemEngine, doc: DocId, x: u32, y: u32) -> bool {
    let f = e.flatten(doc).unwrap();
    let i = ((y * 64 + x) * 4) as usize;
    f.data[i + 1] < 128
}

#[test]
fn a_move_stroke_drags_the_pixels_along_and_leaves_the_rest_alone() {
    let (e, doc, layer) = setup();
    assert!(!red(&e, doc, 31, 32));
    e.execute(Command::Warp { doc, layer, map: drag_right(), interpolation: Interpolation::None }).unwrap();
    assert!(red(&e, doc, 31, 32), "the bar was pulled to the right under the brush");
    // The far corners are untouched, and so are rows outside the brush.
    assert!(!red(&e, doc, 5, 5) && red(&e, doc, 25, 2) && !red(&e, doc, 31, 2));
    assert_eq!(e.undo_state(doc).unwrap().undo_label().map(str::to_owned).as_deref(), Some("Warp transform"));
    e.undo(doc).unwrap();
    assert!(!red(&e, doc, 31, 32), "undo restores the layer");
}

#[test]
fn the_selection_limits_where_the_warp_shows() {
    let (e, doc, layer) = setup();
    e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(0, 0, 64, 20)) }).unwrap();
    e.execute(Command::Warp { doc, layer, map: drag_right(), interpolation: Interpolation::None }).unwrap();
    assert!(!red(&e, doc, 31, 32), "outside the selection nothing changes");
}

#[test]
fn a_blank_map_changes_nothing_with_any_interpolation() {
    let (e, doc, layer) = setup();
    let before = e.flatten(doc).unwrap().data;
    for interpolation in [Interpolation::Linear, Interpolation::Cubic, Interpolation::NoHalo, Interpolation::LoHalo] {
        e.execute(Command::Warp { doc, layer, map: Arc::new(WarpMap::new(Rect::new(0, 0, 64, 64))), interpolation }).unwrap();
        assert_eq!(e.flatten(doc).unwrap().data, before, "{interpolation:?}");
    }
}

#[test]
fn the_preview_shows_the_warp_without_touching_the_document_and_matches_the_commit() {
    let (e, doc, layer) = setup();
    let shown = |pending: bool, level: u8| {
        let request = RenderRequest { doc, level, region: Rect::new(0, 0, 64, 64), format: DisplayFormat::Bgra8, output: ColorSpace::SRGB, include_pending: pending, prefer_gpu: false };
        let batch = e.render_tiles(&request, &[]).unwrap();
        let TilePixels::Cpu(data) = &batch.tiles[0].pixels else { panic!("cpu tiles") };
        let w = batch.tiles[0].width as usize;
        let at = |x: usize, y: usize| data[(y * w + x) * 4 + 1] < 128; // green low = red
        (at(31 >> level, 32 >> level), at(5 >> level, 5 >> level))
    };
    let before = e.flatten(doc).unwrap().data;
    e.preview_warp(doc, Some((layer, drag_right(), Interpolation::None))).unwrap();
    assert_eq!(shown(true, 0), (true, false), "pending render shows the warp");
    assert_eq!(shown(false, 0), (false, false), "the committed render does not");
    assert_eq!(shown(true, 1).1, false);
    assert_eq!(e.flatten(doc).unwrap().data, before);
    e.preview_warp(doc, None).unwrap();
    assert_eq!(shown(true, 0), (false, false), "cleared");
}

#[test]
fn the_abyss_policy_decides_what_is_sampled_outside_the_layer() {
    use gimp_engine::warp::Abyss;
    // A constant shift of 5 pixels to the left: the right edge samples from beyond the layer.
    let shifted = |abyss: Abyss| {
        let (e, doc, layer) = setup();
        e.execute(Command::AddAlphaChannel { doc, layer }).unwrap();
        let mut map = WarpMap::new(Rect::new(0, 0, 64, 64));
        let mut stroke = WarpStroke::new(WarpParams { behavior: WarpBehavior::Move, size: 400.0, hardness: 1.0, strength: 100.0, spacing: 10.0 });
        map.stroke(&mut stroke, &[(2.0, 32.0), (20.0, 32.0), (40.0, 32.0)]);
        map.abyss = abyss;
        e.execute(Command::Warp { doc, layer, map: Arc::new(map), interpolation: Interpolation::None }).unwrap();
        let (buf, _) = e.read_layer(doc, layer, Rect::new(0, 32, 1, 1)).unwrap();
        buf.data[3]
    };
    // The pixels were dragged, so one edge samples from beyond the layer: transparent for None, filled otherwise.
    assert_eq!(shifted(Abyss::None), 0);
    assert_eq!(shifted(Abyss::Clamp), 255);
    assert_eq!(shifted(Abyss::Loop), 255);
}

#[test]
fn animation_frames_scale_the_map_and_the_source_is_untouched() {
    let (e, doc, layer) = setup();
    let before = e.flatten(doc).unwrap().data;
    let n = MemEngine::new();
    let d = n.warp_animation_from(&e, doc, layer, &drag_right(), Interpolation::None, 3).unwrap();
    let info = n.document(d).unwrap();
    assert_eq!(info.layers.len(), 3);
    assert_eq!(info.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Frame 3", "Frame 2", "Frame 1"]);
    let bar_at = |name: &str, x: u32| {
        let l = info.layers.iter().find(|l| l.name == name).unwrap();
        let (buf, _) = n.read_layer(d, l.id, Rect::new(x as i32, 32, 1, 1)).unwrap();
        buf.data[1] < 128
    };
    assert!(!bar_at("Frame 1", 31), "frame 1 is unwarped");
    assert!(bar_at("Frame 3", 31), "the last frame carries the whole map");
    assert_eq!(e.flatten(doc).unwrap().data, before, "the source document did not change");
}

#[test]
fn warp_with_the_mask_being_edited_warps_the_mask() {
    let (e, doc, layer) = setup();
    e.execute(Command::SetLayerMask { doc, layer, mask: Some(gimp_engine::command::MaskInit::White), invert: false }).unwrap();
    e.execute(Command::Warp { doc, layer, map: drag_right(), interpolation: Interpolation::None }).unwrap();
    // The colour bar stays where it was; the (all white) mask has nothing to show of the drag, so the picture is unchanged.
    assert!(!red(&e, doc, 31, 32));
}
