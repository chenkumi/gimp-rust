//! GPUI front-end for the shared application layer (`app-core`): toolbox, property bar, layer panel and canvas.
//!
//! Canvas tiles come from the engine through `TileWorker` (background pulls) and are drawn with `paint_image`
//! (texture atlas; `paint_surface` is macOS/iOS only).
//!
//! Input: left-drag paints (brush/eraser); right-drag pans; wheel zooms at the cursor.
//! `--scenario` runs the scripted workload (same as every other front-end), writes `bench-gpui-app.txt`, then exits.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_core::{image_size_from_env, Intent, Scenario, Session, Tool, TileWorker, Viewport};
use gimp_engine::render::DisplayTileKey;
use gpui::{
    App, Bounds, Context, Corners, Div, ImageFrame, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, RenderImage, ScrollEvent, Window, WindowBounds, WindowOptions, canvas, div,
    point, prelude::*, px, rgb, size,
};
use gpui_platform::application;

struct CachedTile {
    image: Arc<RenderImage>,
    last_used: u64,
}

/// State shared between `render` and the canvas paint closure (paint cannot mutate the entity).
#[derive(Default)]
struct Draw {
    cache: RefCell<HashMap<DisplayTileKey, CachedTile>>,
    visible: RefCell<Vec<DisplayTileKey>>,
    level: Cell<u8>,
    vp: Cell<Viewport>,
    frame_no: Cell<u64>,
    /// Canvas element bounds in logical pixels, written by paint.
    bounds: Cell<Option<Bounds<Pixels>>>,
}

struct AppView {
    session: Session,
    worker: TileWorker,
    draw: Rc<Draw>,
    fitted: bool,
    painting: Option<Vec<(f32, f32)>>,
    panning: Option<Point<Pixels>>,
    scenario: Option<Scenario>,
    scenario_start: Option<Instant>,
    animate_until: Instant,
    last_render: Option<Instant>,
    fps_ema: f32,
}

const BG: u32 = 0x2b2b2b;
const PANEL: u32 = 0x333333;
const BTN: u32 = 0x444444;
const BTN_ON: u32 = 0x2f6fd0;
const TEXT: u32 = 0xe6e6e6;

fn button(label: impl Into<String>, active: bool) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(if active { BTN_ON } else { BTN }))
        .hover(|s| s.bg(rgb(0x555555)))
        .text_color(rgb(TEXT))
        .text_sm()
        .cursor_pointer()
        .child(label.into())
}

impl AppView {
    fn new(session: Session, scenario: bool) -> Self {
        let worker = TileWorker::spawn(session.clone());
        Self {
            scenario: scenario.then(|| Scenario::new(&session)),
            session,
            worker,
            draw: Rc::default(),
            fitted: false,
            painting: None,
            panning: None,
            scenario_start: None,
            animate_until: Instant::now() + Duration::from_secs(2),
            last_render: None,
            fps_ema: 0.0,
        }
    }

    fn touch(&mut self) {
        self.animate_until = Instant::now() + Duration::from_millis(1500);
    }

    fn view_dev(&self, window: &Window) -> (f32, f32) {
        let sf = window.scale_factor();
        match self.draw.bounds.get() {
            Some(b) => (f32::from(b.size.width) * sf, f32::from(b.size.height) * sf),
            None => (900.0 * sf, 700.0 * sf),
        }
    }

    /// Window position -> device px relative to the canvas origin.
    fn to_canvas(&self, p: Point<Pixels>, window: &Window) -> (f32, f32) {
        let sf = window.scale_factor();
        let o = self.draw.bounds.get().map_or(point(px(0.0), px(0.0)), |b| b.origin);
        (f32::from(p.x - o.x) * sf, f32::from(p.y - o.y) * sf)
    }

    fn intent_button(&self, cx: &mut Context<Self>, label: impl Into<String>, active: bool, intent: Intent) -> Div {
        button(label, active).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                this.session.dispatch(intent.clone());
                this.touch();
                cx.notify();
            }),
        )
    }

    /// Takes finished frames from the worker: builds images for changed tiles and remembers what to draw.
    fn ingest(&mut self, window: &mut Window, cx: &mut App) {
        let frame_no = self.draw.frame_no.get() + 1;
        self.draw.frame_no.set(frame_no);
        for frame in self.worker.poll() {
            let mut cache = self.draw.cache.borrow_mut();
            for t in &frame.changed {
                let img = ImageFrame::from_bgra(t.width, t.height, t.data.to_vec(), Duration::ZERO).expect("valid tile");
                let image = Arc::new(RenderImage::from_frames([img]));
                if let Some(old) = cache.insert(t.key, CachedTile { image, last_used: frame_no }) {
                    cx.drop_image(old.image, Some(window));
                }
            }
            self.draw.level.set(frame.level);
            *self.draw.visible.borrow_mut() = frame.visible.clone();
            self.session.presented(frame.revision, frame.pulled_at);
            if self.scenario.is_some() && self.scenario_start.is_none() {
                self.scenario_start = Some(Instant::now());
            }
        }
        // Mark visible tiles as used, evict the rest after ~4 s and tell the worker to resend them if needed again.
        let mut cache = self.draw.cache.borrow_mut();
        for k in self.draw.visible.borrow().iter() {
            if let Some(c) = cache.get_mut(k) {
                c.last_used = frame_no;
            }
        }
        let stale: Vec<DisplayTileKey> =
            cache.iter().filter(|(_, c)| frame_no.saturating_sub(c.last_used) > 240).map(|(k, _)| *k).collect();
        for k in &stale {
            if let Some(c) = cache.remove(k) {
                cx.drop_image(c.image, Some(window));
            }
        }
        self.worker.forget(stale);
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        if let Some(prev) = self.last_render.replace(now) {
            let dt = now.duration_since(prev).as_secs_f32() * 1000.0;
            self.fps_ema = if self.fps_ema == 0.0 { 1000.0 / dt } else { self.fps_ema * 0.9 + 100.0 / dt };
        }
        self.session.pump();
        let view = self.view_dev(window);
        let (iw, ih) = self.session.image_size();

        if !self.fitted && self.draw.bounds.get().is_some() {
            self.draw.vp.set(Viewport::fit(iw as f32, ih as f32, view.0, view.1));
            self.fitted = true;
        }
        let mut finished = false;
        if let (Some(sc), Some(start)) = (self.scenario.as_mut(), self.scenario_start) {
            let t = start.elapsed().as_secs_f32();
            if t > sc.duration {
                finished = true;
            } else {
                sc.run_due(t, &self.session);
                self.draw.vp.set(sc.viewport(t, &self.session, view));
            }
        }
        self.worker.set_view(self.draw.vp.get(), view);
        self.ingest(window, cx);
        self.session.frame_tick();
        if finished {
            let report = self.session.report("GPUI front-end (paint_image + atlas, TileWorker)");
            println!("{report}");
            let _ = std::fs::write("bench-gpui-app.txt", &report);
            cx.quit();
        }

        let model = self.session.model();
        if self.scenario.is_some() || model.task.is_some() || now < self.animate_until {
            window.request_animation_frame();
        }

        let draw = self.draw.clone();
        let vp = self.draw.vp.get();

        // ── property bar ──
        let task = match &model.task {
            Some(t) => format!("{} {:.0}%", t.label, t.fraction * 100.0),
            None => model.message.clone().unwrap_or_default(),
        };
        let bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(38.0))
            .bg(rgb(PANEL))
            .text_color(rgb(TEXT))
            .text_sm()
            .child(format!("Brush size {:.0}", model.brush_size))
            .child(self.intent_button(cx, "-", false, Intent::SetBrushSize(model.brush_size - 4.0)))
            .child(self.intent_button(cx, "+", false, Intent::SetBrushSize(model.brush_size + 4.0)))
            .child(format!("Blur radius {:.0}", model.blur_radius))
            .child(self.intent_button(cx, "-", false, Intent::SetBlurRadius(model.blur_radius - 2.0)))
            .child(self.intent_button(cx, "+", false, Intent::SetBlurRadius(model.blur_radius + 2.0)))
            .child(div().flex_1().child(task))
            .when(model.task.is_some(), |d| d.child(self.intent_button(cx, "Cancel", false, Intent::CancelTask)));

        // ── toolbox ──
        let toolbox = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .w(px(84.0))
            .bg(rgb(PANEL))
            .child(self.intent_button(cx, "Brush", model.tool == Tool::Brush, Intent::SetTool(Tool::Brush)))
            .child(self.intent_button(cx, "Eraser", model.tool == Tool::Eraser, Intent::SetTool(Tool::Eraser)))
            .child(self.intent_button(cx, "Blur", false, Intent::Blur))
            .child(self.intent_button(cx, "Invert", false, Intent::Invert))
            .child(self.intent_button(cx, "Undo", false, Intent::Undo))
            .child(self.intent_button(cx, "Redo", false, Intent::Redo))
            .child(self.intent_button(cx, "New layer", false, Intent::AddLayer));

        // ── layer panel ──
        let mut layers = div().flex().flex_col().gap_1().p_1().w(px(260.0)).bg(rgb(PANEL));
        for l in &model.layers {
            let row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .p_1()
                .rounded_md()
                .bg(rgb(if l.active { 0x3a4a66 } else { 0x3a3a3a }))
                .text_color(rgb(TEXT))
                .text_sm()
                .child(self.intent_button(cx, if l.visible { "On" } else { "Off" }, l.visible, Intent::ToggleVisible(l.id)))
                .child(
                    div()
                        .flex_1()
                        .cursor_pointer()
                        .child(l.name.clone())
                        .on_mouse_down(MouseButton::Left, {
                            let id = l.id;
                            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                this.session.dispatch(Intent::SelectLayer(id));
                                this.touch();
                                cx.notify();
                            })
                        }),
                )
                .child(self.intent_button(cx, "-", false, Intent::SetOpacity(l.id, (l.opacity - 0.1).max(0.0))))
                .child(format!("{:.0}%", l.opacity * 100.0))
                .child(self.intent_button(cx, "+", false, Intent::SetOpacity(l.id, (l.opacity + 0.1).min(1.0))));
            layers = layers.child(row);
        }

        let hud = format!(
            "{:.0}%  level {}  tiles {}  {:.0} fps  rev {}",
            vp.zoom * 100.0,
            self.draw.level.get(),
            self.draw.cache.borrow().len(),
            self.fps_ema,
            model.revision
        );

        let canvas_area = div()
            .flex_1()
            .relative()
            .bg(rgb(BG))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                let (x, y) = this.to_canvas(ev.position, window);
                let dy = f32::from(ev.delta.pixel_delta(px(20.0)).y);
                let mut v = this.draw.vp.get();
                v.zoom_at(x, y, (dy * 0.002).exp());
                this.draw.vp.set(v);
                this.touch();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, _| {
                    let (x, y) = this.to_canvas(ev.position, window);
                    this.painting = Some(vec![this.draw.vp.get().screen_to_image(x, y)]);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, _| this.panning = Some(ev.position)),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                let sf = window.scale_factor();
                if let (Some(from), Some(MouseButton::Right)) = (this.panning, ev.pressed_button) {
                    let mut v = this.draw.vp.get();
                    v.pan_by(f32::from(ev.position.x - from.x) * sf, f32::from(ev.position.y - from.y) * sf);
                    this.draw.vp.set(v);
                    this.panning = Some(ev.position);
                    this.touch();
                    cx.notify();
                } else if this.painting.is_some() && ev.pressed_button == Some(MouseButton::Left) {
                    let (x, y) = this.to_canvas(ev.position, window);
                    let p = this.draw.vp.get().screen_to_image(x, y);
                    this.painting.as_mut().expect("checked").push(p);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if let Some(points) = this.painting.take() {
                        this.session.dispatch(Intent::Stroke(points));
                        this.touch();
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(MouseButton::Right, cx.listener(|this, _: &MouseUpEvent, _, _| this.panning = None))
            .child(canvas(|_, _, _| (), move |bounds, _, window, _| paint_tiles(bounds, window, &draw)).size_full())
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
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .child(bar)
            .child(div().flex_1().flex().flex_row().child(toolbox).child(canvas_area).child(layers))
    }
}

fn paint_tiles(bounds: Bounds<Pixels>, window: &mut Window, draw: &Draw) {
    draw.bounds.set(Some(bounds));
    let sf = window.scale_factor();
    let vp = draw.vp.get();
    let level = draw.level.get();
    let step = (1u32 << level) as f32;
    let cache = draw.cache.borrow();
    for key in draw.visible.borrow().iter() {
        let Some(entry) = cache.get(key) else { continue };
        let (w, h) = {
            let s = entry.image.size(0);
            (s.width.0 as f32, s.height.0 as f32)
        };
        // Tile origin in level pixels -> image px -> device px.
        let (ox, oy) = ((key.tx * app_core::TILE) as f32, (key.ty * app_core::TILE) as f32);
        let dev = |lx: f32, ly: f32| ((lx * step) * vp.zoom + vp.pan_x, (ly * step) * vp.zoom + vp.pan_y);
        let (sx, sy) = dev(ox, oy);
        let (ex, ey) = dev(ox + w, oy + h);
        let tile_bounds = Bounds {
            origin: point(bounds.origin.x + px(sx / sf), bounds.origin.y + px(sy / sf)),
            size: size(px((ex - sx) / sf), px((ey - sy) / sf)),
        };
        let _ = window.paint_image(tile_bounds, tile_bounds, Corners::default(), entry.image.clone(), 0, false);
    }
}

fn main() {
    let scenario = std::env::args().any(|a| a == "--scenario");
    let (w, h) = image_size_from_env();
    let t = Instant::now();
    let session = Session::new(w, h);
    eprintln!("session ready in {:.0} ms ({w}x{h})", t.elapsed().as_secs_f32() * 1e3);

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            move |_, cx| cx.new(|_| AppView::new(session, scenario)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
