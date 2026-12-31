//! PSD 的影像層級資料與圖層屬性:匯出再開回要保留。

use gimp_engine::command::{LayerPatch, SelectionOp, SelectionShape};
use gimp_engine::*;
use gimp_engine_mem::MemEngine;

#[test]
fn channels_guides_unit_layer_flags_and_metadata_survive_a_round_trip() {
    for format in [PixelFormat::RGBA8, PixelFormat { precision: Precision::U16, ..PixelFormat::RGBA8 }] {
        let e = MemEngine::new();
        let d = e
            .execute(Command::NewDocument { size: Size { w: 16, h: 8 }, format, color_space: ColorSpace::SRGB, blend_space: if format.precision == Precision::U8 { BlendSpace::Perceptual } else { BlendSpace::Linear }, background: None, resolution: Default::default(), unit: Unit::Millimeter, icc_profile: None })
            .unwrap()
            .created_docs[0];
        let layer = e.document(d).unwrap().layers[0].id;
        e.execute(Command::SetLayer { doc: d, layer, patch: LayerPatch { lock_alpha: Some(true), color_tag: Some(6), ..Default::default() } }).unwrap();
        e.execute(Command::Select { doc: d, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(2, 1, 5, 4)) }).unwrap();
        e.execute(Command::SaveSelectionToChannel { doc: d }).unwrap();
        let channel = e.document(d).unwrap().channels[0].id;
        e.execute(Command::RenameChannel { doc: d, channel, name: "天空".into() }).unwrap();
        e.execute(Command::SetChannelProps { doc: d, channel, visible: None, color: Some(Rgba { r: 0.0, g: 1.0, b: 0.0, a: 0.25 }), show_masked: None }).unwrap();
        e.execute(Command::AddGuide { doc: d, orientation: Orientation::Vertical, position: 3 }).unwrap();
        e.execute(Command::AddGuide { doc: d, orientation: Orientation::Horizontal, position: 5 }).unwrap();
        let mut values = vec![String::new(); e.metadata(d).unwrap().1.len()];
        values[0] = "Title".into();
        // 引擎目前不能改高位元影像的中繼資料。
        let titled = format.precision == Precision::U8;
        if titled {
            e.execute(Command::SetMetadata { doc: d, values }).unwrap();
        }

        let path = std::env::temp_dir().join(format!("gimp-rust-psd-resources-{:?}-{}.psd", format.precision, std::process::id()));
        e.execute(Command::ExportImage { doc: d, path: path.clone(), format: None, options: vec![] }).unwrap();
        let opened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
        std::fs::remove_file(path).ok();

        let (a, b) = (e.document(d).unwrap(), e.document(opened).unwrap());
        assert_eq!((b.unit, b.layers.len()), (Unit::Millimeter, 1));
        assert!(b.layers[0].flags.lock_alpha);
        assert_eq!(b.layers[0].flags.color_tag, 6);
        assert_eq!(b.active_layer, Some(b.layers[0].id));
        let guides = |i: &DocumentInfo| i.guides.iter().map(|g| (g.orientation, g.position)).collect::<Vec<_>>();
        assert_eq!(guides(&a), guides(&b));
        assert_eq!(b.channels.len(), 1);
        assert_eq!(b.channels[0].name, "天空");
        assert_eq!(b.channels[0].color, a.channels[0].color);
        let selected = |doc, channel| {
            e.execute(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::FromChannel(channel) }).unwrap();
            e.document(doc).unwrap().selection_bounds
        };
        assert_eq!(selected(opened, b.channels[0].id), Some(Rect::new(2, 1, 5, 4)));
        assert_eq!(selected(d, a.channels[0].id), Some(Rect::new(2, 1, 5, 4)));
        if titled {
            assert_eq!(e.metadata(opened).unwrap().1[0], "Title");
        }
    }
}

/// 純色形狀圖層讀成向量圖層,向量遮罩存成同名路徑(`get_layer_path`、`get_vector_layer`)。
#[test]
fn a_solid_shape_layer_opens_as_a_vector_layer() {
    let e = MemEngine::new();
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ag-psd-vector-shape.psd");
    let d = e.execute(Command::OpenDocument { path: file.into() }).unwrap().created_docs[0];
    let info = e.document(d).unwrap();
    let layer = info.layers.iter().find(|l| l.kind == LayerKind::Vector).expect("a vector layer");
    let params = layer.vector.as_ref().unwrap();
    let path = info.paths.iter().find(|p| p.id == params.path).unwrap();
    assert_eq!(path.name, layer.name);
    assert!(!layer.has_mask, "the mask rendered from the vector data is dropped");
    let stroke = params.stroke.as_ref().unwrap();
    assert!((stroke.width - 4.38).abs() < 0.01);
    assert_eq!(stroke.style.dashes, [4.0, 2.0]);
    let fill = params.fill.unwrap();
    assert!((fill.r - 186.15 / 255.0).abs() < 0.01 && (fill.g - 65.15 / 255.0).abs() < 0.01);
}
