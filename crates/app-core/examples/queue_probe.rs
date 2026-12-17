//! Phase-1 probe for the Tool draft's "everything goes through a per-document queue" model.
//!
//! 1. hand-off  : round trip UI thread -> executor thread -> UI thread with a no-op job.
//! 2. live stroke through the queue: same as `live_stroke`, but each `StrokeMove` is executed on an executor thread;
//!    latency is measured from the moment the UI thread enqueues the move.
//! 3. burst: 240 moves enqueued back to back (a pointer faster than the engine); reports how long the queue takes to
//!    drain, with and without merging adjacent `StrokeMove`s.
//!
//!   cargo run --release -p app-core --example queue_probe [-- WxH]

use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use app_core::{Intent, Session, TileWorker, Viewport};

enum Job {
    Ping(Sender<()>),
    Intent(Intent),
    Stop,
}

fn executor(session: Session, rx: Receiver<Job>, merge: bool) {
    let mut carry: Option<Job> = None;
    loop {
        let job = match carry.take() {
            Some(j) => j,
            None => match rx.recv() {
                Ok(j) => j,
                Err(_) => return,
            },
        };
        match job {
            Job::Ping(tx) => {
                let _ = tx.send(());
            }
            Job::Stop => return,
            Job::Intent(Intent::StrokeMove(mut pts)) => {
                if merge {
                    // Merge the adjacent StrokeMoves already waiting in the queue into one batch.
                    while let Ok(next) = rx.try_recv() {
                        match next {
                            Job::Intent(Intent::StrokeMove(more)) => pts.extend(more),
                            other => {
                                carry = Some(other);
                                break;
                            }
                        }
                    }
                }
                session.dispatch(Intent::StrokeMove(pts));
            }
            Job::Intent(i) => session.dispatch(i),
        }
    }
}

fn percentile(v: &mut [f32], p: f32) -> f32 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() - 1) as f32 * p) as usize]
}

fn main() {
    let (w, h) = std::env::args()
        .nth(1)
        .and_then(|s| {
            let (a, b) = s.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or_else(app_core::image_size_from_env);

    // 1. Pure hand-off cost.
    {
        let session = Session::new(64, 64);
        let (tx, rx) = channel();
        let th = std::thread::spawn(move || executor(session, rx, false));
        let mut rt = Vec::new();
        for _ in 0..2000 {
            let (ptx, prx) = channel();
            let t0 = Instant::now();
            tx.send(Job::Ping(ptx)).unwrap();
            prx.recv().unwrap();
            rt.push(t0.elapsed().as_secs_f32() * 1e3);
            std::thread::sleep(Duration::from_micros(500));
        }
        tx.send(Job::Stop).unwrap();
        th.join().unwrap();
        println!(
            "hand-off round trip (no-op) : p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms",
            percentile(&mut rt.clone(), 0.5),
            percentile(&mut rt.clone(), 0.99),
            percentile(&mut rt, 1.0)
        );
    }

    // 2. Live stroke through the queue.
    {
        let session = Session::new(w, h);
        let view = (1280.0, 800.0);
        let vp = Viewport::fit(w as f32, h as f32, view.0, view.1);
        let worker = TileWorker::spawn(session.clone());
        worker.set_view(vp, view);
        let t = Instant::now();
        while worker.poll().is_empty() && t.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (tx, rx) = channel();
        let s2 = session.clone();
        let th = std::thread::spawn(move || executor(s2, rx, true));

        let (fw, fh) = (w as f32, h as f32);
        let moves = 240;
        let point = |i: usize| {
            let t = i as f32 / moves as f32;
            (fw * (0.1 + 0.8 * t), fh * (0.5 + 0.3 * (t * 18.0).sin()))
        };
        tx.send(Job::Intent(Intent::StrokeStart(point(0), 1.0))).unwrap();
        let mut latency = Vec::new();
        for i in 1..=moves {
            let t0 = Instant::now();
            tx.send(Job::Intent(Intent::StrokeMove(vec![point(i)]))).unwrap();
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
            let _ = seen;
            latency.push(t0.elapsed().as_secs_f32() * 1e3);
            std::thread::sleep(Duration::from_millis(8));
        }
        tx.send(Job::Intent(Intent::StrokeEnd)).unwrap();
        tx.send(Job::Stop).unwrap();
        th.join().unwrap();
        println!(
            "live stroke via queue       : move -> frame p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms (direct: see live_stroke)",
            percentile(&mut latency.clone(), 0.5),
            percentile(&mut latency.clone(), 0.99),
            percentile(&mut latency, 1.0)
        );
    }

    // 3. Burst: moves enqueued faster than the engine runs them.
    for merge in [false, true] {
        let session = Session::new(w, h);
        let (tx, rx) = channel();
        let s2 = session.clone();
        let th = std::thread::spawn(move || executor(s2, rx, merge));
        let (fw, fh) = (w as f32, h as f32);
        let moves = 240;
        let point = |i: usize| {
            let t = i as f32 / moves as f32;
            (fw * (0.1 + 0.8 * t), fh * (0.5 + 0.3 * (t * 18.0).sin()))
        };
        tx.send(Job::Intent(Intent::StrokeStart(point(0), 1.0))).unwrap();
        let t0 = Instant::now();
        for i in 1..=moves {
            tx.send(Job::Intent(Intent::StrokeMove(vec![point(i)]))).unwrap();
        }
        let (ptx, prx) = channel();
        tx.send(Job::Ping(ptx)).unwrap();
        prx.recv().unwrap();
        let drain = t0.elapsed().as_secs_f32() * 1e3;
        tx.send(Job::Intent(Intent::StrokeEnd)).unwrap();
        tx.send(Job::Stop).unwrap();
        th.join().unwrap();
        println!("burst of {moves} moves, merge={merge:<5}: drained in {drain:.1} ms");
    }
}
