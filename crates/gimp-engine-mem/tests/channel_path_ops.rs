//! 通道與路徑的新增、排序、合併,路徑的 SVG 匯出與匯入(`gimppath-export.c` / `gimppath-import.c`)。

use gimp_engine::{BlendSpace, ColorSpace, Command, DocId, Engine, PathNode, PathStroke, PixelFormat, Resolution, Size, Unit};
use gimp_engine_mem::MemEngine;

fn doc(e: &MemEngine) -> DocId {
    e.execute(Command::NewDocument {
        size: Size { w: 200, h: 100 },
        format: PixelFormat::RGBA8,
        color_space: ColorSpace::SRGB,
        blend_space: BlendSpace::Linear,
        background: None,
        resolution: Resolution::default(),
        unit: Unit::Pixel,
        icc_profile: None,
    })
    .unwrap()
    .created_docs[0]
}

fn names(e: &MemEngine, d: DocId) -> Vec<String> {
    e.document(d).unwrap().paths.iter().map(|p| p.name.clone()).collect()
}

fn curve(closed: bool) -> PathStroke {
    let node = |x: f32, y: f32| PathNode { pos: (x, y), handle_in: (x - 5.0, y), handle_out: (x + 5.0, y) };
    PathStroke { nodes: vec![node(10.0, 20.0), node(50.0, 60.0), node(90.0, 20.0)], closed }
}

#[test]
fn channels_and_paths_are_added_named_and_reordered() {
    let e = MemEngine::new();
    let d = doc(&e);
    for _ in 0..2 {
        e.execute(Command::NewChannel { doc: d }).unwrap();
    }
    let channels = e.document(d).unwrap().channels.clone();
    assert_eq!(channels.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Channel #1", "Channel"]);
    assert_eq!(channels[0].color.a, 0.5);
    e.execute(Command::MoveChannel { doc: d, channel: channels[0].id, by: 1 }).unwrap();
    assert_eq!(e.document(d).unwrap().channels[1].id, channels[0].id);

    for name in ["A", "B"] {
        e.execute(Command::AddPath { doc: d, name: name.into(), strokes: vec![curve(false)] }).unwrap();
    }
    assert_eq!(names(&e, d), ["B", "A"]);
    let b = e.document(d).unwrap().paths[0].id;
    e.execute(Command::MovePath { doc: d, path: b, by: 1 }).unwrap();
    assert_eq!(names(&e, d), ["A", "B"]);
    e.execute(Command::MergeVisiblePaths { doc: d }).unwrap();
    assert_eq!(names(&e, d), ["A"]);
    assert_eq!(e.document(d).unwrap().paths[0].strokes.len(), 2);
    assert!(e.execute(Command::MergeVisiblePaths { doc: d }).is_err(), "one path only");
}

#[test]
fn exported_svg_reads_back_and_shapes_and_transforms_are_imported() {
    let e = MemEngine::new();
    let d = doc(&e);
    e.execute(Command::AddPath { doc: d, name: "a<b".into(), strokes: vec![curve(true), curve(false)] }).unwrap();
    let svg = e.export_paths(d, None).unwrap();
    assert!(svg.contains("viewBox=\"0 0 200 100\"") && svg.contains("<title>a&lt;b</title>"), "{svg}");
    let other = doc(&e);
    e.execute(Command::ImportPaths { doc: other, svg, merge: false, scale: false }).unwrap();
    let got = e.document(other).unwrap().paths[0].clone();
    assert_eq!(got.name, "a<b");
    // 開放筆劃兩端朝外的控制柄不在 SVG 裡(GIMP 的匯出也一樣)。
    let mut open = curve(false);
    open.nodes[0].handle_in = open.nodes[0].pos;
    open.nodes[2].handle_out = open.nodes[2].pos;
    assert_eq!(got.strokes[1], open);
    let closed = &got.strokes[0];
    assert!(closed.closed && closed.nodes.len() == 3);
    assert_eq!((closed.nodes[0].handle_in, closed.nodes[2].handle_out), ((5.0, 20.0), (95.0, 20.0)));

    let shapes = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50">
        <g transform="translate(10,5)"><rect id="box" width="20" height="10"/></g><polygon points="0,0 10,0 10,10"/></svg>"#;
    let third = doc(&e);
    e.execute(Command::ImportPaths { doc: third, svg: shapes.into(), merge: false, scale: true }).unwrap();
    let paths = e.document(third).unwrap().paths.clone();
    assert_eq!(paths.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Imported Path", "box"]);
    // 影像是 SVG 的兩倍大,縮放後座標加倍。
    assert_eq!(paths[1].strokes[0].nodes[0].pos, (20.0, 10.0));
    assert_eq!(paths[1].strokes[0].nodes[2].pos, (60.0, 30.0));
}

#[test]
fn an_inactive_component_is_not_painted_and_an_invisible_one_is_not_shown() {
    use gimp_engine::command::Components;
    let e = MemEngine::new();
    let d = doc(&e);
    let layer = e.document(d).unwrap().layers[0].id;
    let set = |visible, active| e.execute(Command::SetComponents { doc: d, components: Components { visible, active } }).unwrap();
    set([true; 4], [false, true, true, true]);
    e.execute(Command::Fill { doc: d, layer, color: gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } }).unwrap();
    assert_eq!(e.flatten(d).unwrap().data[..4], [0, 255, 255, 255]);
    let request = gimp_engine::RenderRequest { doc: d, level: 0, region: gimp_engine::Rect::new(0, 0, 200, 100), output: ColorSpace::SRGB, format: gimp_engine::DisplayFormat::Bgra8, prefer_gpu: false, include_pending: false };
    set([true, false, true, true], [true; 4]);
    let batch = e.render_tiles(&request, &[]).unwrap();
    let gimp_engine::TilePixels::Cpu(px) = &batch.tiles[0].pixels else { panic!("CPU tiles") };
    assert_eq!(px[..4], [255, 0, 0, 255], "BGRA: green hidden");
    assert_eq!(e.flatten(d).unwrap().data[..4], [0, 255, 255, 255], "export is not affected");
}
