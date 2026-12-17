//! Prototype A: GPUI canvas.
//! Image kept as 512px tiles + mip pyramid; each frame only visible tiles go through `paint_image`
//! (RenderImage via the GPUI texture atlas; `paint_surface` is macOS/iOS only).
//!
//! Usage: `gpui-canvas [--bench] [--size 8000x6000]`
//! Input: wheel zooms at cursor; left-drag pans; F fits; B toggles the blur stress load.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Corners, ImageFrame, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, RenderImage, ScrollEvent, Window,
    WindowBounds, WindowOptions, canvas, div, point, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use proto_common::{Bench, Phase, Pyramid, TILE, TileKey, Viewport};

struct CachedTile {
    version: u64,
    image: Arc<RenderImage>,
    last_used: u64,
}

/// Written by the paint closure, read by render (GPUI paint cannot mutate the entity).
#[derive(Default)]
struct PaintStats {
    work_ms: Cell<f32>,
    tiles: Cell<usize>,
    uploads: Cell<usize>,
    level: Cell<usize>,
}

struct CanvasView {
    pyr: Rc<RefCell<Pyramid>>,
    vp: Rc<Cell<Viewport>>,
    cache: Rc<RefCell<HashMap<TileKey, CachedTile>>>,
    frame_no: Rc<Cell<u64>>,
    stats: Rc<PaintStats>,

    drag_from: Option<Point<Pixels>>,
    stress: bool,
    fitted: bool,

    bench: Option<Bench>,
    bench_start: Option<Instant>,
    last_render: Option<Instant>,
    last_phase: Phase,
    last_blur_ms: f32,
    fps_ema: f32,
}

impl CanvasView {
    fn new(pyr: Pyramid, bench: bool) -> Self {
        Self {
            pyr: Rc::new(RefCell::new(pyr)),
            vp: Rc::new(Cell::new(Viewport::default())),
            cache: Rc::default(),
            frame_no: Rc::default(),
            stats: Rc::default(),
            drag_from: None,
            stress: false,
            fitted: false,
            bench: None,
            bench_start: bench.then(Instant::now),
            last_render: None,
            last_phase: Phase::Warmup,
            last_blur_ms: 0.0,
            fps_ema: 0.0,
        }
    }

    fn view_px(window: &Window) -> (f32, f32) {
        let sf = window.scale_factor();
        let s = window.viewport_size();
        (f32::from(s.width) * sf, f32::from(s.height) * sf)
    }

    fn fit(&mut self, window: &Window) {
        let (vw, vh) = Self::view_px(window);
        let p = self.pyr.borrow();
        self.vp.set(Viewport::fit(p.width() as f32, p.height() as f32, vw, vh));
    }

    /// Per-frame state advance for bench / stress modes.
    fn advance(&mut self, window: &mut Window, cx: &mut App) {
        let now = Instant::now();
        let (vw, vh) = Self::view_px(window);

        if let Some(prev) = self.last_render {
            let dt = now.duration_since(prev).as_secs_f32() * 1000.0;
            self.fps_ema = if self.fps_ema == 0.0 { 1000.0 / dt } else { self.fps_ema * 0.9 + 100.0 / dt };
            if let Some(b) = self.bench.as_mut() {
                let work = self.stats.work_ms.get() + self.last_blur_ms;
                b.stats.record(self.last_phase, dt, work);
            }
        }
        self.last_render = Some(now);

        if self.bench.is_none() {
            if let Some(start) = self.bench_start {
                // First real render: only now is the actual window pixel size known.
                let _ = start;
                let (iw, ih) = {
                    let p = self.pyr.borrow();
                    (p.width(), p.height())
                };
                self.bench = Some(Bench::new(iw, ih, vw, vh));
                self.bench_start = Some(Instant::now());
            }
        }

        let mut blur_this_frame = self.stress;
        let mut blur_rect = None;
        if let (Some(b), Some(start)) = (self.bench.as_ref(), self.bench_start) {
            let t = start.elapsed().as_secs_f32();
            match b.at(t) {
                Some((phase, vp)) => {
                    self.vp.set(vp);
                    self.last_phase = phase;
                    blur_this_frame = phase == Phase::PanWithBlur;
                    if blur_this_frame {
                        blur_rect = Some(Bench::blur_rect(&vp, vw, vh));
                    }
                }
                None => {
                    let report = self.bench.take().expect("bench").stats.report("GPUI (paint_image + atlas)");
                    println!("{report}");
                    let _ = std::fs::write("bench-gpui.txt", &report);
                    cx.quit();
                    return;
                }
            }
        } else if blur_this_frame {
            blur_rect = Some(Bench::blur_rect(&self.vp.get(), vw, vh));
        }

        self.last_blur_ms = 0.0;
        if let (true, Some((x, y, w, h))) = (blur_this_frame, blur_rect) {
            let t = Instant::now();
            self.pyr.borrow_mut().blur_rect(x, y, w, h, 3);
            self.last_blur_ms = t.elapsed().as_secs_f32() * 1000.0;
        }
    }

    fn zoom_label(&self) -> String {
        format!("{:.0}%", self.vp.get().zoom * 100.0)
    }
}

impl Render for CanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.fitted {
            self.fit(window);
            self.fitted = true;
        }
        if self.bench_start.is_some() || self.stress {
            self.advance(window, cx);
        } else if let Some(prev) = self.last_render.replace(Instant::now()) {
            let dt = prev.elapsed().as_secs_f32() * 1000.0;
            self.fps_ema = if self.fps_ema == 0.0 { 1000.0 / dt } else { self.fps_ema * 0.9 + 100.0 / dt };
        }
        // Keep redrawing in bench / stress modes so the real frame rate is measured.
        if self.bench_start.is_some() || self.stress {
            window.request_animation_frame();
        }

        let (pyr, vp, cache, frame_no, stats) =
            (self.pyr.clone(), self.vp.clone(), self.cache.clone(), self.frame_no.clone(), self.stats.clone());

        let hud = format!(
            "{}  mip {}  tiles {}  uploads {}  paint {:.2} ms  {:.0} fps{}{}",
            self.zoom_label(),
            self.stats.level.get(),
            self.stats.tiles.get(),
            self.stats.uploads.get(),
            self.stats.work_ms.get(),
            self.fps_ema,
            if self.stress { "  [blur]" } else { "" },
            self.bench.as_ref().map_or(String::new(), |_| format!("  [bench: {}]", self.last_phase.name())),
        );

        div()
            .size_full()
            .bg(rgb(0x2b2b2b))
            .relative()
            .track_focus(&cx.focus_handle())
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "f" => this.fit(window),
                    "b" => this.stress = !this.stress,
                    _ => return,
                }
                cx.notify();
            }))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                let sf = window.scale_factor();
                let dy = f32::from(ev.delta.pixel_delta(px(20.0)).y);
                let mut v = this.vp.get();
                v.zoom_at(f32::from(ev.position.x) * sf, f32::from(ev.position.y) * sf, (dy * 0.002).exp());
                this.vp.set(v);
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, _| {
                this.drag_from = Some(ev.position);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| {
                this.drag_from = None;
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if let (Some(from), Some(MouseButton::Left)) = (this.drag_from, ev.pressed_button) {
                    let sf = window.scale_factor();
                    let mut v = this.vp.get();
                    v.pan_by(f32::from(ev.position.x - from.x) * sf, f32::from(ev.position.y - from.y) * sf);
                    this.vp.set(v);
                    this.drag_from = Some(ev.position);
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| paint_tiles(bounds, window, cx, &pyr, &vp, &cache, &frame_no, &stats),
                )
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top_2()
                    .left_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(0x000000))
                    .text_color(rgb(0xffffff))
                    .text_sm()
                    .child(hud),
            )
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_tiles(
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
    pyr: &Rc<RefCell<Pyramid>>,
    vp: &Rc<Cell<Viewport>>,
    cache: &Rc<RefCell<HashMap<TileKey, CachedTile>>>,
    frame_no: &Rc<Cell<u64>>,
    stats: &Rc<PaintStats>,
) {
    // CANVAS_BASELINE=1: draw nothing, to measure the framework's own frame pacing.
    if std::env::var_os("CANVAS_BASELINE").is_some() {
        return;
    }
    let started = Instant::now();
    let sf = window.scale_factor();
    let vp = vp.get();
    let pyr = pyr.borrow();
    let frame = frame_no.get() + 1;
    frame_no.set(frame);

    let level = vp.mip_level(pyr.max_level());
    let step = (1u32 << level) as f32;
    let (vw, vh) = (f32::from(bounds.size.width) * sf, f32::from(bounds.size.height) * sf);
    let (x0, y0) = vp.screen_to_image(0.0, 0.0);
    let (x1, y1) = vp.screen_to_image(vw, vh);

    let mut cache = cache.borrow_mut();
    let mut uploads = 0;
    let tiles = pyr.visible_tiles(level, x0, y0, x1, y1);

    for &(tx, ty) in &tiles {
        let key: TileKey = (level as u8, tx, ty);
        let version = pyr.version(key);
        let stale = cache.get(&key).is_none_or(|c| c.version != version);
        if stale {
            let (w, h, bgra) = pyr.copy_tile(level, tx, ty);
            let img_frame = ImageFrame::from_bgra(w, h, bgra, Duration::ZERO).expect("valid tile");
            let image = Arc::new(RenderImage::from_frames([img_frame]));
            if let Some(old) = cache.insert(key, CachedTile { version, image, last_used: frame }) {
                cx.drop_image(old.image, Some(window));
            }
            uploads += 1;
        }
        let entry = cache.get_mut(&key).expect("just inserted");
        entry.last_used = frame;

        let (rx, ry, rw, rh) = pyr.tile_rect(level, tx, ty);
        // Tile position on screen (device px -> logical px).
        let dev = |ix: f32, iy: f32| ((ix * step) * vp.zoom + vp.pan_x, (iy * step) * vp.zoom + vp.pan_y);
        let (sx, sy) = dev(rx as f32, ry as f32);
        let (ex, ey) = dev((rx + rw) as f32, (ry + rh) as f32);
        let tile_bounds = Bounds {
            origin: point(bounds.origin.x + px(sx / sf), bounds.origin.y + px(sy / sf)),
            size: size(px((ex - sx) / sf), px((ey - sy) / sf)),
        };
        let _ = window.paint_image(tile_bounds, tile_bounds, Corners::default(), entry.image.clone(), 0, false);
    }

    // Evict tiles unused for ~2 s to release atlas space.
    let stale_keys: Vec<TileKey> =
        cache.iter().filter(|(_, c)| frame.saturating_sub(c.last_used) > 120).map(|(k, _)| *k).collect();
    for k in stale_keys {
        if let Some(c) = cache.remove(&k) {
            cx.drop_image(c.image, Some(window));
        }
    }

    stats.tiles.set(tiles.len());
    stats.uploads.set(uploads);
    stats.level.set(level);
    stats.work_ms.set(started.elapsed().as_secs_f32() * 1000.0);
}

fn parse_size(args: &[String]) -> (u32, u32) {
    args.iter()
        .position(|a| a == "--size")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .unwrap_or((8000, 6000))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bench = args.iter().any(|a| a == "--bench");
    let (w, h) = parse_size(&args);

    let t = Instant::now();
    let pyr = Pyramid::generate(w, h);
    eprintln!(
        "image {w}x{h}, {} mip levels, {} MiB, generated in {:.0} ms (tile {TILE}px)",
        pyr.max_level() + 1,
        pyr.memory_mib(),
        t.elapsed().as_secs_f32() * 1000.0
    );

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            move |_, cx| cx.new(|_| CanvasView::new(pyr, bench)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
