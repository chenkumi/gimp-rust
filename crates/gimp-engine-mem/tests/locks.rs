//! 圖層的鎖定與色彩標籤(`gimpitem.c` 的 `is_*_locked`、`gimp_layer_get_active_mask`)。

use gimp_engine::command::{LayerPatch, LayerPosition};
use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, LayerId, LayerKind, PixelFormat, Point, Resolution, Rgba, Size, Unit};
use gimp_engine_mem::MemEngine;

const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
const BLUE: Rgba = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };

fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w: 8, h: 8 },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: None,
            resolution: Resolution::default(),
            unit: Unit::Pixel,
            icc_profile: None,
        })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    (doc, layer)
}

fn patch(e: &MemEngine, doc: DocId, layer: LayerId, patch: LayerPatch) -> gimp_engine::Result<gimp_engine::CommandOutcome> {
    e.execute(Command::SetLayer { doc, layer, patch })
}

fn pixel(e: &MemEngine, doc: DocId, x: usize, y: usize) -> [u8; 4] {
    e.flatten(doc).unwrap().data[(y * 8 + x) * 4..][..4].try_into().unwrap()
}

#[test]
fn alpha_lock_paints_colour_only_and_group_locks_reach_the_children() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    let half = gimp_engine::command::SelectionShape::Rect(gimp_engine::Rect::new(0, 0, 4, 8));
    e.execute(Command::Select { doc: d, shape: half, op: gimp_engine::command::SelectionOp::Replace }).unwrap();
    e.execute(Command::Fill { doc: d, layer, color: RED }).unwrap();
    e.execute(Command::Select { doc: d, shape: gimp_engine::command::SelectionShape::None, op: gimp_engine::command::SelectionOp::Replace }).unwrap();
    patch(&e, d, layer, LayerPatch { lock_alpha: Some(true), ..Default::default() }).unwrap();
    e.execute(Command::Fill { doc: d, layer, color: BLUE }).unwrap();
    assert_eq!(pixel(&e, d, 1, 1), [0, 0, 255, 255]);
    assert_eq!(pixel(&e, d, 6, 1)[3], 0, "transparent pixels stay transparent");

    let group = e.execute(Command::AddLayer { doc: d, name: "g".into(), kind: LayerKind::Group, at: LayerPosition::Top }).unwrap().created_layers[0];
    e.execute(Command::MoveLayer { doc: d, layer, to: LayerPosition::IntoGroup(group) }).unwrap();
    patch(&e, d, group, LayerPatch { locked: Some(true), ..Default::default() }).unwrap();
    assert!(e.execute(Command::Fill { doc: d, layer, color: RED }).is_err(), "the group's content lock covers its layers");
    patch(&e, d, group, LayerPatch { locked: Some(false), lock_position: Some(true), ..Default::default() }).unwrap();
    assert!(patch(&e, d, layer, LayerPatch { offset: Some(Point { x: 1, y: 0 }), ..Default::default() }).is_err());
    // 顯示鎖不向下傳。
    patch(&e, d, group, LayerPatch { lock_visibility: Some(true), ..Default::default() }).unwrap();
    assert!(patch(&e, d, group, LayerPatch { visible: Some(false), ..Default::default() }).is_err());
    patch(&e, d, layer, LayerPatch { visible: Some(false), ..Default::default() }).unwrap();
}

#[test]
fn locks_and_colour_tag_survive_xcf() {
    let e = MemEngine::new();
    let (d, layer) = doc(&e);
    let set = LayerPatch { locked: Some(true), lock_position: Some(true), lock_alpha: Some(true), lock_visibility: Some(true), color_tag: Some(6), ..Default::default() };
    patch(&e, d, layer, set).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-locks-{}.xcf", std::process::id()));
    e.execute(Command::SaveCopy { doc: d, path: path.clone() }).unwrap();
    let again = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
    std::fs::remove_file(path).ok();
    let l = e.document(again).unwrap().layers[0].clone();
    assert!(l.locked);
    assert_eq!(l.flags, gimp_engine::LayerFlags { lock_position: true, lock_alpha: true, lock_visibility: true, color_tag: 6, clip_to_backdrop: false });
}
