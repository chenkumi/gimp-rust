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
//! The bottom-right corner of the active fixed box can be dragged to resize it (the box handles of `gimptexttool.c`, corner only).
//!
//! Not aligned: no on-canvas editor with a selection, markup and style box (markup in a file is drawn, but cannot be
//! edited here); the text is typed on the canvas (keys go to the active text layer, see `Session::text_key`) or in the
//! tool panel; picking a layer does not load its font and size into the
//! tool options; no indentation option, hinting, outline
//! pattern fill or custom dash pattern; no text along a path.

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
    TextParams {
        outline,
        text,
        font: font.to_owned(),
        size: options.float("font-size").unwrap_or(24.0) as f32,
        color,
        antialias: options.bool("antialias").unwrap_or(true),
        justify,
        line_spacing: options.float("line-spacing").unwrap_or(0.0) as f32,
        letter_spacing: options.float("letter-spacing").unwrap_or(0.0) as f32,
        ..Default::default()
    }
}

/// The pending frame: the insertion point (a line one text line high) and, for a dragged-out box, its outline.
fn pending_overlay(at: Point, box_size: Option<(f32, f32)>, options: &ToolOptions) -> Overlay {
    let (x, y) = (at.x as f32, at.y as f32);
    let size = options.float("font-size").unwrap_or(24.0) as f32;
    let mut shapes = vec![(OverlayStyle::Guide, OverlayShape::Polyline { points: vec![(x, y), (x, y + size * 1.2)], closed: false })];
    if let Some((w, h)) = box_size {
        shapes.push((OverlayStyle::Guide, OverlayShape::Polyline { points: vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)], closed: true }));
    }
    Overlay { shapes }
}

pub struct TextTool {
    info: ToolInfo,
    /// The press: image position and screen position.
    pressed: Option<((f32, f32), (f32, f32))>,
    /// A drag of the bottom-right corner of the active fixed box: the layer, its text, its top-left corner.
    resizing: Option<(gimp_engine::LayerId, TextParams, (f32, f32))>,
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
        self.resizing = None;
        self.pending = None;
        ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() }
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => {
                // The bottom-right corner of the active fixed box is a handle (the box of an existing layer is resized with it).
                let grab = 8.0 * env.image_per_screen;
                self.resizing = env.layers.iter().filter(|l| l.active).find_map(|l| {
                    let text = l.text.as_ref().filter(|t| t.box_size.is_some())?;
                    let corner = ((l.offset.x + l.size.w as i32) as f32, (l.offset.y + l.size.h as i32) as f32);
                    ((e.pos.0 - corner.0).abs() <= grab && (e.pos.1 - corner.1).abs() <= grab).then(|| (l.id, (**text).clone(), (l.offset.x as f32, l.offset.y as f32)))
                });
                if self.resizing.is_none() {
                    self.pressed = Some((e.pos, e.screen_pos));
                }
            }
            PointerPhase::Move if self.resizing.is_some() => {
                let (_, _, origin) = self.resizing.as_ref().expect("checked");
                return ToolOutput { overlay: Some(Overlay::single(OverlayStyle::Rubber, OverlayShape::Rect { from: *origin, to: e.pos })), ..Default::default() };
            }
            PointerPhase::Up if self.resizing.is_some() => {
                let (layer, mut text, origin) = self.resizing.take().expect("checked");
                let out = ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() };
                if e.release == Some(ReleaseKind::Cancel) {
                    return out;
                }
                text.box_size = Some(((e.pos.0 - origin.0).max(1.0).round(), (e.pos.1 - origin.1).max(1.0).round()));
                return ToolOutput { actions: vec![Action::Execute(Command::SetText { doc: env.doc, layer, text })], ..out };
            }
            PointerPhase::Up => {
                let Some((at, press_screen)) = self.pressed.take() else { return ToolOutput::none() };
                if e.release == Some(ReleaseKind::Cancel) {
                    return ToolOutput::none();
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
                self.resizing = None;
                self.pending = None;
                return ToolOutput { overlay: Some(Overlay::empty()), ..Default::default() };
            }
            PointerPhase::Hover => return ToolOutput { cursor: Some(CursorHint::Crosshair), ..Default::default() },
            PointerPhase::Move => {}
        }
        ToolOutput::none()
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
