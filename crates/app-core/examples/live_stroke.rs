//! Live-stroke latency without a UI: a pointer drags across the canvas while a background `TileWorker` pulls the preview.
//!
//! For every pointer move it measures how long until a frame that contains that move is available to the front end
//! (dispatch -> frame handed over; GPU upload and presentation are not included).
//!
//!   cargo run --release -p app-core --example live_stroke [-- WxH] [--legacy]   (default 8000x6000; CANVAS_SIZE also works)
//!
//! By default the stroke goes through the tool framework (`Session::pointer_*` -> `ToolHost` -> document executor
//! thread). `--legacy` uses the old `Intent::Stroke*` path that executes on the calling thread, for comparison.

use std::time::{Duration, Instant};

use app_core::tool::{Button, RawPointer};
use app_core::{Intent, Session, TileWorker, Viewport};

fn percentile(v: &mut [f32], p: f32) -> f32 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() - 1) as f32 * p) as usize]
}

fn main() {
    let legacy = std::env::args().any(|a| a == "--legacy");
    let (w, h) = std::env::args()
        .nth(1)
        .filter(|a| !a.starts_with("--"))
        .and_then(|s| {
            let (a, b) = s.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or_else(app_core::image_size_from_env);
    let session = Session::new(w, h);
    let view = (1280.0, 800.0);
    let vp = Viewport::fit(w as f32, h as f32, view.0, view.1);
    let worker = TileWorker::spawn(session.clone());
    worker.set_view(vp, view);

    // Wait for the first full frame so the measurement starts from a warm display.
    let t = Instant::now();
    while worker.poll().is_empty() && t.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(5));
    }

    let (fw, fh) = (w as f32, h as f32);
    let moves = 240;
    let point = |i: usize| {
        let t = i as f32 / moves as f32;
        (fw * (0.1 + 0.8 * t), fh * (0.5 + 0.3 * (t * 18.0).sin()))
    };
    let epoch = Instant::now();
    let raw = |i: usize| {
        let (x, y) = point(i);
        RawPointer::mouse(x, y, epoch.elapsed().as_micros() as u64)
    };
    if legacy {
        session.dispatch(Intent::StrokeStart(point(0), 1.0));
    } else {
        session.pointer_down(&raw(0), Button::Primary);
    }
    let mut latency = Vec::new();
    let mut exec = Vec::new();
    let mut tiles = 0usize;
    for i in 1..=moves {
        let t0 = Instant::now();
        if legacy {
            session.dispatch(Intent::StrokeMove(vec![point(i)]));
        } else {
            session.pointer_moved(&raw(i));
        }
        exec.push(t0.elapsed().as_secs_f32() * 1e3);
        // A frame whose pull started after the dispatch returned contains this move.
        let seen = loop {
            let hit = worker.poll().into_iter().find(|f| f.pulled_at >= t0 && !f.changed.is_empty());
            if let Some(f) = hit {
                break f;
            }
            if t0.elapsed() > Duration::from_secs(5) {
                panic!("no frame for move {i}");
            }
            std::thread::sleep(Duration::from_micros(200));
        };
        tiles += seen.changed.len();
        latency.push(t0.elapsed().as_secs_f32() * 1e3);
        std::thread::sleep(Duration::from_millis(8)); // ~120 Hz pointer
    }
    let t_end = Instant::now();
    if legacy {
        session.dispatch(Intent::StrokeEnd);
    } else {
        session.pointer_up(&raw(moves), Button::Primary);
        session.host().executor().flush();
    }
    let commit_ms = t_end.elapsed().as_secs_f32() * 1e3;
    session.pump();
    let m = session.model();

    println!("path: {}", if legacy { "legacy (Intent, calling thread)" } else { "tool framework (executor thread)" });
    println!("image {w}x{h}, view {}x{}, {moves} pointer moves", view.0, view.1);
    println!("UI thread per move       : p50 {:.2} ms, p99 {:.2} ms", percentile(&mut exec.clone(), 0.5), percentile(&mut exec, 0.99));
    println!(
        "move -> frame available : p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms",
        percentile(&mut latency.clone(), 0.5),
        percentile(&mut latency.clone(), 0.99),
        percentile(&mut latency, 1.0)
    );
    println!("tiles per frame         : {:.1} on average", tiles as f32 / moves as f32);
    println!("stroke end (commit)     : {commit_ms:.2} ms; preview ticks {}; undo label {:?}", m.preview_ticks, m.undo_label);
}