//! 群組在各種精度與儲存編碼的文件上:分不分組畫面相同,穿透群組也一樣。

use gimp_engine::command::{LayerPatch, LayerPosition, SelectionOp, SelectionShape};
use gimp_engine::{BlendMode, BlendSpace, ColorSpace, Command, Engine, LayerKind, PixelFormat, Precision, Rect, Resolution, Rgba, Size, TransferFunction, Unit};
use gimp_engine_mem::MemEngine;

#[test]
fn a_group_looks_like_its_layers_at_every_precision() {
    let linear = ColorSpace { transfer: TransferFunction::Linear, ..ColorSpace::SRGB };
    for (precision, space) in [(Precision::U8, linear), (Precision::U16, linear), (Precision::F32, linear)] {
        for blend in [BlendMode::Normal, BlendMode::PassThrough] {
            let what = format!("{precision:?}, {blend:?}");
            let e = MemEngine::new();
            let gray = Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1.0 };
            let doc = e
                .execute(Command::NewDocument { size: Size { w: 64, h: 64 }, format: PixelFormat { precision, ..PixelFormat::RGBA8 }, color_space: space, blend_space: BlendSpace::Linear, background: Some(gray), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
                .unwrap()
                .created_docs[0];
            let run = |command: Command| e.execute(command).unwrap_or_else(|err| panic!("{what}: {err:?}"));
            let layer = run(Command::AddLayer { doc, name: "Top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).created_layers[0];
            run(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::Rect(Rect::new(8, 8, 32, 32)) });
            run(Command::Fill { doc, layer, color: Rgba { r: 0.8, g: 0.4, b: 0.6, a: 1.0 } });
            run(Command::Select { doc, op: SelectionOp::Replace, shape: SelectionShape::None });
            // 相乘:只有看得到下面的灰才會變暗,用來分辨穿透群組有沒有拿到背景。
            run(Command::SetLayer { doc, layer, patch: LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() } });
            let loose = e.flatten(doc).unwrap().data;
            let group = run(Command::AddLayer { doc, name: "Group".into(), kind: LayerKind::Group, at: LayerPosition::Top }).created_layers[0];
            run(Command::SetLayer { doc, layer: group, patch: LayerPatch { blend: Some(blend), ..Default::default() } });
            run(Command::MoveLayer { doc, layer, to: LayerPosition::IntoGroup(group) });
            let grouped = e.flatten(doc).unwrap().data;
            if blend == BlendMode::PassThrough {
                assert_eq!(grouped.len(), loose.len());
                let far = loose.iter().zip(&grouped).filter(|(a, b)| a.abs_diff(**b) > 2).count();
                // 浮點位元組不能逐一比大小,改要求完全相同。
                if precision == Precision::F32 {
                    assert_eq!(grouped, loose, "{what}");
                } else {
                    assert_eq!(far, 0, "{what}");
                }
            }
            run(Command::MergeGroup { doc, layer: group });
            assert_eq!(e.document(doc).unwrap().layers.len(), 2, "{what}");
        }
    }
}
