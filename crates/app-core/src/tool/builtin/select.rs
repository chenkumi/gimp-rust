//! Rectangle, ellipse, fuzzy (wand) and by-color selection.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimprectangleselecttool.c` (`button_release`, `commit`, `real_select`),
//! `gimpellipseselecttool.c`, `gimpselectiontool.c` (modifier -> operation), `gimpregionselecttool.c` and
//! `gimpfuzzyselecttool.c`, `gimpbycolorselecttool.c`
//! (shortcut Shift+O, no connectivity options).
//!
//! What is aligned:
//! - Shift adds, Ctrl subtracts, both intersect; the modifiers held at press choose the operation.
//! - `precision PIXEL_BORDER`: each corner is rounded to the nearest pixel border (`ROUND`), not snapped outwards.
//! - A click (or a drag that rounds to a 0x0 rectangle) is `gimp_rectangle_select_tool_commit`'s "click" case: with
//!   Replace or Intersect it clears the selection, with Add or Subtract it does nothing.
//! - Wand options and defaults (`gimpregionselectoptions.c`), see `options.rs`.
//!
//! Not aligned yet (the selection is applied when the button is released, there is no editable rectangle):
//! - GIMP keeps the rectangle as an editable widget after the drag, applies it live and commits on Enter / tool change.
//!   Here a drag that is cancelled or interrupted by a tool change is dropped.
//! - A click *inside* the selection makes GIMP create an editable rectangle from the selection bounds; the selection
//!   itself is unchanged, and so it is here. "Inside" is approximated by the selection's bounding box (GIMP samples the
//!   mask's opacity at the point).
//! - Fixed size / aspect / expand from centre / rounded corners options, feather for the shape tools, and the wand's threshold drag
//!   (dragging up and down changes the threshold in GIMP).

use crate::tool::RegionRequest;
use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{Command, Point, Rect};

use super::options::{by_color_select_options, fuzzy_select_options, wand_options};
use crate::tool::{
    Action, ActiveModifiers, ControlAction, ControlReason, CoordPrecision, CursorHint, Key, KeyEvent, Mods, Overlay,
    OverlayShape, OverlayStyle, PointerEvent, PointerPhase, ReleaseKind, Shortcut, Tool, ToolEnv, ToolId, ToolInfo,
    ToolEvent, ToolOptionSpec, ToolOutput, ToolTraits, DirtyKind,
};

pub const RECT_SELECT: &str = "gimp:rect-select";
pub const ELLIPSE_SELECT: &str = "gimp:ellipse-select";
pub const FUZZY_SELECT: &str = "gimp:fuzzy-select";
pub const BY_COLOR_SELECT: &str = "gimp:by-color-select";

/// GIMP `gimp_selection_tool_get_operation` for the modifiers held at press.
pub fn op_from_mods(m: Mods) -> SelectionOp {
    match (m.shift, m.ctrl) {
        (false, false) => SelectionOp::Replace,
        (true, false) => SelectionOp::Add,
        (false, true) => SelectionOp::Subtract,
        (true, true) => SelectionOp::Intersect,
    }
}

/// `ROUND()` of GLib's macros: `(int) (x + 0.5)`, which for the coordinates we see (clipped to the image later) is a floor.
fn round(v: f32) -> i32 {
    (v + 0.5).floor() as i32
}

/// The rectangle between two corners, each rounded to the nearest pixel border.
pub fn rounded_rect(a: (f32, f32), b: (f32, f32)) -> Rect {
    let (x0, x1) = (round(a.0.min(b.0)), round(a.0.max(b.0)));
    let (y0, y1) = (round(a.1.min(b.1)), round(a.1.max(b.1)));
    Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
}

fn info(id: &str, label: &str, icon: &str, key: char, options: Vec<ToolOptionSpec>, wants_click: bool) -> ToolInfo {
    ToolInfo {
        id: ToolId::new(id),
        label: label.into(),
        group: "Select".into(),
        icon: icon.into(),
        shortcut: Some(Shortcut { key: Key::Char(key), mods: Mods::default() }),
        options,
        traits: ToolTraits {
            wants_click,
            active_modifiers: ActiveModifiers::Separate,
            precision: if wants_click { CoordPrecision::PixelBorder } else { CoordPrecision::Pixel },
            // GIMP rect select: `dirty_mask IMAGE_SIZE | SELECTION`, `dirty_action COMMIT`.
            on_dirty: vec![(DirtyKind::ImageSize, ControlAction::Commit), (DirtyKind::Selection, ControlAction::Commit)],
            preserve: false,
        },
    }
}

/// Shortcut "R" (`gimprectangleselecttool.c`).
pub fn rect_select_info() -> ToolInfo {
    info(RECT_SELECT, "Rectangle Select", "rect-select", 'r', Vec::new(), true)
}

/// Shortcut "E" (`gimpellipseselecttool.c`). `antialias` is the selection option (default TRUE).
pub fn ellipse_select_info() -> ToolInfo {
    use gimp_engine::extension::{ParamSpec, ParamType};
    use gimp_engine::Value;
    let antialias = ToolOptionSpec {
        param: ParamSpec {
            name: "antialias".into(),
            label: "Antialiasing".into(),
            ty: ParamType::Bool,
            default: Some(Value::Bool(true)),
            range: None,
        },
        group: "Selection".into(),
        widget: crate::tool::OptionWidget::Checkbox,
        scope: crate::tool::OptionScope::PerTool,
    };
    info(ELLIPSE_SELECT, "Ellipse Select", "ellipse-select", 'e', vec![antialias], true)
}

/// Shortcut "U" (`gimpfuzzyselecttool.c`).
pub fn fuzzy_select_info() -> ToolInfo {
    info(FUZZY_SELECT, "Fuzzy Select", "fuzzy-select", 'u', fuzzy_select_options(), false)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Rect,
    Ellipse,
}

struct Drag {
    start: (f32, f32),
    op: SelectionOp,
}

/// Rectangle and ellipse select: a drag draws a rubber band, the release selects.
pub struct ShapeSelectTool {
    info: ToolInfo,
    shape: Shape,
    drag: Option<Drag>,
    /// The release sent a command: the rubber band stays until its result is in, so the band hands over to the
    /// marching ants without a gap.
    pending: bool,
}

impl ShapeSelectTool {
    pub fn rect() -> Self {
        Self { info: rect_select_info(), shape: Shape::Rect, drag: None, pending: false }
    }

    pub fn ellipse() -> Self {
        Self { info: ellipse_select_info(), shape: Shape::Ellipse, drag: None, pending: false }
    }

    /// The band shows the rectangle that will be selected: corners on pixel borders (`PIXEL_BORDER`), so the band and
    /// the marching ants that replace it coincide.
    fn band(&self, from: (f32, f32), to: (f32, f32)) -> Overlay {
        let r = rounded_rect(from, to);
        let (from, to) = ((r.x as f32, r.y as f32), ((r.x + r.w as i32) as f32, (r.y + r.h as i32) as f32));
        let shape = match self.shape {
            Shape::Rect => OverlayShape::Rect { from, to },
            Shape::Ellipse => OverlayShape::Ellipse { from, to },
        };
        Overlay::single(OverlayStyle::Rubber, shape)
    }

    /// Forget the drag and clear the rubber band.
    fn drop_drag(&mut self) -> ToolOutput {
        let had = self.drag.take().is_some() | std::mem::take(&mut self.pending);
        ToolOutput { overlay: had.then(Overlay::empty), ..Default::default() }
    }

    fn select(&self, env: &ToolEnv, op: SelectionOp, rect: Rect) -> Action {
        let shape = match self.shape {
            Shape::Rect => SelectionShape::Rect(rect),
            Shape::Ellipse => SelectionShape::Ellipse { rect, antialias: env.options.bool("antialias").unwrap_or(true) },
        };
        let label = match self.shape {
            Shape::Rect => "Rectangle select",
            Shape::Ellipse => "Ellipse select",
        };
        Action::Task { label: label.into(), command: Command::Select { doc: env.doc, op, shape } }
    }

    /// `gimp_rectangle_select_tool_commit`'s click case.
    fn click(&self, env: &ToolEnv, op: SelectionOp, at: (f32, f32)) -> Vec<Action> {
        let inside = env.selection_bounds.is_some_and(|b| {
            let (x, y) = (round(at.0), round(at.1));
            x >= b.x && y >= b.y && x < b.x + b.w as i32 && y < b.y + b.h as i32
        });
        if inside {
            return vec![]; // GIMP turns the selection bounds into an editable rectangle; the selection is unchanged
        }
        match op {
            SelectionOp::Replace | SelectionOp::Intersect => vec![Action::Task {
                label: "Select none".into(),
                command: Command::Select { doc: env.doc, op: SelectionOp::Replace, shape: SelectionShape::None },
            }],
            SelectionOp::Add | SelectionOp::Subtract => vec![],
        }
    }
}

impl Tool for ShapeSelectTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        // Commit and Halt both end here: nothing is applied before the release.
        self.drop_drag()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                self.drag = Some(Drag { start: e.pos, op: op_from_mods(e.mods) });
                let stale = std::mem::take(&mut self.pending).then(Overlay::empty);
                ToolOutput { overlay: stale, cursor: Some(CursorHint::Crosshair), ..Default::default() }
            }
            PointerPhase::Move => match &self.drag {
                Some(d) => ToolOutput { overlay: Some(self.band(d.start, e.pos)), ..Default::default() },
                None => ToolOutput::none(),
            },
            PointerPhase::Up => {
                let Some(d) = self.drag.take() else { return ToolOutput::none() };
                let mut out = ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() };
                let end = if e.release == Some(ReleaseKind::Click) { d.start } else { e.pos };
                if e.release == Some(ReleaseKind::Cancel) {
                    return out;
                }
                let band = self.band(d.start, end);
                let rect = rounded_rect(d.start, end);
                out.actions = if rect.w == 0 && rect.h == 0 {
                    self.click(env, d.op, d.start)
                } else {
                    vec![self.select(env, d.op, rect)]
                };
                // Keep the band under the new selection until the command is done (see `pending`).
                if out.actions.iter().any(|a| matches!(a, Action::Task { command: Command::Select { shape: SelectionShape::Rect(_) | SelectionShape::Ellipse { .. }, .. }, .. })) {
                    out.overlay = Some(band);
                    self.pending = true;
                }
                out
            }
            PointerPhase::Cancel => self.drop_drag(),
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn event(&mut self, e: &ToolEvent, _: &ToolEnv) -> ToolOutput {
        match e {
            // On success the band stays until the session reports the selection change (`control(Commit)`), which it does
            // once the new marching ants are ready.
            ToolEvent::ActionFailed { .. } if self.pending => {
                self.pending = false;
                ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() }
            }
            _ => ToolOutput::none(),
        }
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.drag.is_some() {
            let mut out = self.drop_drag();
            out.consumed = true;
            return out;
        }
        ToolOutput::none()
    }

    /// Also while the release's command is out: the interaction stays open until its result arrives.
    fn busy(&self) -> bool {
        self.drag.is_some() || self.pending
    }
}

pub fn by_color_select_info() -> ToolInfo {
    let mut i = info(BY_COLOR_SELECT, "Select by Color", "by-color-select", 'o', by_color_select_options(), false);
    i.shortcut = Some(Shortcut { key: Key::Char('o'), mods: Mods { shift: true, ..Mods::default() } });
    i
}

/// A wand press being dragged: GIMP changes the threshold with the distance from the press.
struct WandDrag {
    start: (f32, f32),
    op: SelectionOp,
    threshold: f32,
    /// Preview sampling level, from the zoom at the press.
    level: u8,
}

/// Fuzzy select: the release selects the region around the press position; dragging right or down raises the threshold,
/// left or up lowers it, and the region is outlined while dragging. Select by Color is the same tool without
/// connectivity: every similar pixel is selected.
///
/// Ported behaviour (GPL-3.0-or-later): `app/tools/gimpregionselecttool.c` `gimp_region_select_tool_motion` (one
/// threshold step per two pixels along the longer axis, clamped to 0..255; the option itself is left unchanged). When
/// zoomed out the distance is counted in screen pixels (GIMP: always image pixels, which jumps on a large canvas).
pub struct FuzzySelectTool {
    info: ToolInfo,
    drag: Option<WandDrag>,
    by_color: bool,
    /// The selection was requested; the preview stays until the new marching ants are ready.
    pending: bool,
}

impl FuzzySelectTool {
    pub fn new() -> Self {
        Self { info: fuzzy_select_info(), drag: None, by_color: false, pending: false }
    }

    pub fn by_color() -> Self {
        Self { info: by_color_select_info(), drag: None, by_color: true, pending: false }
    }

    /// The pixel under the press (`floor`, not rounded to a border) with the dragged threshold.
    fn request(&self, d: &WandDrag, env: &ToolEnv) -> Option<RegionRequest> {
        let mut options = wand_options(env.options, !self.by_color);
        options.threshold = d.threshold;
        let at = Point { x: d.start.0.floor() as i32, y: d.start.1.floor() as i32 };
        env.active_layer.map(|layer| RegionRequest { layer, at, options, level: d.level })
    }

    fn show(&self, env: &ToolEnv) -> ToolOutput {
        let region = self.drag.as_ref().and_then(|d| self.request(d, env));
        ToolOutput { region: Some(region), cursor: Some(CursorHint::Wand), ..Default::default() }
    }

    fn clear(&mut self) -> ToolOutput {
        self.drag = None;
        self.pending = false;
        ToolOutput { region: Some(None), ..Default::default() }
    }
}

impl Default for FuzzySelectTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for FuzzySelectTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.clear()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                let threshold = wand_options(env.options, !self.by_color).threshold;
                let level = e.image_per_screen.max(1.0).log2().floor().min(6.0) as u8;
                self.drag = Some(WandDrag { start: e.pos, op: op_from_mods(e.mods), threshold, level });
                self.pending = false;
                self.show(env)
            }
            PointerPhase::Move => {
                let saved = wand_options(env.options, !self.by_color).threshold;
                let Some(d) = &mut self.drag else { return ToolOutput::none() };
                let (dx, dy) = ((e.pos.0 - d.start.0).trunc(), (e.pos.1 - d.start.1).trunc());
                let distance = if dx.abs() > dy.abs() { dx } else { dy } / e.image_per_screen.max(1.0);
                let threshold = (saved + distance / 2.0).clamp(0.0, 255.0);
                if threshold == d.threshold {
                    return ToolOutput::none();
                }
                d.threshold = threshold;
                self.show(env)
            }
            PointerPhase::Up => {
                let Some(d) = self.drag.take() else { return ToolOutput::none() };
                if e.release == Some(ReleaseKind::Cancel) {
                    return self.clear();
                }
                let Some(RegionRequest { layer, at, options, .. }) = self.request(&d, env) else {
                    return ToolOutput::action(Action::Message("No active layer".into()));
                };
                self.pending = true;
                ToolOutput::action(Action::Task {
                    label: if self.by_color { "Select by Color" } else { "Magic wand" }.into(),
                    command: Command::Select { doc: env.doc, op: d.op, shape: SelectionShape::Wand { layer, at, options } },
                })
            }
            PointerPhase::Cancel => self.clear(),
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn event(&mut self, e: &ToolEvent, _: &ToolEnv) -> ToolOutput {
        match e {
            ToolEvent::ActionFailed { .. } if self.pending => self.clear(),
            _ => ToolOutput::none(),
        }
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.drag.is_some() {
            return ToolOutput { consumed: true, ..self.clear() };
        }
        ToolOutput::none()
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::{Button, PointerSource, ToolOptions, ToolQuery};
    use gimp_engine::{DocId, LayerId, Rgba, Size};

    struct NoQuery;
    impl ToolQuery for NoQuery {
        fn sample_pixel(&self, _: (i32, i32), _: bool, _: u32) -> Option<Rgba> {
            None
        }
    }

    fn with_env<R>(specs: &[ToolOptionSpec], sel: Option<Rect>, layer: Option<LayerId>, f: impl FnOnce(&ToolEnv) -> R) -> R {
        let options = ToolOptions::defaults(specs);
        let env = ToolEnv {
            doc: DocId(1),
            revision: 0,
            doc_size: Size { w: 100, h: 100 },
            active_layer: layer,
            layers: &[],
            selection_bounds: sel,
            selection_gen: 0,
            in_flight: 0,
            image_per_screen: 1.0,
            fg: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
            bg: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            options: &options,
            query: &NoQuery,
        };
        f(&env)
    }

    fn ev(phase: PointerPhase, pos: (f32, f32), mods: Mods, release: Option<ReleaseKind>) -> PointerEvent {
        PointerEvent {
            phase,
            pos,
            screen_pos: pos,
            button: Some(Button::Primary),
            click_count: 1,
            release,
            mods,
            source: PointerSource::Mouse,
            pressure: 1.0,
            tilt: (0.0, 0.0),
            time_us: 0,
            image_per_screen: 1.0,
            coalesced: vec![],
        }
    }

    fn drag(t: &mut dyn Tool, env: &ToolEnv, a: (f32, f32), b: (f32, f32), mods: Mods) -> ToolOutput {
        t.pointer(&ev(PointerPhase::Down, a, mods, None), env);
        t.pointer(&ev(PointerPhase::Move, b, mods, None), env);
        t.pointer(&ev(PointerPhase::Up, b, mods, Some(ReleaseKind::Normal)), env)
    }

    fn select_cmd(out: &ToolOutput) -> (SelectionOp, SelectionShape) {
        match &out.actions[..] {
            [Action::Task { command: Command::Select { op, shape, .. }, .. }] => (*op, shape.clone()),
            other => panic!("{other:?}"),
        }
    }

    const SHIFT: Mods = Mods { shift: true, ctrl: false, alt: false };
    const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false };
    const BOTH: Mods = Mods { shift: true, ctrl: true, alt: false };

    #[test]
    fn modifiers_at_press_choose_the_operation() {
        assert_eq!(op_from_mods(Mods::default()), SelectionOp::Replace);
        assert_eq!(op_from_mods(SHIFT), SelectionOp::Add);
        assert_eq!(op_from_mods(CTRL), SelectionOp::Subtract);
        assert_eq!(op_from_mods(BOTH), SelectionOp::Intersect);
    }

    #[test]
    fn corners_round_to_the_nearest_pixel_border() {
        // PIXEL_BORDER: 10.4 -> 10, 20.6 -> 21; the old outward snapping would give 10 and 21 as well but 2.6 -> 3, 2.4 -> 2 differ.
        assert_eq!(rounded_rect((10.4, 2.4), (20.6, 8.6)), Rect::new(10, 2, 11, 7));
        assert_eq!(rounded_rect((20.6, 8.6), (10.4, 2.4)), Rect::new(10, 2, 11, 7), "corner order does not matter");
        assert_eq!(rounded_rect((3.4, 3.4), (3.6, 3.6)).w, 1, "3.4 -> 3 and 3.6 -> 4");
        assert_eq!(rounded_rect((3.1, 3.1), (3.4, 3.4)), Rect::new(3, 3, 0, 0));
    }

    #[test]
    fn a_rect_drag_selects_with_the_modifier_operation() {
        with_env(&[], None, Some(LayerId(1)), |env| {
            for (m, op) in [(Mods::default(), SelectionOp::Replace), (SHIFT, SelectionOp::Add), (CTRL, SelectionOp::Subtract), (BOTH, SelectionOp::Intersect)] {
                let mut t = ShapeSelectTool::rect();
                let out = drag(&mut t, env, (10.0, 10.0), (30.0, 20.0), m);
                assert_eq!(select_cmd(&out), (op, SelectionShape::Rect(Rect::new(10, 10, 20, 10))));
                assert!(matches!(&out.overlay, Some(o) if !o.is_empty()), "the band stays until the result is in");
                assert_eq!(t.event(&ToolEvent::CommandFinished, env).overlay, None, "finishing alone does not remove the band");
                assert_eq!(t.control(ControlAction::Commit, ControlReason::Dirty(DirtyKind::Selection), env).overlay, Some(Overlay::empty()));
                assert!(!t.busy());
            }
        });
    }

    #[test]
    fn the_ellipse_uses_its_antialias_option() {
        let specs = ellipse_select_info().options;
        with_env(&specs, None, None, |env| {
            let out = drag(&mut ShapeSelectTool::ellipse(), env, (0.0, 0.0), (10.0, 10.0), Mods::default());
            assert!(matches!(select_cmd(&out).1, SelectionShape::Ellipse { antialias: true, .. }));
        });
        let mut options = ToolOptions::defaults(&specs);
        options.set("antialias", gimp_engine::Value::Bool(false));
        let env = ToolEnv {
            doc: DocId(1), revision: 0, doc_size: Size { w: 1, h: 1 }, active_layer: None, layers: &[], selection_bounds: None,
            selection_gen: 0, in_flight: 0, image_per_screen: 1.0, fg: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, bg: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            options: &options, query: &NoQuery,
        };
        let out = drag(&mut ShapeSelectTool::ellipse(), &env, (0.0, 0.0), (10.0, 10.0), Mods::default());
        assert!(matches!(select_cmd(&out).1, SelectionShape::Ellipse { antialias: false, .. }));
    }

    #[test]
    fn moving_draws_a_rubber_band_and_escape_drops_it() {
        with_env(&[], None, None, |env| {
            let mut t = ShapeSelectTool::rect();
            t.pointer(&ev(PointerPhase::Down, (5.0, 5.0), Mods::default(), None), env);
            assert!(t.busy());
            let out = t.pointer(&ev(PointerPhase::Move, (9.0, 7.0), Mods::default(), None), env);
            assert_eq!(out.overlay, Some(Overlay::single(OverlayStyle::Rubber, OverlayShape::Rect { from: (5.0, 5.0), to: (9.0, 7.0) })));
            // corners land on pixel borders, like the selection that will result
            let out = t.pointer(&ev(PointerPhase::Move, (9.4, 7.6), Mods::default(), None), env);
            assert_eq!(out.overlay, Some(Overlay::single(OverlayStyle::Rubber, OverlayShape::Rect { from: (5.0, 5.0), to: (9.0, 8.0) })));
            let esc = KeyEvent { key: Key::Escape, mods: Mods::default(), pressed: true };
            let out = t.key(&esc, env);
            assert!(out.consumed && out.actions.is_empty());
            assert_eq!(out.overlay, Some(Overlay::empty()));
            // the button is still down: the release afterwards does nothing
            let out = t.pointer(&ev(PointerPhase::Up, (9.0, 7.0), Mods::default(), Some(ReleaseKind::Normal)), env);
            assert!(out.actions.is_empty());
            // Escape with nothing in progress is not consumed
            assert!(!t.key(&esc, env).consumed);
        });
    }

    #[test]
    fn a_click_outside_the_selection_clears_it_only_for_replace_and_intersect() {
        let sel = Some(Rect::new(50, 50, 10, 10));
        with_env(&[], sel, None, |env| {
            for (m, clears) in [(Mods::default(), true), (BOTH, true), (SHIFT, false), (CTRL, false)] {
                let mut t = ShapeSelectTool::rect();
                t.pointer(&ev(PointerPhase::Down, (5.0, 5.0), m, None), env);
                let out = t.pointer(&ev(PointerPhase::Up, (6.0, 6.0), m, Some(ReleaseKind::Click)), env);
                assert_eq!(out.actions.len(), usize::from(clears), "{m:?}");
                if clears {
                    assert_eq!(select_cmd(&out), (SelectionOp::Replace, SelectionShape::None));
                }
            }
        });
    }

    #[test]
    fn a_click_inside_the_selection_bounds_leaves_the_selection_alone() {
        with_env(&[], Some(Rect::new(50, 50, 10, 10)), None, |env| {
            let mut t = ShapeSelectTool::rect();
            t.pointer(&ev(PointerPhase::Down, (55.0, 55.0), Mods::default(), None), env);
            let out = t.pointer(&ev(PointerPhase::Up, (55.0, 55.0), Mods::default(), Some(ReleaseKind::Click)), env);
            assert!(out.actions.is_empty());
        });
    }

    #[test]
    fn a_drag_that_rounds_to_nothing_is_a_click() {
        with_env(&[], None, None, |env| {
            let out = drag(&mut ShapeSelectTool::rect(), env, (3.1, 3.1), (3.4, 3.4), Mods::default());
            assert_eq!(select_cmd(&out), (SelectionOp::Replace, SelectionShape::None));
        });
    }

    #[test]
    fn a_degenerate_line_is_still_selected_like_gimp() {
        // GIMP only treats w == 0 && h == 0 as a click; a zero-height rectangle goes to the selection code.
        with_env(&[], None, None, |env| {
            let out = drag(&mut ShapeSelectTool::rect(), env, (3.0, 3.0), (30.0, 3.2), Mods::default());
            assert_eq!(select_cmd(&out).1, SelectionShape::Rect(Rect::new(3, 3, 27, 0)));
        });
    }

    #[test]
    fn a_cancelled_pointer_or_tool_change_applies_nothing() {
        with_env(&[], None, None, |env| {
            let mut t = ShapeSelectTool::rect();
            t.pointer(&ev(PointerPhase::Down, (5.0, 5.0), Mods::default(), None), env);
            let out = t.pointer(&ev(PointerPhase::Cancel, (5.0, 5.0), Mods::default(), None), env);
            assert!(out.actions.is_empty() && !t.busy());
            t.pointer(&ev(PointerPhase::Down, (5.0, 5.0), Mods::default(), None), env);
            let out = t.control(ControlAction::Commit, ControlReason::ToolChanged, env);
            assert!(out.actions.is_empty() && !t.busy());
        });
    }

    #[test]
    fn the_wand_selects_the_pixel_under_the_press_with_the_option_values() {
        let specs = fuzzy_select_info().options;
        with_env(&specs, None, Some(LayerId(4)), |env| {
            let mut t = FuzzySelectTool::new();
            t.pointer(&ev(PointerPhase::Down, (12.7, 3.2), SHIFT, None), env);
            // a drag away from the press does not move the seed, it raises the threshold (36 px on the longer axis)
            t.pointer(&ev(PointerPhase::Move, (40.0, 40.0), SHIFT, None), env);
            let out = t.pointer(&ev(PointerPhase::Up, (40.0, 40.0), SHIFT, Some(ReleaseKind::Normal)), env);
            let (op, shape) = select_cmd(&out);
            assert_eq!(op, SelectionOp::Add);
            let SelectionShape::Wand { layer, at, options } = shape else { panic!() };
            assert_eq!((layer, at), (LayerId(4), Point { x: 12, y: 3 }));
            assert_eq!(options, gimp_engine::command::WandOptions { threshold: 33.0, ..Default::default() });
        });
    }

    #[test]
    fn the_wand_needs_an_active_layer() {
        with_env(&fuzzy_select_info().options, None, None, |env| {
            let mut t = FuzzySelectTool::new();
            t.pointer(&ev(PointerPhase::Down, (1.0, 1.0), Mods::default(), None), env);
            let out = t.pointer(&ev(PointerPhase::Up, (1.0, 1.0), Mods::default(), Some(ReleaseKind::Normal)), env);
            assert_eq!(out.actions, vec![Action::Message("No active layer".into())]);
        });
    }

    #[test]
    fn the_declared_traits_and_shortcuts_are_gimps() {
        let r = rect_select_info();
        assert!(r.traits.wants_click);
        assert_eq!(r.traits.precision, CoordPrecision::PixelBorder);
        assert_eq!(r.traits.active_modifiers, ActiveModifiers::Separate);
        assert!(!r.traits.preserve);
        assert!(!fuzzy_select_info().traits.wants_click);
        let keys: Vec<_> = [rect_select_info(), ellipse_select_info(), fuzzy_select_info()].iter().map(|i| i.shortcut.unwrap().key).collect();
        assert_eq!(keys, [Key::Char('r'), Key::Char('e'), Key::Char('u')]);
    }
}
