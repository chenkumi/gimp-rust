//! 高位元文件要能執行的指令(`apply.rs` 的允許清單)。

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{projective, BlendSpace, ColorSpace, Command, Engine, PathNode, PathStroke, PixelFormat, Point, Precision, Rect, Resolution, Rgba, Size, TextParams, TransferFunction, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn path_selection_and_text_commands_work_at_high_precision() {
    for precision in [Precision::U16, Precision::F32] {
        let e = MemEngine::new();
        let space = ColorSpace { transfer: if precision == Precision::F32 { TransferFunction::Linear } else { TransferFunction::Srgb }, ..ColorSpace::SRGB };
        let white = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        let doc = e
            .execute(Command::NewDocument { size: Size { w: 64, h: 64 }, format: PixelFormat { precision, ..PixelFormat::RGBA8 }, color_space: space, blend_space: BlendSpace::Linear, background: Some(white), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
            .unwrap()
            .created_docs[0];
        let run = |command: Command| e.execute(command).unwrap_or_else(|err| panic!("{precision:?}: {err:?}"));
        let node = |v: f32| PathNode { pos: (v, v), handle_in: (v, v), handle_out: (v, v) };
        run(Command::EditPath { doc, strokes: vec![PathStroke { nodes: vec![node(1.0), node(20.0)], closed: false }] });
        run(Command::TransformPath { doc, matrix: projective([1.0, 0.0, 0.0, 1.0, 3.0, 0.0]) });
        assert_eq!(e.document(doc).unwrap().paths[0].strokes[0].nodes[0].pos, (4.0, 1.0));
        run(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(8, 8, 32, 32)) });
        run(Command::DistortSelection { doc, threshold: 0.5, spread: 8, granularity: 4, smooth: 2.0, smooth_h: true, smooth_v: true, seed: 0 });
        assert!(e.document(doc).unwrap().selection_bounds.is_some());
        run(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None });
        let before = e.flatten(doc).unwrap().data;
        run(Command::AddTextLayer { doc, text: TextParams { text: "A".into(), color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, ..Default::default() }, at: Point { x: 4, y: 4 } });
        assert_ne!(e.flatten(doc).unwrap().data, before, "{precision:?}: the text shows");
    }
}
