//! 整體效能檢查:每個功能在同一張影像上跑一次,印出耗時與結果像素的雜湊(改最佳化後雜湊必須不變)。
//!
//!   cargo run --profile dist -p gimp-engine-mem --example perf [-- WxH [filter]]

use std::time::Instant;

use gimp_engine::command::{LayerPatch, LayerPosition, MergeType, SelectionOp, SelectionShape, WandOptions};
use gimp_engine::render::RenderRequest;
use gimp_engine::{
    BlendMode, BlendSpace, ColorSpace, Command, DisplayFormat, DocId, Engine, Interpolation, LayerId, LayerKind,
    PixelFormat, Point, ProcedureCall, Rect, Rgba, Rotation, Size, Value,
};
use gimp_engine_mem::MemEngine;

fn hash(e: &MemEngine, doc: DocId) -> u64 {
    let size = e.document(doc).unwrap().size;
    let batch = e
        .render_tiles(
            &RenderRequest { doc, level: 0, region: Rect::new(0, 0, size.w, size.h), output: ColorSpace::SRGB, format: DisplayFormat::Bgra8, prefer_gpu: false, include_pending: false },
            &[],
        )
        .unwrap();
    let mut tiles = batch.tiles;
    tiles.sort_by_key(|t| (t.key.ty, t.key.tx));
    let mut h = 0xcbf29ce484222325u64;
    for t in &tiles {
        if let gimp_engine::TilePixels::Cpu(d) = &t.pixels {
            for &b in d.iter() {
                h = (h ^ b as u64).wrapping_mul(0x100000001b3);
            }
        }
    }
    h
}

/// 兩層文件:下層不透明的漸層加雜訊,上層半透明、Multiply。
fn base(w: u32, h: u32, path: &std::path::Path) -> (MemEngine, DocId, LayerId) {
    if !path.exists() {
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        let mut seed = 1u32;
        for y in 0..h {
            for x in 0..w {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = (seed >> 24) as u8 / 8;
                data.extend_from_slice(&[(x * 255 / w) as u8 ^ n, (y * 255 / h) as u8 + n / 2, if (x / 97 + y / 89) % 2 == 0 { 40 + n } else { 200 - n }, 255]);
            }
        }
        let f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut enc = png::Encoder::new(f, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header().unwrap().write_image_data(&data).unwrap();
    }
    let e = MemEngine::new();
    let doc = e.execute(Command::OpenDocument { path: path.into() }).unwrap().created_docs[0];
    let layer = e.document(doc).unwrap().layers[0].id;
    (e, doc, layer)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let size = args.next().unwrap_or_else(|| "4000x3000".into());
    let only = args.next();
    let (w, h) = size.split_once('x').map(|(a, b)| (a.parse::<u32>().unwrap(), b.parse::<u32>().unwrap())).unwrap();
    let path = std::env::temp_dir().join(format!("gimp-rust-perf-{w}x{h}.png"));
    let run = |name: &str, setup: &dyn Fn(&MemEngine, DocId, LayerId), op: &dyn Fn(&MemEngine, DocId, LayerId) -> Result<(), String>| {
        if only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            return;
        }
        let (e, doc, layer) = base(w, h, &path);
        setup(&e, doc, layer);
        let t = Instant::now();
        let r = op(&e, doc, layer);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        match r {
            Ok(()) => println!("{ms:9.1} ms  {:016x}  {name}", hash(&e, doc)),
            Err(m) => println!("    error  {name}: {m}"),
        }
    };
    let none = |_: &MemEngine, _: DocId, _: LayerId| {};
    let cmd = |e: &MemEngine, c: Command| e.execute(c).map(|_| ()).map_err(|x| x.to_string());

    let e = MemEngine::new();
    for p in e.procedures() {
        let name = p.name.clone();
        run(&name, &none, &|e, doc, layer| cmd(e, Command::ApplyFilter { doc, layer, filter: ProcedureCall::new(&name), region: None }));
        // 預設值多半是恆等(亮度 0 之類),雜湊驗不到運算本身:每個數值參數推離預設值再跑一次。
        let mut tweaked = ProcedureCall::new(&name);
        for q in &p.params {
            if let (Some(Value::Float(d)), Some((_, hi))) = (&q.default, q.range) {
                tweaked.args.push((q.name.clone(), Value::Float(d + ((hi - d) * 0.1).min(10.0))));
            }
        }
        if !tweaked.args.is_empty() {
            run(&format!("{name} *"), &none, &|e, doc, layer| cmd(e, Command::ApplyFilter { doc, layer, filter: tweaked.clone(), region: None }));
        }
    }

    run("open png", &none, &|_, _, _| {
        base(w, h, &path);
        Ok(())
    });
    for ext in ["png", "jpg", "webp"] {
        let out = std::env::temp_dir().join(format!("gimp-rust-perf-out.{ext}"));
        run(&format!("export {ext}"), &none, &|e, doc, _| cmd(e, Command::ExportImage { doc, path: out.clone(), format: None, options: vec![] }));
    }
    let xcf = std::env::temp_dir().join("gimp-rust-perf-out.xcf");
    run("save xcf", &none, &|e, doc, _| cmd(e, Command::SaveDocument { doc, path: xcf.clone() }));
    run("open xcf", &none, &|e, _, _| cmd(e, Command::OpenDocument { path: xcf.clone() }));

    run("scale image 50% linear", &none, &|e, doc, _| cmd(e, Command::ScaleImage { doc, size: Size { w: w / 2, h: h / 2 }, interpolation: Interpolation::Linear }));
    run("scale image 150% cubic", &none, &|e, doc, _| cmd(e, Command::ScaleImage { doc, size: Size { w: w * 3 / 2, h: h * 3 / 2 }, interpolation: Interpolation::Cubic }));
    run("flip image", &none, &|e, doc, _| cmd(e, Command::FlipImage { doc, horizontal: true }));
    run("rotate image 90", &none, &|e, doc, _| cmd(e, Command::RotateImage { doc, rotation: Rotation::Cw90 }));
    let perspective = [0.9, 0.05, 0.1, 0.85, 50.0, 30.0, 0.00002, 0.00001];
    for (n, i) in [("linear", Interpolation::Linear), ("cubic", Interpolation::Cubic), ("nohalo", Interpolation::NoHalo)] {
        run(&format!("perspective transform {n}"), &none, &|e, doc, layer| cmd(e, Command::Transform { doc, layer, matrix: perspective, interpolation: i, resize: Default::default() }));
    }

    let ellipse = SelectionShape::Ellipse { rect: Rect::new(w as i32 / 8, h as i32 / 8, w * 3 / 4, h * 3 / 4), antialias: true };
    let select = |e: &MemEngine, doc: DocId, shape: SelectionShape| cmd(e, Command::Select { doc, op: SelectionOp::Replace, shape });
    let selected = |e: &MemEngine, doc: DocId, _: LayerId| select(e, doc, ellipse.clone()).unwrap();
    run("select ellipse", &none, &|e, doc, _| select(e, doc, ellipse.clone()));
    run("select feather 20", &selected, &|e, doc, _| select(e, doc, SelectionShape::Feather { radius: 20.0 }));
    run("select grow 20", &selected, &|e, doc, _| select(e, doc, SelectionShape::Grow { radius: 20 }));
    run("select invert", &selected, &|e, doc, _| select(e, doc, SelectionShape::Invert));
    run("wand by color", &none, &|e, doc, layer| select(e, doc, SelectionShape::Wand { layer, at: Point { x: 10, y: 10 }, options: WandOptions { contiguous: false, ..Default::default() } }));
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    run("bucket fill whole", &none, &|e, doc, layer| cmd(e, Command::BucketFill { doc, layer, at: Some(Point { x: 10, y: 10 }), also: Vec::new(), color: red, opacity: 1.0, options: WandOptions { threshold: 255.0, ..Default::default() }, mode: Default::default(), border: None }));
    run("fill layer", &none, &|e, doc, layer| cmd(e, Command::Fill { doc, layer, color: red }));
    run("crop to half", &none, &|e, doc, _| cmd(e, Command::Crop { doc, rect: Rect::new(0, 0, w / 2, h / 2), delete_pixels: true }));
    run("flatten", &none, &|e, doc, _| cmd(e, Command::FlattenImage { doc, background: red }));
    run("duplicate layer", &none, &|e, doc, layer| cmd(e, Command::DuplicateLayer { doc, layer }));
    run("new layer", &none, &|e, doc, _| cmd(e, Command::AddLayer { doc, name: "n".into(), kind: LayerKind::Raster, at: LayerPosition::Top }));

    let layered = |e: &MemEngine, doc: DocId, layer: LayerId| {
        for mode in [BlendMode::Multiply, BlendMode::Normal, BlendMode::Screen, BlendMode::Overlay] {
            let top = e.execute(Command::DuplicateLayer { doc, layer }).unwrap().created_layers[0];
            e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { blend: Some(mode), opacity: Some(0.5), ..Default::default() } }).unwrap();
        }
    };
    run("composite 5 layers", &layered, &|e, doc, _| {
        hash(e, doc);
        Ok(())
    });
    run("merge visible 5 layers", &layered, &|e, doc, _| cmd(e, Command::MergeVisibleLayers { doc, merge: MergeType::ExpandAsNecessary, discard_invisible: false, active_group_only: false }));
    let _ = BlendSpace::Linear;
    let _ = PixelFormat::RGBA8;
}
