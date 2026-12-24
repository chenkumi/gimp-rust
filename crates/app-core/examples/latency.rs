//! 大圖上幾個較重的操作,從「下指令」到「結果可以畫出來」要多久,以及這段時間有沒有進度標籤。
//!
//!   cargo run --profile dist -p app-core --example latency [-- WxH]   (default 4000x3000)

use std::time::Instant;

use app_core::tool::{Button, Key, KeyEvent, Mods, RawPointer, ToolId};
use app_core::{Intent, Session, TileWorker, Viewport};

/// 等到背景工作與執行緒佇列都空;回傳期間看過的進度標籤。
fn settle(s: &Session) -> Option<String> {
    let mut label = None;
    loop {
        s.pump();
        if let Some(t) = s.model().task {
            label = Some(t.label.clone());
        }
        if s.model().task.is_none() && s.host().executor().in_flight() == 0 {
            return label;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn frame(worker: &TileWorker) {
    let t = Instant::now();
    while worker.poll().is_empty() && t.elapsed().as_secs() < 30 {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn main() {
    let size = std::env::args().nth(1).unwrap_or_else(|| "4000x3000".into());
    let (w, h) = size.split_once('x').map(|(a, b)| (a.parse::<u32>().unwrap(), b.parse::<u32>().unwrap())).unwrap();
    let (fw, fh) = (w as f32, h as f32);
    let fresh = || {
        let s = Session::new(w, h);
        let worker = TileWorker::spawn(s.clone());
        let view = (1280.0, 800.0);
        worker.set_view(Viewport::fit(fw, fh, view.0, view.1), view);
        frame(&worker);
        settle(&s);
        (s, worker)
    };
    let run = |name: &str, setup: &dyn Fn(&Session), op: &dyn Fn(&Session)| {
        let (s, worker) = fresh();
        setup(&s);
        settle(&s);
        frame(&worker);
        worker.poll();
        let t = Instant::now();
        op(&s);
        let label = settle(&s);
        frame(&worker);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        println!("{ms:8.0} ms  label: {:<28} message: {:?}  {name}", label.as_deref().unwrap_or("-"), s.model().message);
    };
    let none = |_: &Session| {};
    for (name, proc, args) in [
        ("preview gaussian blur", "gimp:gaussian-blur", vec![("radius", 20.0)]),
        ("preview median blur", "gimp:median-blur", vec![("radius", 5.0)]),
        ("preview unsharp mask", "gimp:unsharp-mask", vec![("std-dev", 5.0)]),
        ("preview oilify", "gimp:oilify", vec![("mask-radius", 8.0)]),
        ("preview waterpixels", "gimp:waterpixels", vec![]),
        ("preview focus blur", "gimp:focus-blur", vec![]),
    ] {
        run(name, &none, &|s| s.preview_procedure(name, proc, Some(args.clone())));
    }
    let group = |s: &Session| {
        s.dispatch(Intent::AddLayerGroup);
        settle(s);
        let group = s.model().layers.iter().find(|l| l.group).unwrap().id;
        s.dispatch(Intent::AddLayer);
        settle(s);
        s.dispatch(Intent::FillWithColor { foreground: true });
        settle(s);
        s.dispatch(Intent::SelectLayer(group));
    };
    run("preview gaussian blur on a group", &group, &|s| s.preview_effect("Gaussian Blur", "gimp:gaussian-blur", vec![("radius", 20.0)]));

    let drag = |s: &Session, points: &[(f32, f32)]| {
        s.pointer_down(&RawPointer::mouse(points[0].0, points[0].1, 0), Button::Primary);
        for (i, p) in points.iter().enumerate().skip(1) {
            s.pointer_moved(&RawPointer::mouse(p.0, p.1, i as u64 * 8_000));
        }
        let last = points[points.len() - 1];
        s.pointer_up(&RawPointer::mouse(last.0, last.1, points.len() as u64 * 8_000), Button::Primary);
    };
    let trimap = |s: &Session| {
        s.set_tool(&ToolId::new("gimp:foreground-select"));
        let ring: Vec<(f32, f32)> = (0..=64).map(|i| i as f32 / 64.0 * std::f32::consts::TAU).map(|a| (fw * (0.5 + 0.3 * a.cos()), fh * (0.5 + 0.3 * a.sin()))).collect();
        drag(s, &ring);
        drag(s, &[(fw * 0.45, fh * 0.5), (fw * 0.55, fh * 0.5)]);
    };
    run("foreground select (Levin)", &trimap, &|s| {
        s.tool_key(&KeyEvent { key: Key::Enter, mods: Mods { shift: false, ctrl: false, alt: false }, pressed: true });
    });
}
