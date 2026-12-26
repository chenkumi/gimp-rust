//! Blinds / Small Tiles / Retinex:鎖住從原始碼讀出的取樣位置。
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, ProcedureCall, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

#[test]
fn classic_filters_run() {
    let e = MemEngine::new();
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 8, h: 8 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Perceptual, background: Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }), resolution: Default::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let run = |name: &str, args: Vec<(&str, Value)>| {
        e.execute(Command::ApplyFilter { doc, layer, filter: ProcedureCall { name: name.into(), args: args.into_iter().map(|(k, v)| (k.to_owned(), v)).collect() }, region: None }).unwrap();
        let data = e.flatten(doc).unwrap().data;
        e.undo(doc).unwrap();
        data
    };
    // Blinds 預設水平:列序收縮,最上面一列露出白色背景,每段中點(第 1 列)不動。
    let blinds = run("gimp:blinds", vec![("num-segments", Value::Int(2)), ("angle-displacement", Value::Int(90))]);
    assert_eq!(&blinds[..4], [255, 255, 255, 255]);
    assert_eq!(&blinds[2 * 8 * 4..][..4], [255, 0, 0, 255]);
    // Small Tiles:純色鋪磚不變;背景層沒有 alpha,opacity 不起作用(同原版)。
    let tiles = run("gimp:small-tiles", vec![("opacity", Value::Int(50))]);
    assert_eq!(&tiles[..4], [255, 0, 0, 255]);
    // Retinex:平坦影像的比值全是 0、範圍是 0,原版輸出全黑。
    let retinex = run("gimp:retinex", vec![]);
    assert_eq!(&retinex[..4], [0, 0, 0, 255]);
}
