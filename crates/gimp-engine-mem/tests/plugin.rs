//! Python 外掛:探索、執行、失敗時不動影像;第二版協定的多圖層、回呼、進度與記憶體上限。需要系統有 Python。外掛表是行程共用的,所以只有一個測試。

use gimp_engine::command::LayerPosition;
use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, LayerKind, PixelFormat, ProcedureCall, Rect, Resolution, Rgba, Size, Unit, Value};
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

/// 第二版協定:把下面那層複製到作用中圖層、在下面那層呼叫反相、回報進度;`hog` 超過記憶體上限。
const TALKER: &str = r#"
import json, sys
if sys.argv[1] == "--query":
    print(json.dumps({"protocol": 2, "procedures": [{"name": "swap"}, {"name": "hog", "max_memory_mib": 200}]}))
    sys.exit()
def send(message, data=b""):
    sys.stdout.buffer.write((json.dumps(message) + "\n").encode() + data)
    sys.stdout.buffer.flush()
def ask(message, data=b""):
    send(message, data)
    reply = json.loads(sys.stdin.buffer.readline())
    reply["data"] = sys.stdin.buffer.read(reply.get("bytes", 0))
    return reply
header = json.loads(sys.stdin.buffer.readline())
if sys.argv[2] == "hog":
    block = bytearray(600 * 1024 * 1024)
    sys.exit()
layers = ask({"op": "layers"})["layers"]
below = [l for l in layers if not l["active"]][0]
assert not ask({"op": "call", "layer": below["id"], "procedure": "plugin:swap"})["ok"]
send({"op": "progress", "fraction": 0.5, "message": "halfway"})
pixels = ask({"op": "read", "layer": below["id"]})["data"]
assert ask({"op": "write", "bytes": len(pixels)}, pixels)["ok"]
assert ask({"op": "call", "layer": below["id"], "procedure": "gimp:invert"})["ok"]
"#;

#[test]
fn a_python_plugin_filters_the_layer() {
    let dir = std::env::temp_dir().join(format!("gimp-rust-plugins-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("negate.py"), PLUGIN).unwrap();
    std::fs::write(dir.join("talker.py"), TALKER).unwrap();
    std::fs::write(dir.join("readme.txt"), "not a plug-in").unwrap();
    assert_eq!(gimp_engine_mem::load_plugins(&dir).unwrap(), 4);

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

    // 作用中圖層(上)拿到下層的顏色,下層被反相;一次復原就全部回去。
    let top = e.execute(Command::AddLayer { doc, name: "Top".into(), kind: LayerKind::Raster, at: LayerPosition::Top }).unwrap().created_layers[0];
    let pixel = |layer| e.read_layer(doc, layer, Rect::new(0, 0, 1, 1)).unwrap().0.data[..4].to_vec();
    e.execute(Command::ApplyFilter { doc, layer: top, filter: ProcedureCall::new("plugin:swap"), region: None }).unwrap();
    assert_eq!((pixel(top), pixel(layer)), (vec![255, 9, 0, 255], vec![0, 246, 255, 255]));
    e.undo(doc).unwrap();
    assert_eq!(pixel(layer), [255, 9, 0, 255]);

    let error = e.execute(Command::ApplyFilter { doc, layer: top, filter: ProcedureCall::new("plugin:hog"), region: None }).unwrap_err();
    assert!(format!("{error:?}").contains("MemoryError"), "{error:?}");
    let _ = std::fs::remove_dir_all(dir);
}
