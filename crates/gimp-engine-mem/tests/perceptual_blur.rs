//! 模糊類濾鏡的 `perceptual`:在編碼值上算。

use gimp_engine::command::ProcedureCall;
use gimp_engine::*;
use gimp_engine_mem::MemEngine;

/// 左半黑右半白的 64×8 影像。
fn doc(e: &MemEngine) -> (DocId, LayerId) {
    let d = e
        .execute(Command::NewDocument { size: Size { w: 64, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Default::default(), icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(d).unwrap().layers[0].id;
    let pixels: Vec<u8> = (0..64 * 8).flat_map(|i| if i % 64 < 32 { [0, 0, 0, 255] } else { [255; 4] }).collect();
    e.execute(Command::ReplacePixels { doc: d, layer, size: Size { w: 64, h: 8 }, rgba: std::sync::Arc::new(pixels), keep_alpha: false }).unwrap();
    (d, layer)
}

/// 交界兩側像素的平均。
fn middle(e: &MemEngine, d: DocId) -> u32 {
    let px = e.flatten(d).unwrap().data;
    (u32::from(px[(4 * 64 + 31) * 4]) + u32::from(px[(4 * 64 + 32) * 4])).div_ceil(2)
}

#[test]
fn perceptual_blurs_average_the_encoded_values_and_survive_xcf() {
    for (name, radius) in [("gimp:gaussian-blur-fir", "std-dev-x"), ("gimp:gaussian-blur", "radius"), ("gimp:motion-blur-linear", "length")] {
        for (perceptual, expected) in [(false, 188), (true, 128)] {
            let e = MemEngine::new();
            let (d, layer) = doc(&e);
            let size = if name == "gimp:motion-blur-linear" { 16.0 } else { 6.0 };
            let mut filter = ProcedureCall::new(name).arg(radius, Value::Float(size));
            if perceptual {
                filter = filter.arg("perceptual", Value::Bool(true));
            }
            e.execute(Command::AddEffect { doc: d, layer, filter, at: None }).unwrap();
            let got = middle(&e, d);
            assert!(got.abs_diff(expected) <= 6, "{name} perceptual={perceptual}: {got}");
            let path = std::env::temp_dir().join(format!("gimp-rust-perceptual-{}-{perceptual}-{}.xcf", &name[5..], std::process::id()));
            e.execute(Command::SaveCopy { doc: d, path: path.clone() }).unwrap();
            let again = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
            std::fs::remove_file(path).ok();
            assert_eq!(e.flatten(again).unwrap().data, e.flatten(d).unwrap().data, "{name} perceptual={perceptual}");
        }
    }
}

#[test]
fn perceptual_changes_unsharp_mask_and_high_pass() {
    for name in ["gimp:unsharp-mask", "gimp:high-pass"] {
        let run = |perceptual: bool| {
            let e = MemEngine::new();
            let (d, layer) = doc(&e);
            // 灰色的交界:黑白的話銳利化兩邊都截斷,看不出差別。
            let pixels: Vec<u8> = (0..64 * 8).flat_map(|i| if i % 64 < 32 { [64, 64, 64, 255] } else { [192, 192, 192, 255] }).collect();
            e.execute(Command::ReplacePixels { doc: d, layer, size: Size { w: 64, h: 8 }, rgba: std::sync::Arc::new(pixels), keep_alpha: false }).unwrap();
            let filter = ProcedureCall::new(name).arg("std-dev", Value::Float(4.0)).arg("perceptual", Value::Bool(perceptual));
            e.execute(Command::ApplyFilter { doc: d, layer, filter, region: None }).unwrap();
            e.flatten(d).unwrap().data
        };
        assert_ne!(run(false), run(true), "{name}");
    }
}
