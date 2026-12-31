//! Brush and eraser: one transaction from press to release.
//!
//! The stroke is `BeginTransaction`, `StrokeBegin`, one `StrokeSegment` per pointer event (merged by the executor if the
//! engine falls behind), `StrokeEnd`, `CommitTransaction`: one undo step. Escape, a lost pointer or a failed command
//! aborts it and leaves the document untouched.
//!
//! The stabilizer (`crate::stabilizer`) only knows positions. Pressure, tilt and time of the engine samples are
//! interpolated between the raw samples that produced them: points a stabilizer emits for one raw sample (smoothing
//! lags, curve filling adds points) get values stepped linearly from the previous raw sample to this one.
//!
//! GIMP alignment (`app/paint/gimppaintoptions.c`, `app/tools/gimppaintoptions-gui.c` defaults): size 20, spacing 0.1,
//! colour = the foreground. Not aligned: hardness is fixed at 0.8 (engine brush has no GIMP brush set), no dynamics,
//! opacity or paint mode; "Smooth stroke" defaults to our `Smooth` stabilizer instead of GIMP's "off".

use gimp_engine::command::{BrushSettings, StrokeSample};
use gimp_engine::{Command, DocId, Rgba, Value};

use super::options::{airbrush_options, ink_options, eraser_options, brush_tool_options, stabilizer_kind};
use crate::stabilizer::{Pt, RawSample, StrokeContext, StrokeStabilizer};
use crate::tool::{
    Action, ControlAction, ControlReason, Key, KeyEvent, Mods, PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv, ToolId,
    ToolInfo, ToolOutput, ToolTraits,
};
use crate::StabilizerKind;

pub const PAINTBRUSH: &str = "gimp:paintbrush";
pub const ERASER: &str = "gimp:eraser";
pub const PENCIL: &str = "gimp:pencil";

/// The brush that strokes an outline with a paint tool: that tool's brush settings at full opacity, no dynamics.
pub(crate) fn stroke_brush(o: &crate::tool::ToolOptions, color: Rgba) -> BrushSettings {
    let float = |k: &str, d: f64| o.float(k).unwrap_or(d) as f32;
    let name = match o.get("brush") {
        Some(Value::String(n)) => n.clone(),
        _ => "round".into(),
    };
    BrushSettings { view_zoom: 1.0, fade: Default::default(), expand: None,
        mode: Default::default(),
        dynamics: Default::default(),
        mirror: Default::default(), reflect: false, jitter: 0.0, force: 0.5, ramp: None,
        aspect_ratio: float("aspect-ratio", 0.0),
        angle: float("angle", 0.0),
        brush: name,
        size: float("size", 20.0),
        hardness: float("hardness", 0.5),
        spacing: float("spacing", 0.1),
        opacity: 1.0,
        incremental: matches!(o.get("incremental"), Some(Value::Bool(true))),
        hard: false,
        color,
        erase: false,
    }
}
pub const AIRBRUSH: &str = "gimp:airbrush";
pub const INK: &str = "gimp:ink";

/// Shortcuts from `gimppaintbrushtool.c` ("P") and `gimperasertool.c` ("<shift>E").
pub fn paintbrush_info() -> ToolInfo {
    info(PAINTBRUSH, "Paintbrush", "paintbrush", Shortcut { key: Key::Char('p'), mods: Mods::default() })
}

/// `gimppenciltool.c` ("N"): the paintbrush with a hard-edged mask.
pub fn pencil_info() -> ToolInfo {
    info(PENCIL, "Pencil", "pencil", Shortcut { key: Key::Char('n'), mods: Mods::default() })
}

/// `gimpairbrushtool.c` ("A"): the paintbrush whose dabs build up by `flow`, also while the pointer rests
/// (`gimpairbrush.c`: one stamp every `1000 / 60 / (rate / 100)` ms after the last motion, unless "Motion only").
pub fn airbrush_info() -> ToolInfo {
    ToolInfo { options: airbrush_options(), ..info(AIRBRUSH, "Airbrush", "airbrush", Shortcut { key: Key::Char('a'), mods: Mods::default() }) }
}

/// `gimpinktool.c` ("K"): a calligraphy nib that answers to speed, pressure and tilt.
pub fn ink_info() -> ToolInfo {
    ToolInfo { options: ink_options(), ..info(INK, "Ink", "ink", Shortcut { key: Key::Char('k'), mods: Mods::default() }) }
}

/// Alt held at the press flips "Anti erase" (`gimp_eraser_tool_modifier_key`).
pub fn eraser_info() -> ToolInfo {
    let shortcut = Shortcut { key: Key::Char('e'), mods: Mods { shift: true, ..Mods::default() } };
    ToolInfo { options: eraser_options(), ..info(ERASER, "Eraser", "eraser", shortcut) }
}

fn info(id: &str, label: &str, icon: &str, shortcut: Shortcut) -> ToolInfo {
    ToolInfo {
        id: ToolId::new(id),
        label: label.into(),
        group: "Paint".into(),
        icon: icon.into(),
        shortcut: Some(shortcut),
        // 鉛筆的遮罩是硬邊,沒有力道。
        options: brush_tool_options()
            .into_iter()
            .filter(|o| id != PENCIL || o.param.name != "force")
            .chain(if id == ERASER { vec![] } else { super::options::expand_options() })
            .collect(),
        traits: ToolTraits::default(),
    }
}

/// One raw sample's pen state.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pen {
    pressure: f32,
    tilt: (f32, f32),
    time_ms: f32,
}

/// Engine samples for the points a stabilizer emitted for one raw sample: pressure, tilt and time step linearly from
/// `prev` to `cur`, so the last point carries `cur`'s values.
fn engine_samples(prev: Pen, cur: Pen, pts: &[Pt]) -> Vec<StrokeSample> {
    let n = pts.len() as f32;
    pts.iter()
        .enumerate()
        .map(|(i, &pos)| {
            let t = (i + 1) as f32 / n;
            let l = |a: f32, b: f32| a + (b - a) * t;
            StrokeSample {
                pos,
                pressure: l(prev.pressure, cur.pressure),
                tilt: (l(prev.tilt.0, cur.tilt.0), l(prev.tilt.1, cur.tilt.1)),
                time_ms: l(prev.time_ms, cur.time_ms).max(0.0) as u32,
            }
        })
        .collect()
}

struct Stroke {
    doc: DocId,
    stabilizer: Box<dyn StrokeStabilizer>,
    ctx: StrokeContext,
    start_us: u64,
    last: Pen,
    /// The airbrush's timer: milliseconds between stamps (`None` = no timed stamps), when the last one (or the last
    /// motion, seen at the next tick) was, and whether the pointer moved since.
    interval: Option<f64>,
    since: Option<u64>,
    moved: bool,
}

pub struct PaintTool {
    info: ToolInfo,
    erase: bool,
    hard: bool,
    airbrush: bool,
    ink: bool,
    stroke: Option<Stroke>,
}

impl PaintTool {
    pub fn paintbrush() -> Self {
        Self { info: paintbrush_info(), erase: false, hard: false, airbrush: false, ink: false, stroke: None }
    }

    pub fn eraser() -> Self {
        Self { info: eraser_info(), erase: true, hard: false, airbrush: false, ink: false, stroke: None }
    }

    pub fn pencil() -> Self {
        Self { info: pencil_info(), erase: false, hard: true, airbrush: false, ink: false, stroke: None }
    }

    pub fn airbrush() -> Self {
        Self { info: airbrush_info(), erase: false, hard: false, airbrush: true, ink: false, stroke: None }
    }

    pub fn ink() -> Self {
        Self { info: ink_info(), erase: false, hard: false, airbrush: false, ink: true, stroke: None }
    }

    fn label(&self) -> &'static str {
        if self.ink {
            return "Ink";
        }
        if self.airbrush {
            return "Airbrush";
        }
        match (self.erase, self.hard) {
            (true, _) => "Erase Stroke",
            (false, true) => "Pencil",
            (false, false) => "Paint Stroke",
        }
    }

    fn segment(doc: DocId, samples: Vec<StrokeSample>) -> Vec<Action> {
        if samples.is_empty() { vec![] } else { vec![Action::TxExecute(Command::StrokeSegment { doc, samples })] }
    }

    /// Feeds raw samples through the stabilizer and returns the actions for the engine points that came out.
    fn feed(&mut self, e: &PointerEvent) -> Vec<Action> {
        let Some(s) = &mut self.stroke else { return vec![] };
        let mut out = Vec::new();
        let raws = e
            .coalesced
            .iter()
            .map(|c| (c.pos, c.pressure, c.tilt, c.time_us))
            .chain(std::iter::once((e.pos, e.pressure, e.tilt, e.time_us)));
        for (pos, pressure, tilt, time_us) in raws {
            let time = time_us.saturating_sub(s.start_us) as f32 / 1e6;
            let cur = Pen { pressure, tilt, time_ms: time * 1000.0 };
            let pts = s.stabilizer.push(RawSample { pos, time }, &s.ctx);
            out.extend(engine_samples(s.last, cur, &pts));
            s.last = cur;
        }
        Self::segment(s.doc, out)
    }

    /// Normal end: the tail of the stabilizer, `StrokeEnd`, commit.
    fn finish(&mut self) -> Vec<Action> {
        let Some(mut s) = self.stroke.take() else { return vec![] };
        let tail = s.stabilizer.finish(&s.ctx);
        let mut actions = Self::segment(s.doc, engine_samples(s.last, s.last, &tail));
        actions.push(Action::TxExecute(Command::StrokeEnd { doc: s.doc }));
        actions.push(Action::CommitTransaction);
        actions
    }

    fn abort(&mut self) -> Vec<Action> {
        if self.stroke.take().is_some() { vec![Action::AbortTransaction] } else { vec![] }
    }
}

impl Tool for PaintTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.stroke.is_some()
    }

    fn control(&mut self, action: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        let actions = match action {
            ControlAction::Commit => self.finish(),
            ControlAction::Halt => self.abort(),
        };
        ToolOutput { actions, ..Default::default() }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let actions = match e.phase {
            PointerPhase::Down => {
                if self.stroke.is_some() {
                    return ToolOutput::none();
                }
                let Some(layer) = env.active_layer else {
                    return ToolOutput::action(Action::Message("No active layer".into()));
                };
                // GIMP `brush-lock-to-view`(`gimpbrushcore.c`):大小除以目前縮放比例,上限 `GIMP_BRUSH_MAX_SIZE`。
                // 落筆時決定,同一筆中途不變。
                let mut size = env.options.float("size").unwrap_or(20.0) as f32;
                if matches!(env.options.get("lock-to-view"), Some(gimp_engine::Value::Bool(true))) {
                    size = (size * e.image_per_screen).min(10_000.0);
                }
                let spacing = env.options.float("spacing").unwrap_or(0.1) as f32;
                let opacity = env.options.float("opacity").unwrap_or(1.0) as f32;
                let hardness = env.options.float("hardness").unwrap_or(0.5) as f32;
                let incremental = matches!(env.options.get("incremental"), Some(gimp_engine::Value::Bool(true)));
                let name = match env.options.get("brush") {
                    Some(gimp_engine::Value::String(n)) => n.clone(),
                    _ => "round".into(),
                };
                let aspect_ratio = env.options.float("aspect-ratio").unwrap_or(0.0) as f32;
                let mut angle = env.options.float("angle").unwrap_or(0.0) as f32;
                // 鎖定到視圖的筆刷跟著視圖轉與翻(`coords->angle` / `coords->reflect`,`gimpdisplayshell-transform.c`)。
                let mut reflect = false;
                if matches!(env.options.get("lock-to-view"), Some(gimp_engine::Value::Bool(true))) {
                    angle -= env.view.angle + if env.view.flip_v { 180.0 } else { 0.0 };
                    reflect = env.view.flip_h ^ env.view.flip_v;
                }
                let kind = match env.options.get("stabilizer") {
                    Some(gimp_engine::Value::String(n)) => stabilizer_kind(n).unwrap_or_default(),
                    _ => StabilizerKind::default(),
                };
                let ctx = StrokeContext { image_per_screen: e.image_per_screen.max(1e-3), step: (size * 0.25).max(1.0) };
                let mut stabilizer = kind.create();
                stabilizer.begin(RawSample { pos: e.pos, time: 0.0 }, &ctx);
                let first = Pen { pressure: e.pressure, tilt: e.tilt, time_ms: 0.0 };
                let rate = env.options.float("rate").unwrap_or(50.0);
                let motion_only = matches!(env.options.get("motion-only"), Some(gimp_engine::Value::Bool(true)));
                let interval = (self.airbrush && rate > 0.0 && !motion_only).then_some((1000.0 / 60.0) / (rate / 100.0));
                self.stroke = Some(Stroke { doc: env.doc, stabilizer, ctx, start_us: e.time_us, last: first, interval, since: None, moved: true });
                let dynamics = super::options::dynamics(env.options);
                let (jitter, force) = super::options::jitter_force(env.options);
                let ramp = super::options::color_ramp(dynamics, env);
                let brush = BrushSettings { view_zoom: 1.0 / e.image_per_screen.max(1e-3), fade: super::options::fade(env.options), expand: super::options::expand(env.options), mode: super::options::paint_mode(env.options), dynamics, mirror: Default::default(), reflect, jitter, force, ramp, aspect_ratio, angle, brush: name, size, hardness, spacing, opacity, incremental, hard: self.hard || env.options.bool("hard") == Some(true), color: env.fg, erase: self.erase };
                let mut a = vec![
                    Action::BeginTransaction { label: self.label().into() },
                    Action::TxExecute(if self.ink {
                        Command::InkBegin { doc: env.doc, layer, brush, ink: super::options::ink_settings(env.options) }
                    } else if self.airbrush {
                        let flow = env.options.float("flow").unwrap_or(10.0) as f32 / 100.0;
                        Command::AirbrushBegin { doc: env.doc, layer, brush, flow }
                    } else if self.erase && (matches!(env.options.get("anti-erase"), Some(gimp_engine::Value::Bool(true))) ^ e.mods.alt) {
                        Command::AntiEraseBegin { doc: env.doc, layer, brush }
                    } else {
                        Command::StrokeBegin { doc: env.doc, layer, brush }
                    }),
                ];
                a.extend(Self::segment(
                    env.doc,
                    vec![StrokeSample { pos: e.pos, pressure: e.pressure, tilt: e.tilt, time_ms: 0 }],
                ));
                a
            }
            PointerPhase::Move => {
                if let Some(s) = &mut self.stroke {
                    s.moved = true;
                }
                self.feed(e)
            }
            // The release repeats the last move's position; it is not a new sample (the stabilizer's `finish` ends the
            // stroke at the last position), otherwise a click would paint two dabs.
            PointerPhase::Up => self.finish(),
            PointerPhase::Cancel => self.abort(),
            PointerPhase::Hover => vec![],
        };
        ToolOutput { actions, ..Default::default() }
    }

    fn tick(&mut self, now_ms: u64, _: &ToolEnv) -> ToolOutput {
        let Some(s) = &mut self.stroke else { return ToolOutput::none() };
        let Some(interval) = s.interval else { return ToolOutput::none() };
        // Motion restarts the timer.
        if std::mem::take(&mut s.moved) || s.since.is_none() {
            s.since = Some(now_ms);
            return ToolOutput::none();
        }
        if (now_ms.saturating_sub(s.since.unwrap_or(now_ms)) as f64) < interval {
            return ToolOutput::none();
        }
        s.since = Some(now_ms);
        ToolOutput::action(Action::TxExecute(Command::StrokeStamp { doc: s.doc }))
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.stroke.is_some() {
            return ToolOutput { actions: self.abort(), consumed: true, ..Default::default() };
        }
        ToolOutput::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::options::paint_options;

    fn pen(p: f32, tx: f32, t: f32) -> Pen {
        Pen { pressure: p, tilt: (tx, 0.0), time_ms: t }
    }

    #[test]
    fn engine_points_step_from_the_previous_raw_sample_to_this_one() {
        let out = engine_samples(pen(0.2, 0.0, 0.0), pen(0.8, 30.0, 40.0), &[(1.0, 0.0), (2.0, 0.0), (3.0, 0.0)]);
        let p: Vec<f32> = out.iter().map(|s| s.pressure).collect();
        assert!((p[0] - 0.4).abs() < 1e-6 && (p[1] - 0.6).abs() < 1e-6 && (p[2] - 0.8).abs() < 1e-6, "{p:?}");
        assert_eq!(out[2].tilt.0, 30.0); // the last point carries the current sample's values exactly
        assert_eq!(out.iter().map(|s| s.time_ms).collect::<Vec<_>>(), [13, 26, 40]);
    }

    #[test]
    fn the_shortcuts_are_gimps() {
        assert_eq!(paintbrush_info().shortcut, Some(Shortcut { key: Key::Char('p'), mods: Mods::default() }));
        let e = eraser_info().shortcut.unwrap();
        assert_eq!((e.key, e.mods.shift, e.mods.ctrl, e.mods.alt), (Key::Char('e'), true, false, false));
    }

    #[test]
    fn no_points_means_no_samples() {
        assert!(engine_samples(pen(1.0, 0.0, 0.0), pen(1.0, 0.0, 8.0), &[]).is_empty());
    }

    #[test]
    fn lock_to_view_divides_the_size_by_the_zoom() {
        let size_at = |lock: bool, image_per_screen: f32| {
            let mut options = ToolOptions::defaults(&paint_options());
            options.set("lock-to-view", Value::Bool(lock));
            with_env(Some(LayerId(1)), "raw", |env| {
                let env = ToolEnv { options: &options, ..*env };
                let down = PointerEvent { image_per_screen, ..ev(PointerPhase::Down, 1.0, 0) };
                let out = PaintTool::paintbrush().pointer(&down, &env);
                out.actions.iter().find_map(|a| match a {
                    Action::TxExecute(Command::StrokeBegin { brush, .. }) => Some(brush.size),
                    _ => None,
                })
            })
        };
        assert_eq!(size_at(false, 2.0), Some(20.0));
        assert_eq!(size_at(true, 2.0), Some(40.0), "50% zoom");
        assert_eq!(size_at(true, 0.5), Some(10.0), "200% zoom");
        assert_eq!(size_at(true, 1000.0), Some(10_000.0));
    }

    #[test]
    fn lock_to_view_turns_and_reflects_the_brush_with_the_view() {
        let brush = |lock: bool, view: crate::tool::ViewTurn| {
            let mut options = ToolOptions::defaults(&paint_options());
            options.set("lock-to-view", Value::Bool(lock));
            options.set("angle", Value::Float(30.0));
            with_env(Some(LayerId(1)), "raw", |env| {
                let env = ToolEnv { options: &options, view, ..*env };
                let out = PaintTool::paintbrush().pointer(&ev(PointerPhase::Down, 1.0, 0), &env);
                out.actions.iter().find_map(|a| match a {
                    Action::TxExecute(Command::StrokeBegin { brush, .. }) => Some((brush.angle, brush.reflect)),
                    _ => None,
                })
            })
        };
        let view = |angle, flip_h, flip_v| crate::tool::ViewTurn { angle, flip_h, flip_v };
        assert_eq!(brush(false, view(90.0, true, false)), Some((30.0, false)));
        assert_eq!(brush(true, view(90.0, false, false)), Some((-60.0, false)));
        assert_eq!(brush(true, view(0.0, false, true)), Some((-150.0, true)));
        assert_eq!(brush(true, view(0.0, true, true)), Some((-150.0, false)));
    }

    #[test]
    fn a_single_point_takes_the_current_values() {
        let out = engine_samples(pen(0.2, 0.0, 0.0), pen(0.9, 0.0, 8.0), &[(5.0, 5.0)]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].pressure, 0.9);
        assert_eq!(out[0].time_ms, 8);
    }

    // ───────────── tool behaviour (no engine needed: the tool only produces actions) ─────────────

    use gimp_engine::{LayerId, Rgba, Size, Value};

    use crate::tool::{Button, PointerSample, PointerSource, ToolOptions, ToolQuery};

    struct NoQuery;
    impl ToolQuery for NoQuery {
        fn sample_pixel(&self, _: (i32, i32), _: bool, _: u32) -> Option<Rgba> {
            None
        }
    }

    fn with_env<R>(layer: Option<LayerId>, stabilizer: &str, f: impl FnOnce(&ToolEnv) -> R) -> R {
        let mut options = ToolOptions::defaults(&paint_options());
        options.set("stabilizer", Value::String(stabilizer.into()));
        let env = ToolEnv {
            view: Default::default(),
            quick_mask: false,
            doc: DocId(1),
            revision: 0,
            doc_size: Size { w: 100, h: 100 },
            active_layer: layer,
            layers: &[],
            selection_bounds: None,
            selection_gen: 0,
            path: None, paths: &[], guides: &[], pencil: None, gradient: None, pattern: None, font: "Sans-serif",
            in_flight: 0,
            image_per_screen: 1.0,
            fg: Rgba { r: 0.2, g: 0.4, b: 0.6, a: 1.0 },
            bg: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            options: &options,
            unit: gimp_engine::Unit::Pixel, resolution: gimp_engine::Resolution::default(),
            query: &NoQuery,
        };
        f(&env)
    }

    fn ev(phase: PointerPhase, x: f32, t_ms: u64) -> PointerEvent {
        PointerEvent {
            phase,
            pos: (x, 5.0),
            screen_pos: (x, 5.0),
            button: Some(Button::Primary),
            click_count: 1,
            release: None,
            mods: Mods::default(),
            source: PointerSource::Pen,
            pressure: 0.5,
            tilt: (0.0, 0.0),
            time_us: t_ms * 1000,
            image_per_screen: 1.0,
            coalesced: vec![],
        }
    }

    fn segments(out: &ToolOutput) -> Vec<&Vec<StrokeSample>> {
        out.actions
            .iter()
            .filter_map(|a| match a {
                Action::TxExecute(Command::StrokeSegment { samples, .. }) => Some(samples),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_press_opens_the_transaction_and_paints_the_first_dab_with_the_foreground() {
        with_env(Some(LayerId(7)), "raw", |env| {
            let mut t = PaintTool::paintbrush();
            let out = t.pointer(&ev(PointerPhase::Down, 10.0, 0), env);
            assert!(t.busy());
            assert!(matches!(&out.actions[0], Action::BeginTransaction { label } if label == "Paint Stroke"));
            let Action::TxExecute(Command::StrokeBegin { layer, brush, .. }) = &out.actions[1] else { panic!("{:?}", out.actions) };
            assert_eq!(*layer, LayerId(7));
            assert_eq!((brush.size, brush.spacing, brush.erase), (20.0, 0.1, false));
            assert_eq!(brush.color, env.fg);
            let first = segments(&out);
            assert_eq!(first.len(), 1);
            assert_eq!((first[0][0].pos, first[0][0].pressure), ((10.0, 5.0), 0.5));
        });
    }

    #[test]
    fn the_eraser_erases_and_labels_the_undo_step() {
        with_env(Some(LayerId(1)), "raw", |env| {
            let mut t = PaintTool::eraser();
            let out = t.pointer(&ev(PointerPhase::Down, 10.0, 0), env);
            assert!(matches!(&out.actions[0], Action::BeginTransaction { label } if label == "Erase Stroke"));
            assert!(matches!(&out.actions[1], Action::TxExecute(Command::StrokeBegin { brush, .. }) if brush.erase));
        });
    }

    #[test]
    fn coalesced_samples_all_reach_the_engine_in_order() {
        with_env(Some(LayerId(1)), "raw", |env| {
            let mut t = PaintTool::paintbrush();
            t.pointer(&ev(PointerPhase::Down, 0.0, 0), env);
            let mut m = ev(PointerPhase::Move, 30.0, 24);
            m.coalesced = vec![
                PointerSample { pos: (10.0, 5.0), pressure: 0.3, tilt: (0.0, 0.0), time_us: 8_000 },
                PointerSample { pos: (20.0, 5.0), pressure: 0.4, tilt: (0.0, 0.0), time_us: 16_000 },
            ];
            let out = t.pointer(&m, env);
            let seg = segments(&out);
            assert_eq!(seg.len(), 1, "one action for the event");
            let xs: Vec<f32> = seg[0].iter().map(|s| s.pos.0).collect();
            assert_eq!(xs, [10.0, 20.0, 30.0]);
            let ps: Vec<f32> = seg[0].iter().map(|s| s.pressure).collect();
            assert_eq!(ps, [0.3, 0.4, 0.5]);
            assert_eq!(seg[0].iter().map(|s| s.time_ms).collect::<Vec<_>>(), [8, 16, 24]);
        });
    }

    #[test]
    fn a_release_ends_and_commits_and_cancel_or_escape_abort() {
        with_env(Some(LayerId(1)), "raw", |env| {
            let mut t = PaintTool::paintbrush();
            t.pointer(&ev(PointerPhase::Down, 0.0, 0), env);
            let out = t.pointer(&ev(PointerPhase::Up, 10.0, 8), env);
            assert!(!t.busy());
            let n = out.actions.len();
            assert!(matches!(out.actions[n - 2], Action::TxExecute(Command::StrokeEnd { .. })));
            assert!(matches!(out.actions[n - 1], Action::CommitTransaction));

            t.pointer(&ev(PointerPhase::Down, 0.0, 100), env);
            let out = t.pointer(&ev(PointerPhase::Cancel, 0.0, 108), env);
            assert!(matches!(out.actions[..], [Action::AbortTransaction]));
            assert!(!t.busy());

            t.pointer(&ev(PointerPhase::Down, 0.0, 200), env);
            let esc = KeyEvent { key: Key::Escape, mods: Mods::default(), pressed: true };
            let out = t.key(&esc, env);
            assert!(out.consumed && matches!(out.actions[..], [Action::AbortTransaction]));
            assert!(!t.key(&esc, env).consumed, "nothing to cancel any more");
        });
    }

    #[test]
    fn a_click_is_one_dab_and_an_up_without_a_press_does_nothing() {
        with_env(Some(LayerId(1)), "raw", |env| {
            let mut t = PaintTool::paintbrush();
            assert!(t.pointer(&ev(PointerPhase::Up, 0.0, 0), env).actions.is_empty());
            let down = t.pointer(&ev(PointerPhase::Down, 5.0, 0), env);
            let up = t.pointer(&ev(PointerPhase::Up, 5.0, 8), env);
            let dabs = segments(&down).len() + segments(&up).len();
            assert_eq!(dabs, 1, "the press paints the dab; the unmoved release adds none");
        });
    }

    #[test]
    fn without_an_active_layer_nothing_starts() {
        with_env(None, "raw", |env| {
            let mut t = PaintTool::paintbrush();
            let out = t.pointer(&ev(PointerPhase::Down, 0.0, 0), env);
            assert!(!t.busy());
            assert_eq!(out.actions, vec![Action::Message("No active layer".into())]);
        });
    }

    #[test]
    fn a_commit_control_finishes_the_stroke_and_a_halt_abandons_it() {
        with_env(Some(LayerId(1)), "raw", |env| {
            let mut t = PaintTool::paintbrush();
            t.pointer(&ev(PointerPhase::Down, 0.0, 0), env);
            let out = t.control(ControlAction::Commit, ControlReason::DocumentSaving, env);
            assert!(matches!(out.actions.last(), Some(Action::CommitTransaction)));
            t.pointer(&ev(PointerPhase::Down, 0.0, 100), env);
            let out = t.control(ControlAction::Halt, ControlReason::ToolChanged, env);
            assert!(matches!(out.actions[..], [Action::AbortTransaction]));
            assert!(t.control(ControlAction::Halt, ControlReason::ToolChanged, env).actions.is_empty());
        });
    }
}
