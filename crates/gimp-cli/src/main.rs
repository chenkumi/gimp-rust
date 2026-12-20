//! gimp-cli:引擎的命令列前端。與 UI 走同一個 `Engine` 介面,證明「UI 只是殼」。
//!
//!   gimp-cli blur <in.png> <out.png> [--radius N] [--invert]
//!   gimp-cli bench [--size WxH] [--radius N]

mod bench_view;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use gimp_engine::command::LayerPosition;
use gimp_engine::render::{RenderRequest, TileVersion};
use gimp_engine::{
    BlendSpace, ColorSpace, Command, DisplayFormat, Engine, LayerKind, PixelFormat, ProcedureCall, Rect,
    Rgba, Size, Value,
};
use gimp_engine_mem::MemEngine;

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("blur") if args.len() >= 3 => blur(&args),
        Some("bench") => bench(&args),
        Some("bench-view") => bench_view::run(&args),
        _ => {
            eprintln!("Usage:\n  gimp-cli blur <in.png> <out.png> [--radius N] [--invert]\n  gimp-cli bench [--size WxH] [--radius N]\n  gimp-cli bench-view [--size WxH] [--layers N] [--view WxH] [--repeat N]");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn blur_call(radius: f64) -> ProcedureCall {
    let mut c = ProcedureCall::new("gimp:gaussian-blur");
    c.args.push(("radius".into(), Value::Float(radius)));
    c
}

fn blur(args: &[String]) -> gimp_engine::Result<()> {
    let (input, output) = (PathBuf::from(&args[1]), PathBuf::from(&args[2]));
    let radius: f64 = arg(args, "--radius").and_then(|v| v.parse().ok()).unwrap_or(5.0);
    let e = MemEngine::new();
    let t = Instant::now();
    let doc = e.execute(Command::OpenDocument { path: input })?.created_docs[0];
    let layer = e.document(doc)?.layers[0].id;
    let opened = t.elapsed();
    let task = e.submit(Command::ApplyFilter { doc, layer, filter: blur_call(radius), region: None })?;
    task.wait()?;
    if args.iter().any(|a| a == "--invert") {
        let f = ProcedureCall::new("gimp:invert");
        e.execute(Command::ApplyFilter { doc, layer, filter: f, region: None })?;
    }
    for w in e.check_export(doc, "png")? {
        eprintln!("warning: {w:?}");
    }
    e.execute(Command::ExportImage { doc, path: output, format: None, options: vec![] })?;
    let info = e.document(doc)?;
    eprintln!("{}x{}, loaded in {:.0} ms, total {:.0} ms", info.size.w, info.size.h, opened.as_secs_f64() * 1e3, t.elapsed().as_secs_f64() * 1e3);
    Ok(())
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn bench(args: &[String]) -> gimp_engine::Result<()> {
    let (w, h) = arg(args, "--size")
        .and_then(|s| s.split_once('x'))
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
        .unwrap_or((8000u32, 6000u32));
    let radius: f64 = arg(args, "--radius").and_then(|v| v.parse().ok()).unwrap_or(8.0);
    let e = MemEngine::new();
    let col = |r, g, b| Rgba { r, g, b, a: 1.0 };

    let t = Instant::now();
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w, h },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(col(0.9, 0.9, 0.9)),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })?
        .created_docs[0];
    println!("new {w}x{h} document (filled background)    {:8.1} ms", ms(t));
    let bg = e.document(doc)?.layers[0].id;

    let t = Instant::now();
    let l1 = e.execute(Command::AddLayer { doc, name: "Top".into(), kind: LayerKind::Raster, at: LayerPosition::Top })?.created_layers[0];
    e.execute(Command::Fill { doc, layer: l1, color: Rgba { r: 0.1, g: 0.3, b: 0.8, a: 0.5 } })?;
    println!("add layer + 50% fill                        {:8.1} ms", ms(t));

    let full = RenderRequest {
        doc,
        level: 0,
        region: Rect::new(0, 0, w, h),
        output: ColorSpace::SRGB,
        format: DisplayFormat::Bgra8,
        prefer_gpu: false,
        include_pending: false,
    };
    let t = Instant::now();
    let b0 = e.render_tiles(&full, &[])?;
    println!("cold composite, level 0 ({} tiles)        {:8.1} ms", b0.tiles.len(), ms(t));
    let known: Vec<TileVersion> = b0.tiles.iter().map(|t| TileVersion { key: t.key, version: t.version }).collect();

    let t = Instant::now();
    let b1 = e.render_tiles(&full, &known)?;
    println!("warm cache, all unchanged ({})            {:8.3} ms", b1.unchanged.len(), ms(t));

    let lvl = 4u8;
    let mip = RenderRequest { level: lvl, ..full.clone() };
    let t = Instant::now();
    let bm = e.render_tiles(&mip, &[])?;
    println!("level {lvl} overview ({} tiles, from level 0)  {:8.1} ms", bm.tiles.len(), ms(t));

    // 顯示視口大小的區域模糊:代表「在畫面上套濾鏡」。
    let region = Rect::new((w / 2) as i32 - 600, (h / 2) as i32 - 400, 1200, 800);
    let t = Instant::now();
    e.execute(Command::ApplyFilter { doc, layer: l1, filter: blur_call(radius), region: Some(region) })?;
    println!("region blur 1200x800 r={radius}                {:8.1} ms", ms(t));
    let t = Instant::now();
    let b2 = e.render_tiles(&full, &known)?;
    println!("recomposite after blur: resent {} / unchanged {}  {:8.1} ms", b2.tiles.len(), b2.unchanged.len(), ms(t));

    let t = Instant::now();
    e.undo(doc)?;
    let b3 = e.render_tiles(&full, &[])?;
    println!("recomposite after undo (full, {} tiles)    {:8.1} ms", b3.tiles.len(), ms(t));

    let t = Instant::now();
    e.execute(Command::ApplyFilter { doc, layer: bg, filter: blur_call(radius), region: None })?;
    println!("whole-layer blur ({w}x{h}) r={radius}        {:8.1} ms", ms(t));

    let s = e.stats(doc)?;
    let tile_bytes = 256 * 256 * 4;
    println!(
        "\nstorage tiles {} (~{} MiB), cached display tiles {}, history steps {}",
        s.allocated_storage_tiles,
        s.allocated_storage_tiles * tile_bytes / (1 << 20),
        s.cached_display_tiles,
        s.history_steps
    );
    Ok(())
}
