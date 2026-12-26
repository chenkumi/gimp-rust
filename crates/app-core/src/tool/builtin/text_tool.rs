//! Text: click on the canvas to put a text frame there; the first typed character makes the text layer.
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimptexttool.c` (a click outside the active text layer starts a new
//! text at that point; a click on the active text layer keeps editing it) and the defaults of `gimptext.c` / `gimptextoptions.c`
//! (size 24 px, antialias on, left justified, no extra spacing). The colour is the foreground colour.
//!
//! A click on another text layer picks it (`gimp_image_pick_text_layer`); changing the foreground colour while a text layer
//! is active recolours it.
//!
//! Dragging a rectangle instead of clicking makes a fixed text box (`gimp_text_tool_button_release`: a click, or a rectangle
//! under `MIN_DRAG_SIZE` = 3 screen pixels, is a dynamic box); the text wraps at its width. The Outline options are
//! `outline`, `outline-width`, `outline-direction`, `outline-join-style`, `outline-foreground` (as `outline-color`), `outline-miter-limit`, `outline-antialias`, `outline-cap-style`, `outline-dash-preset` (GIMP's dash presets; no custom pattern) and `outline-dash-offset` of `gimptextoptions.c`.
//!
//! A click (or a dragged box) on empty canvas only leaves a pending, empty frame (`gimp_text_tool_button_press`: `connect (NULL)`
//! and `editor_start`); the layer is made when the first character is typed (`gimp_text_tool_create_layer`), so a stray click
//! makes no layer and the next click just moves the frame. Escape drops it. The pending frame is the tool's overlay (a caret,
//! and the box when it is fixed), which the front end reads to send typed characters here.
//!
//! The active text layer's box has the handles of `GimpToolRectangle` (`gimp_tool_rectangle_calc_function`): four corners and four
//! edges resize it (the box becomes fixed, `gimp_text_tool_rectangle_change_complete`: `box-mode` fixed with the new width and
//! height, the layer moved to the new top-left corner, one undo step "Reshape Text Layer"), the centre moves it ("Move Text
//! Layer"; `gimptexttool.c` also moves with Alt held inside the box). Not aligned: no snapping, no fixed-aspect / from-centre
//! modifiers; the handles are squares just outside the box, an edge's handles are left out when that side is under three handles
//! long and the centre one when the box is under four; the box is rounded to whole pixels.
//!
//! Not aligned: no on-canvas editor with a selection, markup and style box (markup in a file is drawn, but cannot be
//! edited here); the text is typed on the canvas (keys go to the active text layer, see `Session::text_key`) or in the
//! tool panel; picking a layer does not load its font and size into the
//! tool options; no indentation option, hinting, outline
//! pattern fill or custom dash pattern; no text along a path.

use gimp_engine::command::LayerPatch;
use gimp_engine::{Command, Point, Rgba, TextCap, TextDash, TextJoin, TextJustify, TextOutline, TextOutlineDirection, TextOutlineMode, TextParams, Value};

use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Key, KeyEvent, Mods, Overlay, OverlayShape, OverlayStyle, PointerEvent, PointerPhase, ReleaseKind, Shortcut,
    Tool, ToolEnv, ToolId, ToolInfo, ToolOptions, ToolOutput, ToolTraits,
};

use super::options::text_options;

pub const TEXT: &str = "gimp:text";

/// Shortcut from `gimptexttool.c` (T).
pub fn text_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(TEXT),
        label: "Text".into(),
        group: "Text".into(),
        icon: "text".into(),
        shortcut: Some(Shortcut { key: Key::Char('t'), mods: Mods::default() }),
        options: text_options(),
        traits: ToolTraits::default(),
    }
}

/// The text parameters the tool options describe, for `text` in `font` with `color`.
pub fn params_from(options: &ToolOptions, text: String, font: &str, color: Rgba) -> TextParams {
    let justify = match options.get("justify") {
        Some(Value::String(s)) if s == "right" => TextJustify::Right,
        Some(Value::String(s)) if s == "center" => TextJustify::Center,
        _ => TextJustify::Left,
    };
    let name = |key: &str| match options.get(key) {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    // `outline-dash-pattern`: up to 8 lengths in line widths ("7 2 1 2"), used by the Custom preset.
    let pattern: Vec<f32> = name("outline-dash-pattern").split_whitespace().filter_map(|n| n.parse::<f32>().ok()).filter(|n| n.is_finite() && *n >= 0.0).take(gimp_engine::MAX_CUSTOM_DASH).collect();
    let mut custom_dash = [0.0; gimp_engine::MAX_CUSTOM_DASH];
    custom_dash[..pattern.len()].copy_from_slice(&pattern);
    let outline = TextOutline {
        mode: match name("outline").as_str() {
            "stroke-only" => TextOutlineMode::StrokeOnly,
            "stroke-fill" => TextOutlineMode::StrokeFill,
            _ => TextOutlineMode::None,
        },
        direction: match name("outline-direction").as_str() {
            "inner" => TextOutlineDirection::Inner,
            "centered" => TextOutlineDirection::Centered,
            _ => TextOutlineDirection::Outer,
        },
        join: match name("outline-join-style").as_str() {
            "round" => TextJoin::Round,
            "bevel" => TextJoin::Bevel,
            _ => TextJoin::Miter,
        },
        width: options.float("outline-width").unwrap_or(4.0) as f32,
        color: match options.get("outline-color") {
            Some(Value::Color(c)) => *c,
            _ => gimp_engine::TextOutline::default().color,
        },
        miter_limit: options.float("outline-miter-limit").unwrap_or(2.0) as f32,
        antialias: options.bool("outline-antialias").unwrap_or(true),
        cap: match name("outline-cap-style").as_str() {
            "round" => TextCap::Round,
            "square" => TextCap::Square,
            _ => TextCap::Butt,
        },
        dash: match name("outline-dash-preset").as_str() {
            "long-dash" => TextDash::LongDash,
            "medium-dash" => TextDash::MediumDash,
            "short-dash" => TextDash::ShortDash,
            "sparse-dots" => TextDash::SparseDots,
            "normal-dots" => TextDash::NormalDots,
            "dense-dots" => TextDash::DenseDots,
            "stipples" => TextDash::Stipples,
            "dash-dot" => TextDash::DashDot,
            "dash-dot-dot" => TextDash::DashDotDot,
            "custom" => TextDash::Custom,
            _ => TextDash::Line,
        },
        custom_dash,
        custom_dash_len: pattern.len() as u8,
        dash_offset: options.float("outline-dash-offset").unwrap_or(0.0) as f32,
        ..Default::default()
    };
    let direction = gimp_engine::TextDirection::VERTICAL.iter().find(|d| d.1 == name("base-direction")).map_or_else(Default::default, |d| d.0);
    TextParams {
        outline,
        text,
        direction,
        font: font.to_owned(),
        size: options.float("font-size").unwrap_or(24.0) as f32,
        color,
        antialias: options.bool("antialias").unwrap_or(true),
        justify,
        line_spacing: options.float("line-spacing").unwrap_or(0.0) as f32,
        letter_spacing: options.float("letter-spacing").unwrap_or(0.0) as f32,
        padding: options.float("padding").unwrap_or(0.0) as f32,
        indent: options.float("indent").unwrap_or(0.0) as f32,
        hinting: gimp_engine::TextHinting::ALL.iter().find(|h| h.1 == name("hinting")).map_or_else(Default::default, |h| h.0),
        language: name("language").trim().to_owned(),
        ..Default::default()
    }
}

/// The pending frame: the insertion point (a line one text line high) and, for a dragged-out box, its outline.
fn pending_overlay(at: Point, box_size: Option<(f32, f32)>, options: &ToolOptions) -> Overlay {
    let (x, y) = (at.x as f32, at.y as f32);
    let size = options.float("font-size").unwrap_or(24.0) as f32;
    let vertical = matches!(options.get("base-direction"), Some(Value::String(s)) if s.starts_with("ttb"));
    let end = if vertical { (x + size * 1.2, y) } else { (x, y + size * 1.2) };
    let mut shapes = vec![(OverlayStyle::Guide, OverlayShape::Polyline { points: vec![(x, y), end], closed: false })];
    if let Some((w, h)) = box_size {
        shapes.push((OverlayStyle::Guide, OverlayShape::Polyline { points: vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)], closed: true }));
    }
    Overlay { shapes }
}

/// The handles of a text box: four corners, four edges and the centre that moves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxHandle {
    NW,
    N,
    NE,
    W,
    E,
    SW,
    S,
    SE,
    Center,
}

/// A box as `(x0, y0, x1, y1)` in image coordinates.
pub type BoxRect = (f32, f32, f32, f32);

/// The handles of box `r` as squares of side `s` (image pixels) just outside it: the corners always, the edge handles only when
/// that side is at least three handles long (so they do not touch the corners), the centre when both sides are four.
pub fn handle_rects(r: BoxRect, s: f32) -> Vec<(BoxHandle, BoxRect)> {
    use BoxHandle::*;
    let (w, h, cx, cy) = (r.2 - r.0, r.3 - r.1, (r.0 + r.2) / 2.0, (r.1 + r.3) / 2.0);
    let mut v = vec![(NW, (r.0 - s, r.1 - s, r.0, r.1)), (NE, (r.2, r.1 - s, r.2 + s, r.1)), (SW, (r.0 - s, r.3, r.0, r.3 + s)), (SE, (r.2, r.3, r.2 + s, r.3 + s))];
    if w >= 3.0 * s {
        v.push((N, (cx - s / 2.0, r.1 - s, cx + s / 2.0, r.1)));
        v.push((S, (cx - s / 2.0, r.3, cx + s / 2.0, r.3 + s)));
    }
    if h >= 3.0 * s {
        v.push((W, (r.0 - s, cy - s / 2.0, r.0, cy + s / 2.0)));
        v.push((E, (r.2, cy - s / 2.0, r.2 + s, cy + s / 2.0)));
    }
    if w >= 4.0 * s && h >= 4.0 * s {
        v.push((Center, (cx - s, cy - s, cx + s, cy + s)));
    }
    v
}

/// The handle of box `r` under `p` (handles of side `s`, see `handle_rects`).
pub fn handle_at(r: BoxRect, p: (f32, f32), s: f32) -> Option<BoxHandle> {
    handle_rects(r, s).into_iter().find(|(_, h)| p.0 >= h.0 && p.0 <= h.2 && p.1 >= h.1 && p.1 <= h.3).map(|(k, _)| k)
}

/// The handles' side in image pixels: ten screen pixels.
pub fn handle_size(image_per_screen: f32) -> f32 {
    10.0 * image_per_screen
}

/// The box after `handle` was dragged from `start` to `now`: the sides the handle holds follow the pointer (a side dragged past
/// the opposite one swaps), the centre moves all four; rounded to whole pixels, at least one pixel each way.
fn reshaped(r: BoxRect, handle: BoxHandle, start: (f32, f32), now: (f32, f32)) -> BoxRect {
    use BoxHandle::*;
    let (dx, dy) = (now.0 - start.0, now.1 - start.1);
    let (mut x0, mut y0, mut x1, mut y1) = r;
    let left = matches!(handle, NW | W | SW | Center);
    let right = matches!(handle, NE | E | SE | Center);
    let top = matches!(handle, NW | N | NE | Center);
    let bottom = matches!(handle, SW | S | SE | Center);
    if left {
        x0 += dx;
    }
    if right {
        x1 += dx;
    }
    if top {
        y0 += dy;
    }
    if bottom {
        y1 += dy;
    }
    let (x0, x1) = (x0.min(x1).round(), x0.max(x1).round());
    let (y0, y1) = (y0.min(y1).round(), y0.max(y1).round());
    (x0, y0, x1.max(x0 + 1.0), y1.max(y0 + 1.0))
}

pub struct BoxDrag {
    layer: gimp_engine::LayerId,
    text: TextParams,
    handle: BoxHandle,
    rect: BoxRect,
    start: (f32, f32),
    /// The box the open transaction has last been given.
    shown: BoxRect,
}

impl BoxDrag {
    /// The commands that put the layer in box `r` (absolute, so repeating them is harmless).
    fn commands(&self, doc: gimp_engine::DocId, r: BoxRect) -> Vec<Action> {
        let mut actions = Vec::new();
        if (r.0, r.1) != (self.rect.0, self.rect.1) {
            actions.push(Action::TxExecute(Command::SetLayer { doc, layer: self.layer, patch: LayerPatch { offset: Some(Point { x: r.0 as i32, y: r.1 as i32 }), ..Default::default() } }));
        }
        if (r.2 - r.0, r.3 - r.1) != (self.rect.2 - self.rect.0, self.rect.3 - self.rect.1) {
            let mut text = self.text.clone();
            text.box_size = Some((r.2 - r.0, r.3 - r.1));
            actions.push(Action::TxExecute(Command::SetText { doc, layer: self.layer, text }));
        }
        actions
    }
}

pub struct TextTool {
    info: ToolInfo,
    /// The press: image position and screen position.
    pressed: Option<((f32, f32), (f32, f32))>,
    /// A drag of one of the active box's handles.
    resizing: Option<BoxDrag>,
    /// The empty frame waiting for the first character: where the layer goes, and the box when it was dragged out.
    pending: Option<(Point, Option<(f32, f32)>)>,
}

impl TextTool {
    pub fn new() -> Self {
        Self { info: text_info(), pressed: None, resizing: None, pending: None }
    }
}

impl Default for TextTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for TextTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.pressed = None;
        self.pending = None;
        let actions = self.resizing.take().map(|_| Action::AbortTransaction).into_iter().collect();
        ToolOutput { actions, overlay: Some(Overlay::empty()), ..Default::default() }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                // A handle of the active text layer's box, or Alt held inside the box (moves it).
                let grab = handle_size(env.image_per_screen);
                self.resizing = env.layers.iter().filter(|l| l.active).find_map(|l| {
                    let text = l.text.as_ref()?;
                    let rect = (l.offset.x as f32, l.offset.y as f32, (l.offset.x + l.size.w as i32) as f32, (l.offset.y + l.size.h as i32) as f32);
                    let inside = e.pos.0 >= rect.0 && e.pos.0 < rect.2 && e.pos.1 >= rect.1 && e.pos.1 < rect.3;
                    let handle = handle_at(rect, e.pos, grab).or((e.mods.alt && inside).then_some(BoxHandle::Center))?;
                    Some(BoxDrag { layer: l.id, text: (**text).clone(), handle, rect, start: e.pos, shown: rect })
                });
                // The box follows the pointer while it is dragged: one transaction, one undo step.
                if let Some(d) = &self.resizing {
                    let label = if d.handle == BoxHandle::Center { "Move Text Layer" } else { "Reshape Text Layer" };
                    return ToolOutput::action(Action::BeginTransaction { label: label.into() });
                }
                // A press inside the dragged-out pending box keeps it (only outside or Escape drops it).
                let in_pending = self.pending.is_some_and(|(at, b)| {
                    b.is_some_and(|(w, h)| e.pos.0 >= at.x as f32 && e.pos.1 >= at.y as f32 && e.pos.0 < at.x as f32 + w && e.pos.1 < at.y as f32 + h)
                });
                if self.resizing.is_none() && !in_pending {
                    self.pressed = Some((e.pos, e.screen_pos));
                }
            }
            PointerPhase::Move if self.resizing.is_some() => {
                let d = self.resizing.as_mut().expect("checked");
                let r = reshaped(d.rect, d.handle, d.start, e.pos);
                if r == d.shown {
                    return ToolOutput::none();
                }
                d.shown = r;
                // The pixels follow through the open transaction's preview; the document's layer bounds (what the front end
                // draws the frame from) only change at the commit, so the new box is also the overlay.
                let overlay = Overlay::single(OverlayStyle::Rubber, OverlayShape::Rect { from: (r.0, r.1), to: (r.2, r.3) });
                return ToolOutput { actions: d.commands(env.doc, r), overlay: Some(overlay), ..Default::default() };
            }
            // Dragging out a new box shows it as it grows (like the selection tools' rubber band); a press inside the active text
            // layer selects text instead.
            PointerPhase::Move if self.pressed.is_some() => {
                let (at, press_screen) = self.pressed.expect("checked");
                let inside = env.layers.iter().any(|l| {
                    l.active && l.text.is_some() && at.0 >= l.offset.x as f32 && at.1 >= l.offset.y as f32 && at.0 < (l.offset.x + l.size.w as i32) as f32 && at.1 < (l.offset.y + l.size.h as i32) as f32
                });
                let moved = (e.screen_pos.0 - press_screen.0).abs().max((e.screen_pos.1 - press_screen.1).abs());
                if inside || moved < 3.0 {
                    return ToolOutput::none();
                }
                let (x0, y0, x1, y1) = (at.0.min(e.pos.0), at.1.min(e.pos.1), at.0.max(e.pos.0), at.1.max(e.pos.1));
                return ToolOutput { overlay: Some(Overlay::single(OverlayStyle::Rubber, OverlayShape::Rect { from: (x0, y0), to: (x1, y1) })), ..Default::default() };
            }
            PointerPhase::Up if self.resizing.is_some() => {
                let d = self.resizing.take().expect("checked");
                if e.release == Some(ReleaseKind::Cancel) {
                    return ToolOutput { actions: vec![Action::AbortTransaction], overlay: Some(Overlay::empty()), ..Default::default() };
                }
                let r = reshaped(d.rect, d.handle, d.start, e.pos);
                let mut actions = if r == d.shown { Vec::new() } else { d.commands(env.doc, r) };
                // Nothing changed at all: no undo step.
                actions.push(if r == d.rect { Action::AbortTransaction } else { Action::CommitTransaction });
                return ToolOutput { actions, overlay: Some(Overlay::empty()), ..Default::default() };
            }
            PointerPhase::Up => {
                let Some((at, press_screen)) = self.pressed.take() else { return ToolOutput::none() };
                if e.release == Some(ReleaseKind::Cancel) {
                    return ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() };
                }
                // A rectangle dragged out (at least `MIN_DRAG_SIZE` = 3 screen pixels each way) is a fixed box.
                let dragged = e.release == Some(ReleaseKind::Normal)
                    && (e.screen_pos.0 - press_screen.0).abs() >= 3.0
                    && (e.screen_pos.1 - press_screen.1).abs() >= 3.0
                    && (e.pos.0 - at.0).abs() >= 1.0
                    && (e.pos.1 - at.1).abs() >= 1.0;
                let corner = if dragged { (at.0.min(e.pos.0), at.1.min(e.pos.1)) } else { at };
                let box_size = dragged.then(|| ((e.pos.0 - at.0).abs(), (e.pos.1 - at.1).abs()));
                let at = Point { x: corner.0.floor() as i32, y: corner.1.floor() as i32 };
                // A click on the active text layer keeps editing it.
                let inside = env.layers.iter().any(|l| {
                    l.active && l.text.is_some() && at.x >= l.offset.x && at.y >= l.offset.y && at.x < l.offset.x + l.size.w as i32 && at.y < l.offset.y + l.size.h as i32
                });
                if inside {
                    self.pending = None;
                    return ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() };
                }
                // A click on another text layer picks it (`gimp_image_pick_text_layer`: the topmost visible text layer whose
                // bounds hold the point).
                let hit = env.layers.iter().find(|l| {
                    l.visible && l.text.is_some() && at.x >= l.offset.x && at.y >= l.offset.y && at.x < l.offset.x + l.size.w as i32 && at.y < l.offset.y + l.size.h as i32
                });
                if let Some(l) = hit {
                    self.pending = None;
                    return ToolOutput { actions: vec![Action::Execute(Command::SetActiveLayer { doc: env.doc, layer: l.id })], overlay: Some(Overlay::empty()), ..Default::default() };
                }
                self.pending = Some((at, box_size));
                return ToolOutput { overlay: Some(pending_overlay(at, box_size, env.options)), ..Default::default() };
            }
            PointerPhase::Cancel => {
                self.pressed = None;
                self.pending = None;
                let actions = self.resizing.take().map(|_| Action::AbortTransaction).into_iter().collect();
                return ToolOutput { actions, overlay: Some(Overlay::empty()), ..Default::default() };
            }
            PointerPhase::Hover => return ToolOutput { cursor: Some(CursorHint::Crosshair), ..Default::default() },
            PointerPhase::Move => {}
        }
        ToolOutput::none()
    }

    /// `frame x y w h`: leave the empty frame (corner `x, y`; a fixed box when `w` and `h` are not 0) waiting for the first
    /// character, as after a click or a dragged-out box. The session uses it when all the text of a layer was deleted.
    fn command(&mut self, name: &str, env: &ToolEnv) -> ToolOutput {
        let Some(rest) = name.strip_prefix("frame ") else { return ToolOutput::none() };
        let n: Vec<f32> = rest.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        let [x, y, w, h] = n[..] else { return ToolOutput::none() };
        let (at, box_size) = (Point { x: x as i32, y: y as i32 }, (w > 0.0 && h > 0.0).then_some((w, h)));
        self.pending = Some((at, box_size));
        ToolOutput { overlay: Some(pending_overlay(at, box_size, env.options)), ..Default::default() }
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        // The pending frame takes the typed characters: the first one makes the layer (Enter alone would make a blank one,
        // which the engine refuses, so it waits for a character).
        if let (true, Some((at, box_size))) = (e.pressed && !e.mods.ctrl && !e.mods.alt, self.pending) {
            match e.key {
                Key::Char(c) if !c.is_control() => {
                    self.pending = None;
                    let text = TextParams { box_size, ..params_from(env.options, c.to_string(), env.font, env.fg) };
                    return ToolOutput { actions: vec![Action::Execute(Command::AddTextLayer { doc: env.doc, text, at })], overlay: Some(Overlay::empty()), consumed: true, ..Default::default() };
                }
                Key::Escape => {
                    self.pending = None;
                    return ToolOutput { overlay: Some(Overlay::empty()), consumed: true, ..Default::default() };
                }
                _ => {}
            }
        }
        if e.pressed && e.key == Key::Escape && self.pressed.take().is_some() {
            return ToolOutput { consumed: true, ..Default::default() };
        }
        ToolOutput::none()
    }
}
