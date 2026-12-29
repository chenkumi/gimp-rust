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
//! - After the drag the rectangle stays editable (`gimptoolrectangle.c`): eight handles and the inside can be dragged,
//!   and each adjustment replaces the step of the previous one. Enter, a click inside, a tool change or any other change
//!   of the document ends it.
//! - A click *inside* the selection makes an editable rectangle from the selection bounds; the selection is unchanged.
//!
//! Not aligned yet:
//! - A new rectangle selects when the button is released; an adjustment also while it is dragged. "Inside" is approximated by the
//!   selection's bounding box (GIMP samples the mask's opacity at the point).
//! - Options: antialias, feather edges (`gimp_channel_select_rectangle` etc. feather the new shape alone, then combine),
//!   rounded corners (`gimp_channel_select_round_rect`, radius capped at half the width / height) and "Expand from
//!   center" (the press is the centre). While dragging, Ctrl flips it and Shift flips the fixed rule.
//! - Extension (GIMP has none): "Lock radius to view" (`lock-to-view`, off by default) takes the corner radius in screen
//!   pixels, converted with the zoom of the drag, like the paint tools' "Lock brush to view". The selection itself is
//!   image data, so it keeps the radius it was made with.
//! - Fixed rule (`fixed-rule-active`, `fixed-rule`: aspect ratio, width, height, size): applied to the drag as
//!   `gimp_tool_rectangle_apply_fixed_rule` does for a new rectangle (no constraint to the image), see [`ShapeSelectTool::corners`].
//!   Size reuses the width and height values (GIMP has separate `desired-fixed-size-*`).
//! - The editable rectangle's position / size can be typed (`x`, `y`, `width`, `height`), and "Auto shrink"
//!   (`gimp_pickable_auto_shrink`, active layer only; "Shrink merged" is not offered) is the field `auto-shrink`.
//!   Highlight and composition guides as in the crop tool.
//! - The keys are read from the pointer events, so a flip shows with the next movement, not on the key press itself.

use crate::tool::RegionRequest;
use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{Command, Point, Rect, Value};

use super::crop_tool::{adjusted, border, grab_sides, guide_lines, handles, normalized, sides_of, Grab, Sides};
use super::options::{by_color_select_options, fuzzy_select_options, shape_select_options, wand_options};
use crate::tool::{
    Action, ActiveModifiers, ControlAction, ControlReason, CoordPrecision, CursorHint, Key, KeyEvent, Mods, Overlay,
    OverlayShape, OverlayStyle, PointerEvent, PointerPhase, ReleaseKind, Shortcut, Tool, ToolEnv, ToolId, ToolInfo,
    ToolEvent, ToolField, ToolOptionSpec, ToolOutput, ToolTraits, DirtyKind,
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

/// The corner radius in image pixels. "Lock radius to view" (an extension, GIMP has none) makes the option a size in
/// screen pixels: the zoom at hand (`image_per_screen`) converts it, as the paint tools' lock-to-view does.
fn corner_radius(env: &ToolEnv, per_screen: f32) -> f32 {
    let radius = env.options.float("corner-radius").map_or(10.0, |r| r as f32);
    if env.options.bool("lock-to-view").unwrap_or(false) { radius * per_screen.max(1e-3) } else { radius }
}

/// The outline of a rounded rectangle as a closed polyline, in the order of the selection outline (the left edge
/// down first) so that the band's dashes line up with the marching ants that replace it. The radius is capped at half
/// the shorter side, as the selection does (`MIN (corner_radius, MIN (w / 2.0, h / 2.0))`).
pub fn round_rect_outline(from: (f32, f32), to: (f32, f32), radius: f32) -> Vec<(f32, f32)> {
    const STEPS: usize = 16;
    let (lx, rx, ty, by) = (from.0.min(to.0), from.0.max(to.0), from.1.min(to.1), from.1.max(to.1));
    let r = radius.max(0.0).min((rx - lx) / 2.0).min((by - ty) / 2.0);
    if r <= 0.0 {
        return vec![(lx, ty), (lx, by), (rx, by), (rx, ty)];
    }
    // Top left, bottom left, bottom right, top right: each arc is a quarter turn, the angle is the usual maths one
    // (y flipped for the screen) and the arcs start at the top, left, bottom and right of their circle.
    let corners = [((lx + r, ty + r), 90.0f32), ((lx + r, by - r), 180.0), ((rx - r, by - r), 270.0), ((rx - r, ty + r), 0.0)];
    let mut points = Vec::with_capacity(4 * (STEPS + 1));
    for ((cx, cy), start) in corners {
        for i in 0..=STEPS {
            let a = (start + 90.0 * i as f32 / STEPS as f32).to_radians();
            points.push((cx + r * a.cos(), cy - r * a.sin()));
        }
    }
    points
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
            handoff_group: None,
        },
    }
}

/// Shortcut "R" (`gimprectangleselecttool.c`).
pub fn rect_select_info() -> ToolInfo {
    info(RECT_SELECT, "Rectangle Select", "rect-select", 'r', shape_select_options(true), true)
}

/// Shortcut "E" (`gimpellipseselecttool.c`). `antialias` is the selection option (default TRUE).
pub fn ellipse_select_info() -> ToolInfo {
    info(ELLIPSE_SELECT, "Ellipse Select", "ellipse-select", 'e', shape_select_options(false), true)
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
    /// The modifiers at the press: they chose the operation, so only a change from them flips an option.
    mods: Mods,
}

impl Drag {
    /// `gimp_tool_rectangle_motion_modifier`: while dragging, each press or release of Shift flips "fixed rule" and of
    /// Ctrl flips "expand from center".
    fn flips(&self, now: Mods) -> (bool, bool) {
        (now.shift != self.mods.shift, now.ctrl != self.mods.ctrl)
    }
}

/// `gimp_tool_rectangle_apply_fixed_rule` for a dragged handle: a fixed width or height keeps its extent, a fixed
/// aspect ratio sets the other side (around the middle for a side handle, away from the fixed corner otherwise).
fn fixed_sides(env: &ToolEnv, from: Sides, now: Sides, grab: Grab) -> Sides {
    let Grab::Resize(hx, hy) = grab else { return now };
    if !env.options.bool("fixed-rule-active").unwrap_or(false) {
        return now;
    }
    let Some(Value::String(rule)) = env.options.get("fixed-rule") else { return now };
    let mut s = now;
    match rule.as_str() {
        "size" => return from,
        "width" => (s[0], s[2]) = (from[0], from[2]),
        "height" => (s[1], s[3]) = (from[1], from[3]),
        "aspect" => {
            let option = |name: &str| env.options.float(name).unwrap_or(1.0) as f32;
            let aspect = (option("aspect-numerator") / option("aspect-denominator")).clamp(1.0 / env.doc_size.h.max(1) as f32, env.doc_size.w.max(1) as f32);
            let (w, h) = ((s[2] - s[0]) as f32, (s[3] - s[1]) as f32);
            // 哪一邊決定大小:拖水平邊的控制點時是寬,垂直邊是高,角落取比較大的那邊。
            let by_width = hy == 0 || (hx != 0 && w.abs() >= h.abs() * aspect);
            if by_width {
                let height = (w.abs() / aspect).round() as i32;
                match hy {
                    -1 => s[1] = s[3] - height,
                    1 => s[3] = s[1] + height,
                    _ => (s[1], s[3]) = ((from[1] + from[3] - height) / 2, (from[1] + from[3] - height) / 2 + height),
                }
            } else {
                let width = (h.abs() * aspect).round() as i32;
                match hx {
                    -1 => s[0] = s[2] - width,
                    1 => s[2] = s[0] + width,
                    _ => (s[0], s[2]) = ((from[0] + from[2] - width) / 2, (from[0] + from[2] - width) / 2 + width),
                }
            }
        }
        _ => {}
    }
    s
}

/// The rectangle that stays after a selection and can be adjusted.
struct Editable {
    sides: Sides,
    op: SelectionOp,
    /// The document revision the frame belongs to; `None` until the tool's own command has finished. Any other
    /// revision means something else changed the document, and the frame goes.
    revision: Option<u64>,
    /// The revision when the tool's command was sent: an unchanged one means it made no undo step.
    sent_at: u64,
    /// The last undo step is this rectangle's selection, so an adjustment takes it back first.
    own_step: bool,
}

/// A handle (or the inside) of the editable rectangle being dragged.
struct Adjust {
    grab: Grab,
    start: (f32, f32),
    from: Sides,
    now: Sides,
}

/// `gimp_pickable_auto_shrink` (`app/core/gimppickable-auto-shrink.c`) within `rect` of a `width` x `height` RGBA8
/// buffer: two transparent neighbouring corners trim transparency, otherwise two equal neighbouring corners trim that
/// colour. `None`: nothing to trim, nothing but background, or no background to be told.
pub(crate) fn auto_shrink(data: &[u8], width: i32, height: i32, rect: Rect) -> Option<Rect> {
    let (mut x0, mut y0) = (rect.x.max(0), rect.y.max(0));
    let (mut x1, mut y1) = ((rect.x + rect.w as i32).min(width), (rect.y + rect.h as i32).min(height));
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let pixel = |x: i32, y: i32| {
        let i = (y as usize * width as usize + x as usize) * 4;
        &data[i..i + 4]
    };
    let (a, b, c, d) = (pixel(x0, y0), pixel(x0, y1 - 1), pixel(x1 - 1, y0), pixel(x1 - 1, y1 - 1));
    let clear = |p: &[u8]| p[3] == 0;
    let background = if (clear(a) && clear(b)) || (clear(a) && clear(c)) || (clear(b) && clear(d)) || (clear(c) && clear(d)) {
        None
    } else if a == b || a == c {
        Some(a)
    } else if d == c || d == b {
        Some(d)
    } else {
        return None;
    };
    let empty = |x: i32, y: i32| background.map_or_else(|| clear(pixel(x, y)), |bg| pixel(x, y) == bg);
    y0 = (y0..y1).find(|&y| (x0..x1).any(|x| !empty(x, y)))?;
    y1 = (y0..y1).rev().find(|&y| (x0..x1).any(|x| !empty(x, y)))? + 1;
    x0 = (x0..x1).find(|&x| (y0..y1).any(|y| !empty(x, y)))?;
    x1 = (x0..x1).rev().find(|&x| (y0..y1).any(|y| !empty(x, y)))? + 1;
    let shrunk = Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
    (shrunk != rect).then_some(shrunk)
}

/// Rectangle and ellipse select: a drag draws a rubber band, the release selects.
pub struct ShapeSelectTool {
    info: ToolInfo,
    shape: Shape,
    drag: Option<Drag>,
    /// The release sent a command: the rubber band stays until its result is in, so the band hands over to the
    /// marching ants without a gap.
    pending: bool,
    editable: Option<Editable>,
    adjust: Option<Adjust>,
}

impl ShapeSelectTool {
    pub fn rect() -> Self {
        Self { info: rect_select_info(), shape: Shape::Rect, drag: None, pending: false, editable: None, adjust: None }
    }

    pub fn ellipse() -> Self {
        Self { info: ellipse_select_info(), shape: Shape::Ellipse, drag: None, pending: false, editable: None, adjust: None }
    }

    /// The band shows the rectangle that will be selected: corners on pixel borders (`PIXEL_BORDER`), so the band and
    /// the marching ants that replace it coincide.
    fn band(&self, env: &ToolEnv, per_screen: f32, from: (f32, f32), to: (f32, f32)) -> Overlay {
        let r = rounded_rect(from, to);
        let (from, to) = ((r.x as f32, r.y as f32), ((r.x + r.w as i32) as f32, (r.y + r.h as i32) as f32));
        let shape = match self.shape {
            // Rounded corners: the band is the outline of what will be selected, so the corners show while dragging.
            Shape::Rect if env.options.bool("round-corners").unwrap_or(false) => {
                OverlayShape::RoundRect { from, to, radius: corner_radius(env, per_screen) }
            }
            Shape::Rect => OverlayShape::Rect { from, to },
            Shape::Ellipse => OverlayShape::Ellipse { from, to },
        };
        let mut overlay = Self::decoration(env, from, to);
        overlay.shapes.push((OverlayStyle::Rubber, shape));
        overlay
    }

    /// The highlight (the outside darkened) and the composition guides of the rectangle from `from` to `to`.
    fn decoration(env: &ToolEnv, (x0, y0): (f32, f32), (x1, y1): (f32, f32)) -> Overlay {
        let mut shapes = Vec::new();
        if env.options.bool("highlight").unwrap_or(false) {
            let opacity = env.options.float("highlight-opacity").unwrap_or(0.5) as f32;
            shapes.push((OverlayStyle::Guide, OverlayShape::Shade { keep: ((x0, y0), (x1, y1)), opacity }));
        }
        if let Some(Value::String(kind)) = env.options.get("guide") {
            shapes.extend(guide_lines(kind, x0, y0, x1, y1).into_iter().map(|(a, b)| {
                (OverlayStyle::Guide, OverlayShape::Polyline { points: vec![a, b], closed: false })
            }));
        }
        Overlay { shapes }
    }

    /// Forget the drag and clear the rubber band.
    fn drop_drag(&mut self, env: &ToolEnv) -> ToolOutput {
        let had = self.drag.take().is_some() | std::mem::take(&mut self.pending) | self.adjust.take().is_some();
        ToolOutput { overlay: had.then(|| self.frame_overlay(env)), ..Default::default() }
    }

    /// The handles of the editable rectangle (empty without one, or while its command is out).
    fn frame_overlay(&self, env: &ToolEnv) -> Overlay {
        match &self.editable {
            Some(e) if e.revision.is_some() => {
                let [x0, y0, x1, y1] = e.sides;
                let mut overlay = Self::decoration(env, (x0 as f32, y0 as f32), (x1 as f32, y1 as f32));
                overlay.shapes.extend(handles(e.sides));
                overlay
            }
            _ => Overlay::empty(),
        }
    }

    /// Ends the editable rectangle; the selection stays as it is.
    fn close_frame(&mut self) -> ToolOutput {
        let had = self.editable.take().is_some() | self.adjust.take().is_some();
        ToolOutput { overlay: had.then(Overlay::empty), ..Default::default() }
    }

    /// The release of an adjustment: the new rectangle replaces the previous step.
    fn apply_adjustment(&mut self, env: &ToolEnv, per_screen: f32, a: Adjust) -> ToolOutput {
        let actions = self.replace_step(env, per_screen, a.now);
        if actions.is_empty() {
            return ToolOutput { overlay: Some(self.frame_overlay(env)), ..Default::default() };
        }
        let [x0, y0, x1, y1] = normalized(a.now);
        let band = self.band(env, per_screen, (x0 as f32, y0 as f32), (x1 as f32, y1 as f32));
        self.pending = true;
        ToolOutput { actions, overlay: Some(band), ..Default::default() }
    }

    /// The commands that make `sides` the editable rectangle in place of the previous step; empty when there is
    /// nothing to change.
    fn replace_step(&mut self, env: &ToolEnv, per_screen: f32, sides: Sides) -> Vec<Action> {
        let Some(e) = &mut self.editable else { return Vec::new() };
        let sides = normalized(sides);
        let (w, h) = ((sides[2] - sides[0]) as u32, (sides[3] - sides[1]) as u32);
        if sides == e.sides || w == 0 || h == 0 {
            return Vec::new();
        }
        // 上一個命令沒有留下復原步驟(選取沒有變)時不可以 Undo,否則會退掉使用者之前的操作。
        // 命令還在做的時候版本本來就沒變,它的復原步驟仍算自己的。
        if e.revision.is_none() && env.in_flight == 0 {
            e.own_step &= env.revision != e.sent_at;
        }
        let undo = e.own_step.then_some(Action::Undo);
        (e.sides, e.revision, e.sent_at, e.own_step) = (sides, None, env.revision, true);
        let op = e.op;
        undo.into_iter().chain([self.select(env, per_screen, op, Rect::new(sides[0], sides[1], w, h))]).collect()
    }

    /// The two corners of a drag, after "Expand from center" and the fixed rule of `gimptoolrectangle.c`:
    /// - Expand from center: the press is the centre and the pointer one corner (`x1 = 2 * center_x - x2`), otherwise
    ///   the press and the pointer are opposite corners.
    /// - Aspect ratio (`apply_aspect`, the selection tools have no constraint to the image): the side that is too short
    ///   grows, in the direction of the drag (symmetrically around the centre when expanding from the centre).
    /// - Width / Height (`apply_fixed_width` / `_height`): that extent is fixed and centred on the *press*
    ///   (`center_x_on_fixed_center` is the press for a new rectangle), the other follows the pointer.
    /// - Size: the rectangle has the size and is centred on the pointer (GIMP switches to moving at once).
    fn corners(env: &ToolEnv, start: (f32, f32), pos: (f32, f32), (flip_rule, flip_center): (bool, bool)) -> ((f32, f32), (f32, f32)) {
        let option = |name: &str, default: f64| env.options.float(name).unwrap_or(default) as f32;
        let rule = match env.options.get("fixed-rule") {
            Some(Value::String(r)) if env.options.bool("fixed-rule-active").unwrap_or(false) != flip_rule => Some(r.as_str()),
            _ => None,
        };
        let (fw, fh) = (option("fixed-width", 100.0), option("fixed-height", 100.0));
        if rule == Some("size") {
            return ((pos.0 - fw / 2.0, pos.1 - fh / 2.0), (pos.0 + fw / 2.0, pos.1 + fh / 2.0));
        }
        let (mut ex, mut ey) = (pos.0 - start.0, pos.1 - start.1);
        if rule == Some("aspect") && (ex != 0.0 || ey != 0.0) {
            // `CLAMP (numerator / denominator, 1 / image height, image width)`.
            let aspect = (option("aspect-numerator", 1.0) / option("aspect-denominator", 1.0))
                .clamp(1.0 / env.doc_size.h.max(1) as f32, env.doc_size.w.max(1) as f32);
            let (mut w, mut h) = (ex.abs(), ey.abs());
            if w / h > aspect {
                h = w / aspect;
            } else if w / h < aspect {
                w = aspect * h;
            }
            ex = if ex < 0.0 { -w } else { w };
            ey = if ey < 0.0 { -h } else { h };
        }
        let centered = env.options.bool("fixed-center").unwrap_or(false) != flip_center;
        let (mut a, mut b) = if centered {
            ((start.0 - ex, start.1 - ey), (start.0 + ex, start.1 + ey))
        } else {
            (start, (start.0 + ex, start.1 + ey))
        };
        if rule == Some("width") {
            (a.0, b.0) = (start.0 - fw / 2.0, start.0 + fw / 2.0);
        }
        if rule == Some("height") {
            (a.1, b.1) = (start.1 - fh / 2.0, start.1 + fh / 2.0);
        }
        (a, b)
    }

    fn select(&self, env: &ToolEnv, per_screen: f32, op: SelectionOp, rect: Rect) -> Action {
        let antialias = env.options.bool("antialias").unwrap_or(true);
        let shape = match self.shape {
            // `gimp_rectangle_select_tool_real_select`: rounded corners use the round rectangle (radius capped by the
            // engine at half the width / height), and then the antialias option applies.
            Shape::Rect if env.options.bool("round-corners").unwrap_or(false) => SelectionShape::RoundRect {
                rect,
                radius: corner_radius(env, per_screen),
                antialias,
            },
            Shape::Rect => SelectionShape::Rect(rect),
            Shape::Ellipse => SelectionShape::Ellipse { rect, antialias },
        };
        // "Feather edges" feathers the new shape alone, then combines it with the selection.
        let shape = match env.options.bool("feather") {
            Some(true) => SelectionShape::Feathered {
                shape: Box::new(shape),
                radius: env.options.float("feather-radius").map_or(10.0, |r| r as f32),
            },
            _ => shape,
        };
        let label = match (self.shape, env.options.bool("round-corners").unwrap_or(false)) {
            (Shape::Rect, true) => "Rounded rectangle select",
            (Shape::Rect, false) => "Rectangle select",
            (Shape::Ellipse, _) => "Ellipse select",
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
            return vec![]; // the caller turns the selection bounds into an editable rectangle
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
    fn snap_box(&self) -> Option<crate::tool::guides::SnapBox> {
        self.adjust.as_ref().and_then(|a| super::crop_tool::frame_snap_box(a.from, a.grab, a.start))
    }

    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput {
        // Commit and Halt both end here: nothing is applied before the release. A changed selection is most often the
        // tool's own command; `refresh` compares revisions to tell.
        if !matches!(reason, ControlReason::Dirty(_)) {
            self.editable = None;
        }
        let mut out = self.drop_drag(env);
        out.overlay = Some(self.frame_overlay(env));
        out
    }

    /// Highlight and guides are drawn with the handles: show a changed option at once.
    fn option_changed(&mut self, name: &str, _: &Value, env: &ToolEnv) -> ToolOutput {
        // `gimp_rectangle_select_tool_options_notify`:這些選項改了,可調整中的選取要重做。
        if matches!(name, "antialias" | "feather" | "feather-radius" | "round-corners" | "corner-radius") && self.drag.is_none() && self.adjust.is_none() {
            if let Some(e) = &mut self.editable {
                let sides = e.sides;
                // 清掉記錄的邊,`replace_step` 才不會當成沒有變化。
                e.sides = [0; 4];
                let actions = self.replace_step(env, env.image_per_screen, sides);
                return ToolOutput { actions, ..Default::default() };
            }
        }
        let shown = !self.pending && self.drag.is_none() && self.editable.as_ref().is_some_and(|e| e.revision.is_some());
        ToolOutput { overlay: shown.then(|| self.frame_overlay(env)), ..Default::default() }
    }

    fn refresh(&mut self, env: &ToolEnv) -> ToolOutput {
        if env.in_flight > 0 || self.adjust.is_some() || self.drag.is_some() {
            return ToolOutput::none();
        }
        let Some(e) = &mut self.editable else { return ToolOutput::none() };
        match e.revision {
            None => {
                e.own_step &= env.revision != e.sent_at;
                e.revision = Some(env.revision);
                // While the band is still up (the new outline is not ready), `control` brings the handles.
                ToolOutput { overlay: (!self.pending).then(|| self.frame_overlay(env)), ..Default::default() }
            }
            Some(at) if at != env.revision => self.close_frame(),
            Some(_) => ToolOutput::none(),
        }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                // Without modifiers a press on the editable rectangle adjusts it.
                if let Some(f) = self.editable.as_ref().filter(|f| f.revision == Some(env.revision) && !e.mods.shift && !e.mods.ctrl) {
                    let grab = grab_sides(f.sides, e.pos, e.image_per_screen);
                    if grab != Grab::None {
                        self.adjust = Some(Adjust { grab, start: e.pos, from: f.sides, now: f.sides });
                        return ToolOutput { cursor: Some(CursorHint::Crosshair), ..Default::default() };
                    }
                }
                self.editable = None;
                self.drag = Some(Drag { start: e.pos, op: op_from_mods(e.mods), mods: e.mods });
                let stale = std::mem::take(&mut self.pending).then(Overlay::empty);
                ToolOutput { overlay: stale, cursor: Some(CursorHint::Crosshair), ..Default::default() }
            }
            PointerPhase::Move if self.adjust.is_some() => {
                let a = self.adjust.as_mut().expect("checked");
                a.now = adjusted(a.from, a.grab, border(e.pos.0) - border(a.start.0), border(e.pos.1) - border(a.start.1));
                a.now = fixed_sides(env, a.from, a.now, a.grab);
                let (now, [x0, y0, x1, y1]) = (a.now, normalized(a.now));
                let band = self.band(env, e.image_per_screen, (x0 as f32, y0 as f32), (x1 as f32, y1 as f32));
                // 放開前就套用:上一次的命令做完才送下一個。
                let actions = if env.in_flight == 0 { self.replace_step(env, e.image_per_screen, now) } else { Vec::new() };
                ToolOutput { actions, overlay: Some(band), ..Default::default() }
            }
            PointerPhase::Move => match &self.drag {
                Some(d) => {
                    let (a, b) = Self::corners(env, d.start, e.pos, d.flips(e.mods));
                    ToolOutput { overlay: Some(self.band(env, e.image_per_screen, a, b)), ..Default::default() }
                }
                None => ToolOutput::none(),
            },
            PointerPhase::Up if self.adjust.is_some() => {
                let mut a = self.adjust.take().expect("checked");
                if e.release == Some(ReleaseKind::Cancel) {
                    // 拖曳中已經套用過的要換回原來的矩形。
                    let actions = self.replace_step(env, e.image_per_screen, a.from);
                    return ToolOutput { actions, overlay: Some(self.frame_overlay(env)), ..Default::default() };
                }
                if e.release == Some(ReleaseKind::Click) {
                    // A click inside confirms; on a handle it does nothing.
                    return if a.grab == Grab::Move { self.close_frame() } else { ToolOutput { overlay: Some(self.frame_overlay(env)), ..Default::default() } };
                }
                a.now = adjusted(a.from, a.grab, border(e.pos.0) - border(a.start.0), border(e.pos.1) - border(a.start.1));
                a.now = fixed_sides(env, a.from, a.now, a.grab);
                self.apply_adjustment(env, e.image_per_screen, a)
            }
            PointerPhase::Up => {
                let Some(d) = self.drag.take() else { return ToolOutput::none() };
                let mut out = ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() };
                let end = if e.release == Some(ReleaseKind::Click) { d.start } else { e.pos };
                if e.release == Some(ReleaseKind::Cancel) {
                    return out;
                }
                let (a, b) = Self::corners(env, d.start, end, d.flips(e.mods));
                let band = self.band(env, e.image_per_screen, a, b);
                let rect = rounded_rect(a, b);
                out.actions = if rect.w == 0 && rect.h == 0 {
                    self.click(env, d.op, d.start)
                } else {
                    vec![self.select(env, e.image_per_screen, d.op, rect)]
                };
                // Keep the band under the new selection until the command is done (see `pending`).
                let selects = out.actions.iter().any(|a| {
                    matches!(a, Action::Task { command: Command::Select { shape, .. }, .. } if *shape != SelectionShape::None)
                });
                if selects {
                    out.overlay = Some(band);
                    self.pending = true;
                    let sides = [rect.x, rect.y, rect.x + rect.w as i32, rect.y + rect.h as i32];
                    self.editable = Some(Editable { sides, op: d.op, revision: None, sent_at: env.revision, own_step: true });
                } else if rect.w == 0 && rect.h == 0 && out.actions.is_empty() && d.op == SelectionOp::Replace {
                    // A click inside the selection: its bounds become the editable rectangle.
                    if let Some(b) = env.selection_bounds {
                        let (x, y) = (round(d.start.0), round(d.start.1));
                        if x >= b.x && y >= b.y && x < b.x + b.w as i32 && y < b.y + b.h as i32 {
                            self.editable = Some(Editable { sides: sides_of(b), op: SelectionOp::Replace, revision: Some(env.revision), sent_at: env.revision, own_step: false });
                            out.overlay = Some(self.frame_overlay(env));
                        }
                    }
                }
                out
            }
            PointerPhase::Cancel => self.drop_drag(env),
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn event(&mut self, e: &ToolEvent, _: &ToolEnv) -> ToolOutput {
        if matches!(e, ToolEvent::ActionFailed { .. }) {
            self.editable = None;
        }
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

    fn fields(&self) -> Vec<ToolField> {
        let Some(e) = self.editable.as_ref().filter(|e| e.revision.is_some() && self.adjust.is_none()) else { return Vec::new() };
        let [x0, y0, x1, y1] = e.sides;
        let limit = f64::from(1 << 19);
        let field = |name, label, value: i32, min| ToolField { name, label, value: f64::from(value), min, max: limit };
        vec![field("x", "X", x0, -limit), field("y", "Y", y0, -limit), field("width", "Width", x1 - x0, 1.0), field("height", "Height", y1 - y0, 1.0)]
    }

    fn set_field(&mut self, name: &str, value: f64, env: &ToolEnv) -> ToolOutput {
        let Some(e) = self.editable.as_ref().filter(|e| e.revision == Some(env.revision)) else { return ToolOutput::none() };
        let from = e.sides;
        let [x0, y0, x1, y1] = from;
        let v = value.round() as i32;
        let now = match name {
            "x" => [v, y0, v + (x1 - x0), y1],
            "y" => [x0, v, x1, v + (y1 - y0)],
            "width" => [x0, y0, x0 + v.max(1), y1],
            "height" => [x0, y0, x1, y0 + v.max(1)],
            "auto-shrink" => {
                let Some((pixels, at)) = env.active_layer.and_then(|l| env.query.source_handle(l)).and_then(|h| (h.read)(false)) else {
                    return ToolOutput::none();
                };
                let rect = Rect::new(x0 - at.x, y0 - at.y, (x1 - x0) as u32, (y1 - y0) as u32);
                let Some(r) = auto_shrink(&pixels.data, pixels.size.w as i32, pixels.size.h as i32, rect) else { return ToolOutput::none() };
                sides_of(Rect::new(r.x + at.x, r.y + at.y, r.w, r.h))
            }
            _ => return ToolOutput::none(),
        };
        self.apply_adjustment(env, env.image_per_screen, Adjust { grab: Grab::Move, start: (0.0, 0.0), from, now })
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && (self.drag.is_some() || self.adjust.is_some()) {
            let mut out = self.drop_drag(env);
            out.consumed = true;
            return out;
        }
        if e.pressed && matches!(e.key, Key::Enter | Key::Escape) && self.editable.is_some() {
            return ToolOutput { consumed: true, ..self.close_frame() };
        }
        ToolOutput::none()
    }

    /// Also while the release's command is out: the interaction stays open until its result arrives.
    fn busy(&self) -> bool {
        self.drag.is_some() || self.adjust.is_some() || self.pending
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
            view: Default::default(),
            doc: DocId(1),
            revision: 0,
            doc_size: Size { w: 100, h: 100 },
            active_layer: layer,
            layers: &[],
            quick_mask: false,
            selection_bounds: sel,
            selection_gen: 0,
            path: None, paths: &[], guides: &[], pencil: None, gradient: None, pattern: None, font: "Sans-serif",
            in_flight: 0,
            image_per_screen: 1.0,
            fg: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
            bg: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            options: &options,
            unit: gimp_engine::Unit::Pixel, resolution: gimp_engine::Resolution::default(),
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
    fn a_key_pressed_while_dragging_flips_expand_from_center() {
        with_env(&[], None, Some(LayerId(1)), |env| {
            let mut t = ShapeSelectTool::rect();
            t.pointer(&ev(PointerPhase::Down, (30.0, 30.0), Mods::default(), None), env);
            t.pointer(&ev(PointerPhase::Move, (40.0, 35.0), CTRL, None), env);
            let out = t.pointer(&ev(PointerPhase::Up, (40.0, 35.0), CTRL, Some(ReleaseKind::Normal)), env);
            assert_eq!(select_cmd(&out), (SelectionOp::Replace, SelectionShape::Rect(Rect::new(20, 25, 20, 10))));
        });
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
            view: Default::default(),
            quick_mask: false,
            doc: DocId(1), revision: 0, doc_size: Size { w: 1, h: 1 }, active_layer: None, layers: &[], selection_bounds: None,
            selection_gen: 0, path: None, paths: &[], guides: &[], pencil: None, gradient: None, pattern: None, font: "Sans-serif", in_flight: 0, image_per_screen: 1.0, fg: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, bg: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            options: &options, unit: gimp_engine::Unit::Pixel, resolution: gimp_engine::Resolution::default(), query: &NoQuery,
        };
        let out = drag(&mut ShapeSelectTool::ellipse(), &env, (0.0, 0.0), (10.0, 10.0), Mods::default());
        assert!(matches!(select_cmd(&out).1, SelectionShape::Ellipse { antialias: false, .. }));
    }

    /// A tool with the option values set on top of the defaults, handed to `f` with its environment.
    fn with_options<R>(specs: &[ToolOptionSpec], set: &[(&str, gimp_engine::Value)], f: impl FnOnce(&ToolEnv) -> R) -> R {
        let mut options = ToolOptions::defaults(specs);
        for (name, value) in set {
            options.set(name, value.clone());
        }
        let env = ToolEnv {
            view: Default::default(),
            quick_mask: false,
            doc: DocId(1), revision: 0, doc_size: Size { w: 100, h: 100 }, active_layer: None, layers: &[], selection_bounds: None,
            selection_gen: 0, path: None, paths: &[], guides: &[], pencil: None, gradient: None, pattern: None, font: "Sans-serif", in_flight: 0, image_per_screen: 1.0, fg: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, bg: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            options: &options, unit: gimp_engine::Unit::Pixel, resolution: gimp_engine::Resolution::default(), query: &NoQuery,
        };
        f(&env)
    }

    #[test]
    fn rounded_corners_select_a_round_rectangle_with_the_corner_radius() {
        use gimp_engine::Value::{Bool, Float};
        let specs = rect_select_info().options;
        // Off by default: the plain rectangle.
        with_env(&specs, None, None, |env| {
            let out = drag(&mut ShapeSelectTool::rect(), env, (10.0, 10.0), (50.0, 40.0), Mods::default());
            assert_eq!(select_cmd(&out).1, SelectionShape::Rect(Rect::new(10, 10, 40, 30)));
        });
        with_options(&specs, &[("round-corners", Bool(true)), ("corner-radius", Float(6.0)), ("antialias", Bool(false))], |env| {
            let out = drag(&mut ShapeSelectTool::rect(), env, (10.0, 10.0), (50.0, 40.0), Mods::default());
            assert_eq!(
                select_cmd(&out).1,
                SelectionShape::RoundRect { rect: Rect::new(10, 10, 40, 30), radius: 6.0, antialias: false }
            );
            let Action::Task { label, .. } = &out.actions[0] else { panic!() };
            assert_eq!(label, "Rounded rectangle select");
        });
        // GIMP: the radius option is the rectangle tool's; the ellipse tool has none.
        assert!(ellipse_select_info().options.iter().all(|s| s.param.name != "round-corners"));
    }

    #[test]
    fn feather_edges_wrap_the_new_shape_with_the_radius() {
        use gimp_engine::Value::{Bool, Float};
        for (tool, specs) in [(ShapeSelectTool::rect as fn() -> ShapeSelectTool, rect_select_info().options), (ShapeSelectTool::ellipse, ellipse_select_info().options)] {
            with_options(&specs, &[("feather", Bool(true))], |env| {
                let out = drag(&mut tool(), env, (10.0, 10.0), (50.0, 40.0), Mods::default());
                let SelectionShape::Feathered { shape, radius } = select_cmd(&out).1 else { panic!("{:?}", out.actions) };
                assert_eq!(radius, 10.0, "the default radius");
                assert!(matches!(*shape, SelectionShape::Rect(_) | SelectionShape::Ellipse { .. }));
            });
            with_options(&specs, &[("feather", Bool(true)), ("feather-radius", Float(25.0))], |env| {
                let out = drag(&mut tool(), env, (10.0, 10.0), (50.0, 40.0), Mods::default());
                assert!(matches!(select_cmd(&out).1, SelectionShape::Feathered { radius, .. } if radius == 25.0));
            });
            // The radius alone does nothing while "Feather edges" is off.
            with_options(&specs, &[("feather-radius", Float(25.0))], |env| {
                let out = drag(&mut tool(), env, (10.0, 10.0), (50.0, 40.0), Mods::default());
                assert!(!matches!(select_cmd(&out).1, SelectionShape::Feathered { .. }));
            });
        }
    }

    #[test]
    fn the_band_shows_the_rounded_corners_while_dragging() {
        use gimp_engine::Value::{Bool, Float};
        let specs = rect_select_info().options;
        let band = |t: &mut ShapeSelectTool, env: &ToolEnv| {
            t.pointer(&ev(PointerPhase::Down, (10.0, 10.0), Mods::default(), None), env);
            let moved = t.pointer(&ev(PointerPhase::Move, (50.0, 40.0), Mods::default(), None), env);
            moved.overlay.expect("a band").shapes.remove(0).1
        };
        with_options(&specs, &[("round-corners", Bool(true)), ("corner-radius", Float(6.0))], |env| {
            let OverlayShape::RoundRect { from, to, radius } = band(&mut ShapeSelectTool::rect(), env) else {
                panic!("a rounded band is a round rectangle")
            };
            assert_eq!((from, to, radius), ((10.0, 10.0), (50.0, 40.0), 6.0));
            let points = round_rect_outline(from, to, radius);
            // The corner itself is cut off; the arcs start 6 px along the edges, and the outline stays in the rectangle.
            assert!(!points.contains(&(10.0, 10.0)));
            let close = |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).abs() < 1e-3 && (p.1 - q.1).abs() < 1e-3;
            assert!(points.iter().any(|&p| close(p, (10.0, 16.0))), "left edge starts below the corner");
            assert!(points.iter().any(|&p| close(p, (16.0, 10.0))), "top edge starts right of the corner");
            assert!(points.iter().any(|&p| close(p, (50.0, 34.0))) && points.iter().any(|&p| close(p, (44.0, 40.0))));
            assert!(points.iter().all(|p| (10.0..=50.0).contains(&p.0) && (10.0..=40.0).contains(&p.1)));
            // The same corner is on the circle: (10 + 6 - 6 cos 45, 10 + 6 - 6 sin 45).
            let d = 6.0 - 6.0 * std::f32::consts::FRAC_1_SQRT_2;
            assert!(points.iter().any(|&p| close(p, (10.0 + d, 10.0 + d))));
        });
        // Without the option the band is the plain rectangle.
        with_env(&specs, None, None, |env| {
            assert!(matches!(band(&mut ShapeSelectTool::rect(), env), OverlayShape::Rect { .. }));
        });
        // A radius beyond half the shorter side is capped, as the selection does: here 15 for the 40 x 30 rectangle.
        let outline = round_rect_outline((10.0, 10.0), (50.0, 40.0), 1000.0);
        assert!(outline.iter().any(|p| (p.0 - 10.0).abs() < 1e-3 && (p.1 - 25.0).abs() < 1e-3));
        assert!(outline.iter().any(|p| (p.0 - 25.0).abs() < 1e-3 && (p.1 - 10.0).abs() < 1e-3));
    }

    #[test]
    fn lock_to_view_takes_the_radius_in_screen_pixels() {
        use gimp_engine::Value::{Bool, Float};
        let specs = rect_select_info().options;
        let run = |lock: bool, per_screen: f32| {
            with_options(&specs, &[("round-corners", Bool(true)), ("corner-radius", Float(6.0)), ("lock-to-view", Bool(lock))], |env| {
                let mut t = ShapeSelectTool::rect();
                let at = |phase, pos, release| PointerEvent { image_per_screen: per_screen, ..ev(phase, pos, Mods::default(), release) };
                t.pointer(&at(PointerPhase::Down, (10.0, 10.0), None), env);
                let moved = t.pointer(&at(PointerPhase::Move, (110.0, 90.0), None), env);
                let OverlayShape::RoundRect { radius: band, .. } = moved.overlay.unwrap().shapes[0].1 else { panic!() };
                let out = t.pointer(&at(PointerPhase::Up, (110.0, 90.0), Some(ReleaseKind::Normal)), env);
                let SelectionShape::RoundRect { radius, .. } = select_cmd(&out).1 else { panic!() };
                (band, radius)
            })
        };
        // Off (GIMP's behaviour): image pixels at every zoom.
        assert_eq!((run(false, 1.0), run(false, 4.0)), ((6.0, 6.0), (6.0, 6.0)));
        // On: 6 screen pixels are 24 image pixels at 1/4 zoom and 1.5 at 4x; the band and the selection agree.
        assert_eq!((run(true, 4.0), run(true, 0.25)), ((24.0, 24.0), (1.5, 1.5)));
    }

    #[test]
    fn expand_from_center_makes_the_press_the_centre() {
        use gimp_engine::Value::Bool;
        let specs = rect_select_info().options;
        with_options(&specs, &[("fixed-center", Bool(true))], |env| {
            let mut t = ShapeSelectTool::rect();
            // The band follows too: centre (30, 20), corner (40, 30) -> 20 x 20 around the press.
            t.pointer(&ev(PointerPhase::Down, (30.0, 20.0), Mods::default(), None), env);
            let moved = t.pointer(&ev(PointerPhase::Move, (40.0, 30.0), Mods::default(), None), env);
            let band = moved.overlay.expect("a band");
            assert_eq!(band, Overlay::single(OverlayStyle::Rubber, OverlayShape::Rect { from: (20.0, 10.0), to: (40.0, 30.0) }));
            let out = t.pointer(&ev(PointerPhase::Up, (40.0, 30.0), Mods::default(), Some(ReleaseKind::Normal)), env);
            assert_eq!(select_cmd(&out).1, SelectionShape::Rect(Rect::new(20, 10, 20, 20)));
        });
        // Dragging up and left of the press is the same around the centre.
        with_options(&specs, &[("fixed-center", Bool(true))], |env| {
            let out = drag(&mut ShapeSelectTool::rect(), env, (30.0, 20.0), (25.0, 15.0), Mods::default());
            assert_eq!(select_cmd(&out).1, SelectionShape::Rect(Rect::new(25, 15, 10, 10)));
        });
        // A click is still a click, centred or not.
        with_options(&specs, &[("fixed-center", Bool(true))], |env| {
            let out = drag(&mut ShapeSelectTool::rect(), env, (30.0, 20.0), (30.0, 20.0), Mods::default());
            assert!(matches!(&out.actions[..], [Action::Task { command: Command::Select { shape: SelectionShape::None, .. }, .. }]));
        });
    }

    /// `gimp_tool_rectangle_apply_aspect` without a constraint: the side that is too short grows, away from the press.
    #[test]
    fn the_aspect_rule_grows_the_short_side_in_the_direction_of_the_drag() {
        use gimp_engine::Value::{Bool, Float, String as Str};
        let specs = rect_select_info().options;
        let set = [("fixed-rule-active", Bool(true)), ("fixed-rule", Str("aspect".into())), ("aspect-numerator", Float(2.0))];
        let rect_of = |set: &[(&str, gimp_engine::Value)], a, b| {
            with_options(&specs, set, |env| match select_cmd(&drag(&mut ShapeSelectTool::rect(), env, a, b, Mods::default())).1 {
                SelectionShape::Rect(r) => r,
                other => panic!("{other:?}"),
            })
        };
        // 20 x 5 is wider than 2:1, so the height grows to 10; 5 x 20 is taller, so the width grows to 40.
        assert_eq!(rect_of(&set, (10.0, 10.0), (30.0, 15.0)), Rect::new(10, 10, 20, 10));
        assert_eq!(rect_of(&set, (10.0, 10.0), (15.0, 30.0)), Rect::new(10, 10, 40, 20));
        // Up and to the left, the growth goes up and to the left too.
        assert_eq!(rect_of(&set, (50.0, 50.0), (40.0, 48.0)), Rect::new(40, 45, 10, 5));
        // Around the centre the sides grow symmetrically.
        let centred = [set[0].clone(), set[1].clone(), set[2].clone(), ("fixed-center", Bool(true))];
        assert_eq!(rect_of(&centred, (50.0, 50.0), (60.0, 52.0)), Rect::new(40, 45, 20, 10));
        // The rule is off unless it is active.
        let off = [("fixed-rule", Str("aspect".into())), ("aspect-numerator", Float(2.0))];
        assert_eq!(rect_of(&off, (10.0, 10.0), (30.0, 15.0)), Rect::new(10, 10, 20, 5));
    }

    /// `gimp_tool_rectangle_apply_fixed_width` / `_height`: the fixed extent is centred on the press, the other follows
    /// the pointer.
    #[test]
    fn a_fixed_width_or_height_is_centred_on_the_press() {
        use gimp_engine::Value::{Bool, Float, String as Str};
        let specs = rect_select_info().options;
        let rect_of = |rule: &str, a, b| {
            let set = [("fixed-rule-active", Bool(true)), ("fixed-rule", Str(rule.into())), ("fixed-width", Float(40.0)), ("fixed-height", Float(20.0))];
            with_options(&specs, &set, |env| match select_cmd(&drag(&mut ShapeSelectTool::rect(), env, a, b, Mods::default())).1 {
                SelectionShape::Rect(r) => r,
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(rect_of("width", (50.0, 50.0), (70.0, 80.0)), Rect::new(30, 50, 40, 30));
        assert_eq!(rect_of("height", (50.0, 50.0), (70.0, 80.0)), Rect::new(50, 40, 20, 20));
        // The same when dragging the other way: the width stays centred on the press.
        assert_eq!(rect_of("width", (50.0, 50.0), (20.0, 30.0)), Rect::new(30, 30, 40, 20));
    }

    /// Fixed size: the rectangle has the size and follows the pointer (GIMP switches to moving at once), so a click
    /// places it instead of clearing the selection.
    #[test]
    fn a_fixed_size_follows_the_pointer_and_a_click_places_it() {
        use gimp_engine::Value::{Bool, Float, String as Str};
        let specs = ellipse_select_info().options;
        let set = [("fixed-rule-active", Bool(true)), ("fixed-rule", Str("size".into())), ("fixed-width", Float(30.0)), ("fixed-height", Float(20.0))];
        with_options(&specs, &set, |env| {
            let mut t = ShapeSelectTool::ellipse();
            t.pointer(&ev(PointerPhase::Down, (50.0, 50.0), Mods::default(), None), env);
            let moved = t.pointer(&ev(PointerPhase::Move, (70.0, 80.0), Mods::default(), None), env);
            assert_eq!(
                moved.overlay.expect("a band"),
                Overlay::single(OverlayStyle::Rubber, OverlayShape::Ellipse { from: (55.0, 70.0), to: (85.0, 90.0) })
            );
            let out = t.pointer(&ev(PointerPhase::Up, (70.0, 80.0), Mods::default(), Some(ReleaseKind::Normal)), env);
            assert_eq!(select_cmd(&out).1, SelectionShape::Ellipse { rect: Rect::new(55, 70, 30, 20), antialias: true });
            let out = drag(&mut ShapeSelectTool::ellipse(), env, (50.0, 50.0), (50.0, 50.0), Mods::default());
            assert_eq!(select_cmd(&out).1, SelectionShape::Ellipse { rect: Rect::new(35, 40, 30, 20), antialias: true });
        });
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

    /// `gimp_pickable_auto_shrink`: the background is told from two equal neighbouring corners, or from transparency.
    #[test]
    fn auto_shrink_trims_to_the_content() {
        let (w, h) = (8, 6);
        let buffer = |bg: [u8; 4]| {
            let mut data = bg.repeat((w * h) as usize);
            for (x, y) in [(2, 1), (4, 3)] {
                data[(y * w + x) as usize * 4..][..4].copy_from_slice(&[9, 9, 9, 255]);
            }
            data
        };
        for bg in [[0, 0, 0, 0], [255, 255, 255, 255]] {
            assert_eq!(auto_shrink(&buffer(bg), w, h, Rect::new(0, 0, 8, 6)), Some(Rect::new(2, 1, 3, 3)));
        }
        assert_eq!(auto_shrink(&buffer([0; 4]), w, h, Rect::new(2, 1, 3, 3)), None);
        assert_eq!(auto_shrink(&[0; 8 * 6 * 4], w, h, Rect::new(0, 0, 8, 6)), None);
    }
}
