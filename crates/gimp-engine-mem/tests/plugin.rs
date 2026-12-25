//! Python 外掛:探索、執行、失敗時不動影像。需要系統有 Python。外掛表是行程共用的,所以只有一個測試。

use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, PixelFormat, ProcedureCall, Resolution, Rgba, Size, Unit, Value};
use gimp_engine_mem::MemEngine;

const PLUGIN: &str = r#"
import json, sys
if sys.argv[1] == "--query":
    print(json.dumps({"procedures": [
        {"name": "negate", "label": "Negate", "params": [{"name": "green", "label": "Green", "type": "int", "default": 7, "range": [0, 255]}]},
        {"name": "broken"}]}))
else:
    header = json.loads(sys.stdin.buffer.readline())
    data = bytearray(sys.stdin.buffer.read())
    if sys.argv[2] == "broken":
        sys.exit("it broke")
    for i in range(0, len(data), 4):
        data[i] = 255 - data[i]
        data[i + 1] = header["args"]["green"]
    sys.stdout.buffer.write(data)
"#;

#[test]
fn a_python_plugin_filters_the_layer() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-plugins-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("negate.py"), PLUGIN).unwrap();
    std::fs::write(dir.join("readme.txt"), "not a plug-in").unwrap();
    assert_eq!(gimp_engine_mem::load_plugins(&dir).unwrap(), 2);

    let e = MemEngine::new();
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let doc = e
        .execute(Command::NewDocument { size: Size { w: 300, h: 300 }, format: PixelFormat::RGBA8, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(red), resolution: Resolution::default(), unit: Unit::Pixel, icc_profile: None })
        .unwrap()
        .created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    let run = |filter| e.execute(Command::ApplyFilter { doc, layer, filter, region: None });
    run(ProcedureCall::new("plugin:negate")).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data[..4], [0, 7, 0, 255]);
    let mut call = ProcedureCall::new("plugin:negate");
    call.args.push(("green".into(), Value::Int(9)));
    run(call).unwrap();
    assert_eq!(e.flatten(doc).unwrap().data[..4], [255, 9, 0, 255]);

    let error = run(ProcedureCall::new("plugin:broken")).unwrap_err();
    assert!(format!("{error:?}").contains("it broke"), "{error:?}");
    assert_eq!(e.flatten(doc).unwrap().data[..4], [255, 9, 0, 255]);
    let _ = std::fs::remove_dir_all(dir);
}
