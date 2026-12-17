//! A front-end with no UI: runs the scripted scenario at a fixed 60 Hz, pulling tiles each frame.
//! It is the floor every real UI is compared against: whatever it costs is the engine's own cost.

use std::time::{Duration, Instant};

use app_core::{image_size_from_env, Scenario, Session, TileWorker};

fn main() {
    let (w, h) = image_size_from_env();
    let t = Instant::now();
    let session = Session::new(w, h);
    eprintln!("session ready in {:.0} ms ({w}x{h})", t.elapsed().as_secs_f32() * 1e3);

    let view = (1280.0, 800.0);
    let mut scenario = Scenario::new(&session);
    let worker = TileWorker::spawn(session.clone());
    let start = Instant::now();
    let mut uploaded = 0usize;
    let mut next = start;
    loop {
        let t = start.elapsed().as_secs_f32();
        if t > scenario.duration {
            break;
        }
        session.pump();
        scenario.run_due(t, &session);
        let vp = scenario.viewport(t, &session, view);
        worker.set_view(vp, view);
        for frame in worker.poll() {
            uploaded += frame.changed.len();
            session.presented(frame.revision, frame.pulled_at);
        }
        session.frame_tick();
        next += Duration::from_micros(16_667);
        if let Some(d) = next.checked_duration_since(Instant::now()) {
            std::thread::sleep(d);
        } else {
            next = Instant::now();
        }
    }
    let mut report = session.report("headless (no UI)");
    report += &format!("tiles uploaded: {uploaded}\n");
    println!("{report}");
    let _ = std::fs::write("bench-headless.txt", &report);
}
