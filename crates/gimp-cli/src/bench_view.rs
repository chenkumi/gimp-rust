//! `gimp-cli bench-view`: display-compositing benchmark with many dense layers and a 4K viewport.
//!
//! Measures how long it takes until the tiles covering the viewport are ready after an edit, at three zoom
//! levels. Dense solid layers share storage. `--progressive` times the first draft and exact full canvas.
//!
//!   gimp-cli bench-view [--size WxH] [--layers N] [--view WxH] [--repeat N] [--multiply-every N]
//!
//! `--multiply-every N` makes every Nth layer a Multiply layer (default 3; 0 = all layers Normal).

use std::time::Instant;

use gimp_engine::command::{BrushSettings, LayerPatch, LayerPosition, StrokeSample};
use gimp_engine::render::RenderRequest;
use gimp_engine::{
    BlendMode, BlendSpace, ColorSpace, Command, DisplayFormat, DocId, Engine, LayerId, LayerKind, PixelFormat, Rect,
    Rgba, Size,
};
use gimp_engine_mem::MemEngine;
use proto_common::Viewport;

fn parse_wh(args: &[String], name: &str, default: (u32, u32)) -> (u32, u32) {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .unwrap_or(default)
}

fn parse_n(args: &[String], name: &str, default: usize) -> usize {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(default)
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn max_level(w: u32, h: u32) -> usize {
    let m = w.max(h);
    (0..).find(|&n| (m >> n) <= gimp_engine_mem::DISPLAY_TILE).unwrap_or(0)
}

struct Ctx<'a> {
    e: &'a MemEngine,
    doc: DocId,
    view: (u32, u32),
    vp: Viewport,
    level: u8,
    region: Rect,
}

impl Ctx<'_> {
    /// Renders the viewport; returns (milliseconds, tiles returned, display tiles recomputed by the engine).
    fn render(&self) -> (f64, usize, u64) {
        self.render_with(false)
    }

    /// Same, optionally including the open transaction's uncommitted changes (live preview).
    fn render_with(&self, pending: bool) -> (f64, usize, u64) {
        let before = self.e.stats(self.doc).expect("stats").display_tiles_recomputed;
        let t = Instant::now();
        let batch = self
            .e
            .render_tiles(
                &RenderRequest {
                    doc: self.doc,
                    level: self.level,
                    region: self.region,
                    output: ColorSpace::SRGB,
                    format: DisplayFormat::Bgra8,
                    prefer_gpu: false,
                    include_pending: pending,
                },
                &[],
            )
            .expect("render");
        let ms = t.elapsed().as_secs_f64() * 1e3;
        let after = self.e.stats(self.doc).expect("stats").display_tiles_recomputed;
        (ms, batch.tiles.len(), after - before)
    }
}

pub fn run(args: &[String]) -> gimp_engine::Result<()> {
    let (w, h) = parse_wh(args, "--size", (6000, 4000));
    let (vw, vh) = parse_wh(args, "--view", (3840, 2160));
    let layers = parse_n(args, "--layers", 10).max(2);
    let repeat = parse_n(args, "--repeat", 5).max(1);
    let multiply_every = parse_n(args, "--multiply-every", 3);
    let e = MemEngine::new();

    println!("image {w}x{h}, {layers} dense layers (Multiply every {multiply_every}), viewport {vw}x{vh}, median of {repeat}\n");
    let t = Instant::now();
    let doc = e
        .execute(Command::NewDocument {
            size: Size { w, h },
            format: PixelFormat::RGBA8,
            color_space: ColorSpace::SRGB,
            blend_space: BlendSpace::Linear,
            background: Some(Rgba { r: 0.9, g: 0.9, b: 0.9, a: 1.0 }),
            resolution: Default::default(),
            unit: Default::default(),
            icc_profile: None,
        })?
        .created_docs[0];
    let mut ids: Vec<LayerId> = vec![e.document(doc)?.layers[0].id];
    for i in 1..layers {
        let id = e
            .execute(Command::AddLayer { doc, name: format!("L{i}"), kind: LayerKind::Raster, at: LayerPosition::Top })?
            .created_layers[0];
        let f = i as f32 / layers as f32;
        e.execute(Command::Fill { doc, layer: id, color: Rgba { r: f, g: 1.0 - f, b: 0.5, a: 0.4 } })?;
        if multiply_every > 0 && i % multiply_every == 0 {
            let patch = LayerPatch { blend: Some(BlendMode::Multiply), ..Default::default() };
            e.execute(Command::SetLayer { doc, layer: id, patch })?;
        }
        ids.push(id);
    }
    let top = *ids.last().expect("layers");
    let mid = ids[ids.len() / 2];
    let s = e.stats(doc)?;
    println!(
        "setup {:.0} ms, storage tiles {} (~{} MiB)\n",
        t.elapsed().as_secs_f64() * 1e3,
        s.allocated_storage_tiles,
        s.allocated_storage_tiles * 256 * 256 * 4 / (1 << 20)
    );

    if args.iter().any(|arg| arg == "--progressive") {
        let request = RenderRequest {
            doc, level: 0, region: Rect::new(0, 0, w, h), output: ColorSpace::SRGB,
            format: DisplayFormat::Bgra8, prefer_gpu: false, include_pending: true,
        };
        for step in 0..=repeat {
            let start = Instant::now();
            if step > 0 {
                let opacity = if step % 2 == 1 { 0.5 } else { 1.0 };
                e.execute(Command::SetLayer { doc, layer: mid, patch: LayerPatch { opacity: Some(opacity), ..Default::default() } })?;
            }
            let first = e.interactive_tiles(&request, &[])?;
            let ms = start.elapsed().as_secs_f64() * 1e3;
            if first.pending {
                e.interactive_tiles(&request, &[])?;
            }
            let action = if step == 0 { "first view" } else { "opacity" };
            println!("{action}: first {ms:.1} ms (level {}), exact {:.1} ms", first.tiles[0].key.level, start.elapsed().as_secs_f64() * 1e3);
        }
        return Ok(());
    }
    let fit = Viewport::fit(w as f32, h as f32, vw as f32, vh as f32);
    let centered = |zoom: f32| Viewport {
        zoom,
        pan_x: (vw as f32 - w as f32 * zoom) / 2.0,
        pan_y: (vh as f32 - h as f32 * zoom) / 2.0,
    };
    let views = [("fit", fit), ("50%", centered(0.5)), ("100%", centered(1.0))];

    println!(
        "{:<6} {:<5} {:<26} {:>10} {:>10} {:>8} {:>10}",
        "zoom", "level", "scenario", "edit ms", "ready ms", "tiles", "recomputed"
    );
    for (name, vp) in views {
        let level = vp.mip_level(max_level(w, h)) as u8;
        let (x0, y0) = vp.screen_to_image(0.0, 0.0);
        let (x1, y1) = vp.screen_to_image(vw as f32, vh as f32);
        let (x0, y0) = (x0.max(0.0).floor(), y0.max(0.0).floor());
        let (x1, y1) = (x1.min(w as f32).ceil(), y1.min(h as f32).ceil());
        let region = Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32);
        let cx = Ctx { e: &e, doc, view: (vw, vh), vp, level, region };
        let _ = (cx.view, cx.vp);

        // Fresh cache: drop everything by toggling and restoring a layer, then render once for "cold".
        let line = |scenario: &str, edit: f64, ready: f64, tiles: usize, recomputed: u64| {
            println!("{name:<6} {level:<5} {scenario:<26} {edit:>10.1} {ready:>10.1} {tiles:>8} {recomputed:>10}");
        };

        // cold: invalidate all, then render.
        e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { visible: Some(false), ..Default::default() } })?;
        e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { visible: Some(true), ..Default::default() } })?;
        let (ms, tiles, rc) = cx.render();
        line("cold (first view)", 0.0, ms, tiles, rc);

        // warm: nothing changed.
        let mut v: Vec<f64> = (0..repeat).map(|_| cx.render().0).collect();
        let (_, tiles, rc) = cx.render();
        line("warm (no change)", 0.0, median(&mut v), tiles, rc);

        // toggle visibility of the top layer (whole-image change).
        let (mut edit, mut ready, mut tiles, mut rc) = (vec![], vec![], 0, 0);
        let mut visible = true;
        let p0 = gimp_engine_mem::profile::snapshot();
        for _ in 0..repeat {
            visible = !visible;
            let t = Instant::now();
            e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { visible: Some(visible), ..Default::default() } })?;
            edit.push(t.elapsed().as_secs_f64() * 1e3);
            let (ms, n, r) = cx.render();
            ready.push(ms);
            (tiles, rc) = (n, r);
        }
        if !visible {
            e.execute(Command::SetLayer { doc, layer: top, patch: LayerPatch { visible: Some(true), ..Default::default() } })?;
        }
        line("toggle top layer", median(&mut edit), median(&mut ready), tiles, rc);
        if args.iter().any(|a| a == "--profile") {
            let p1 = gimp_engine_mem::profile::snapshot();
            let d = |a: u64, b: u64| (a - b) as f64 / 1e6 / repeat as f64;
            println!(
                "       per render, ms:  wall[l0 {:.1} | store {:.1} | mip-loop {:.1}]  cpu(sum over threads)[init {:.1} blend {:.1} snapshot {:.1} swap {:.1} | mip gather {:.1} avg {:.1} insert {:.1}]",
                d(p1.WALL_L0, p0.WALL_L0), d(p1.WALL_L0_STORE, p0.WALL_L0_STORE), d(p1.WALL_MIP, p0.WALL_MIP),
                d(p1.CPU_INIT, p0.CPU_INIT), d(p1.CPU_BLEND, p0.CPU_BLEND), d(p1.CPU_SNAPSHOT, p0.CPU_SNAPSHOT), d(p1.CPU_SWAP, p0.CPU_SWAP),
                d(p1.CPU_MIP_GATHER, p0.CPU_MIP_GATHER), d(p1.CPU_MIP_AVG, p0.CPU_MIP_AVG), d(p1.CPU_MIP_INSERT, p0.CPU_MIP_INSERT),
            );
        }

        // opacity of a middle layer.
        let (mut edit, mut ready) = (vec![], vec![]);
        for i in 0..repeat {
            let t = Instant::now();
            let op = 0.3 + 0.05 * (i % 5) as f32;
            e.execute(Command::SetLayer { doc, layer: mid, patch: LayerPatch { opacity: Some(op), ..Default::default() } })?;
            edit.push(t.elapsed().as_secs_f64() * 1e3);
            let (ms, n, r) = cx.render();
            ready.push(ms);
            (tiles, rc) = (n, r);
        }
        line("opacity of middle layer", median(&mut edit), median(&mut ready), tiles, rc);

        // small brush stroke inside the viewport (local change).
        let (mut edit, mut ready) = (vec![], vec![]);
        let (sx, sy) = ((region.x + region.w as i32 / 2) as f32, (region.y + region.h as i32 / 2) as f32);
        for i in 0..repeat {
            let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
                aspect_ratio: 0.0,
                angle: 0.0,
                brush: "round".into(),
                size: 40.0,
                hardness: 0.8,
                spacing: 0.1,
                opacity: 1.0, incremental: false, hard: false, color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 },
                erase: false,
            };
            let samples: Vec<StrokeSample> = (0..20)
                .map(|k| StrokeSample { pos: (sx + k as f32 * 6.0 + i as f32 * 3.0, sy), pressure: 1.0, tilt: (0.0, 0.0), time_ms: k })
                .collect();
            let t = Instant::now();
            let mut tx = e.transaction(doc, "Stroke")?;
            tx.execute(Command::StrokeBegin { doc, layer: top, brush })?;
            tx.execute(Command::StrokeSegment { doc, samples })?;
            tx.execute(Command::StrokeEnd { doc })?;
            tx.commit()?;
            edit.push(t.elapsed().as_secs_f64() * 1e3);
            let (ms, n, r) = cx.render();
            ready.push(ms);
            (tiles, rc) = (n, r);
        }
        line("small brush stroke", median(&mut edit), median(&mut ready), tiles, rc);

        // live stroke: one open transaction, a few samples per segment, the preview pulled after every segment.
        {
            let brush = BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None, mode: Default::default(), dynamics: Default::default(), mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
                aspect_ratio: 0.0,
                angle: 0.0,
                brush: "round".into(),
                size: 40.0,
                hardness: 0.8,
                spacing: 0.1,
                opacity: 1.0, incremental: false, hard: false, color: Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 },
                erase: false,
            };
            let mut tx = e.transaction(doc, "Live stroke")?;
            tx.execute(Command::StrokeBegin { doc, layer: top, brush })?;
            let mut segs: Vec<(f64, f64, usize, u64)> = vec![];
            for i in 0..repeat.max(10) {
                let samples: Vec<StrokeSample> = (0..4)
                    .map(|k| StrokeSample { pos: (sx + (i * 4 + k) as f32 * 5.0, sy + 80.0), pressure: 1.0, tilt: (0.0, 0.0), time_ms: k as u32 })
                    .collect();
                let t = Instant::now();
                tx.execute(Command::StrokeSegment { doc, samples })?;
                let exec = t.elapsed().as_secs_f64() * 1e3;
                let (ms, n, r) = cx.render_with(true);
                segs.push((exec, ms, n, r));
            }
            let (first, rest) = segs.split_first().expect("segments");
            line("live stroke: first segment", first.0, first.1, first.2, first.3);
            let mut ex: Vec<f64> = rest.iter().map(|s| s.0).collect();
            let mut rd: Vec<f64> = rest.iter().map(|s| s.1).collect();
            let last = rest.last().expect("more segments");
            line("live stroke: later segments", median(&mut ex), median(&mut rd), last.2, last.3);
            tx.execute(Command::StrokeEnd { doc })?;
            let t = Instant::now();
            tx.commit()?;
            let commit = t.elapsed().as_secs_f64() * 1e3;
            let (ms, n, r) = cx.render();
            line("live stroke: commit, then view", commit, ms, n, r);
        }
        println!();
    }
    let s = e.stats(doc)?;
    println!("history steps {}, cached display tiles {}", s.history_steps, s.cached_display_tiles);
    Ok(())
}
