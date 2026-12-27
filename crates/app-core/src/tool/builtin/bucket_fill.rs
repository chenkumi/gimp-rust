//! Bucket fill: click to fill the area of similar colour (or the whole selection).
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimpbucketfilltool.c` `gimp_bucket_fill_tool_button_press` /
//! `_motion` / `_release` (the area under the press shows at once, dragging adds further areas, the release applies them
//! as one undo step, a cancelled button fills nothing) and `gimp_bucket_fill_tool_modifier_key` (Alt swaps FG / BG, Shift
//! swaps "similar colors" / "selection", Ctrl picks a colour from the composite, into the background colour when the fill
//! mode is BG); defaults from `gimpbucketfilloptions.c`.
//!
//! Line art fill is a third affected area, as in GIMP (`gimp-engine-mem/src/lineart.rs`).
//!
//! Modifiers are followed while dragging (from the next pointer motion). Line art has its own feather switch and radius.
//!
//! Not aligned: GIMP offers feathering only for line art fill; here it is also available for similar colours, as in
//! the selection tools.

use gimp_engine::command::LineArt;
use gimp_engine::{Command, Point, Value};

use super::options::{bucket_fill_options, wand_options};
use crate::tool::{
    Action, ControlAction, ControlReason, Key, KeyEvent, Mods, PointerEvent, PointerPhase, ReleaseKind, Shortcut, Tool,
    ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const BUCKET_FILL: &str = "gimp:bucket-fill";

/// Shortcut from `gimpbucketfilltool.c` (Shift+B).
pub fn bucket_fill_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(BUCKET_FILL),
        label: "Bucket Fill".into(),
        group: "Paint".into(),
        icon: "bucket-fill".into(),
        shortcut: Some(Shortcut { key: Key::Char('b'), mods: Mods { shift: true, ..Default::default() } }),
        options: bucket_fill_options(),
        traits: ToolTraits::default(),
    }
}

/// The button held down.
enum Press {
    /// Ctrl: picking the colour under the pointer.
    Pick,
    /// Filling from these pixels (none when the whole selection is filled).
    Fill { seeds: Vec<Point>, mods: Mods },
}

pub struct BucketFillTool {
    info: ToolInfo,
    press: Option<Press>,
}

impl BucketFillTool {
    pub fn new() -> Self {
        Self { info: bucket_fill_info(), press: None }
    }

    /// The fill from `seeds` (none = the selection).
    fn fill_command(&self, seeds: &[Point], mods: Mods, env: &ToolEnv) -> Option<Command> {
        let layer = env.active_layer?;
        let is = |name: &str, value: &str| matches!(env.options.get(name), Some(Value::String(s)) if s == value);
        // Shift 在「相似顏色」與「選取範圍」之間切換;填整個選取範圍時沒有種子點。
        let seeds: &[Point] = if is("fill-area", "selection") == mods.shift { seeds } else { &[] };
        let color = if is("fill-mode", "bg") != mods.alt { env.bg } else { env.fg };
        let pattern = if is("fill-mode", "pattern") { env.pattern.cloned() } else { None };
        let (at, also) = (seeds.first().copied(), seeds.get(1..).unwrap_or_default().to_vec());
        let opacity = (env.options.float("opacity").unwrap_or(100.0) / 100.0) as f32;
        let mut options = wand_options(env.options, true);
        if is("fill-area", "line-art") {
            options.feather_radius = match env.options.bool("line-art-feather") {
                Some(true) => env.options.float("line-art-feather-radius").map_or(10.0, |r| r as f32),
                _ => Default::default(),
            };
            let d = LineArt::default();
            let pixels = |name: &str, fallback: u32| env.options.float(name).map_or(fallback, |v| v as u32);
            // `line-art-source`: the sibling above or below the active layer, the active layer, or the composite.
            options.sample_merged = !is("line-art-source", "active-layer") && !is("line-art-source", "lower-layer") && !is("line-art-source", "upper-layer");
            let lower = is("line-art-source", "lower-layer");
            let source = if lower || is("line-art-source", "upper-layer") {
                // Rows run top to bottom; without a neighbour there is nothing to detect lines in.
                let at = env.layers.iter().position(|l| l.id == layer)?;
                let parent = env.layers[at].parent;
                let sibling = |l: &&crate::LayerRow| l.parent == parent;
                let found = if lower { env.layers[at + 1..].iter().find(sibling) } else { env.layers[..at].iter().rev().find(sibling) };
                Some(found?.id)
            } else {
                None
            };
            options.line_art = Some(LineArt {
                threshold: env.options.float("line-art-threshold").map_or(d.threshold, |v| v as f32),
                closure: env.options.bool("line-art-closure").unwrap_or(d.closure),
                max_gap: pixels("line-art-max-gap", d.max_gap),
                max_grow: pixels("line-art-max-grow", d.max_grow),
                fill_as_line_art: env.options.bool("fill-color-as-line-art").unwrap_or(false)
                    .then(|| (env.options.float("fill-color-as-line-art-threshold").unwrap_or(15.0) / 255.0) as f32),
                source,
            });
        }
        let mode = super::options::paint_mode(env.options);
        let border = (options.line_art.is_some() && env.options.bool("line-art-stroke-border") == Some(true))
            .then(|| {
                // The pencil's dab is hard edged.
                let hard = !is("line-art-stroke-tool", "paintbrush");
                Box::new(gimp_engine::command::BrushSettings { hard, ..super::paint::stroke_brush(&env.pencil.cloned().unwrap_or_default(), color) })
            });
        Some(match pattern {
            Some(pattern) => Command::PatternFill { doc: env.doc, layer, at, also, pattern, opacity, options, mode, border },
            None => Command::BucketFill { doc: env.doc, layer, at, also, color, opacity, options, mode, border },
        })
    }

    fn preview(command: Option<Command>) -> Action {
        // The label becomes the undo step's name.
        let label = if matches!(command, Some(Command::PatternFill { .. })) { "Fill with Pattern" } else { "Bucket Fill" };
        Action::PreviewCommand { label: label.into(), command }
    }

    fn pick(at: Point, env: &ToolEnv) -> ToolOutput {
        let Some(color) = env.query.sample_pixel((at.x, at.y), true, 0) else { return ToolOutput::none() };
        let background = matches!(env.options.get("fill-mode"), Some(Value::String(s)) if s == "bg");
        ToolOutput::action(if background { Action::SetBackground(color) } else { Action::SetForeground(color) })
    }

    /// Takes the preview down.
    fn drop_press(&mut self) -> ToolOutput {
        match self.press.take() {
            Some(Press::Fill { .. }) => ToolOutput::action(Self::preview(None)),
            _ => ToolOutput::none(),
        }
    }
}

impl Default for BucketFillTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for BucketFillTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.drop_press()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        let pixel = Point { x: e.pos.0.floor() as i32, y: e.pos.1.floor() as i32 };
        match e.phase {
            PointerPhase::Down => {
                if e.mods.ctrl {
                    self.press = Some(Press::Pick);
                    return Self::pick(pixel, env);
                }
                let seeds = vec![pixel];
                let Some(command) = self.fill_command(&seeds, e.mods, env) else {
                    return ToolOutput::action(Action::Message("No active layer".into()));
                };
                self.press = Some(Press::Fill { seeds, mods: e.mods });
                return ToolOutput::action(Self::preview(Some(command)));
            }
            PointerPhase::Move => match &mut self.press {
                Some(Press::Pick) => return Self::pick(pixel, env),
                // 拖曳中按下或放開修飾鍵立即反映在預覽上(`gimp_bucket_fill_tool_modifier_key`)。
                Some(Press::Fill { seeds, mods }) if seeds.last() != Some(&pixel) || (mods.alt, mods.shift) != (e.mods.alt, e.mods.shift) => {
                    if seeds.last() != Some(&pixel) {
                        seeds.push(pixel);
                    }
                    *mods = e.mods;
                    let (seeds, mods) = (seeds.clone(), *mods);
                    return ToolOutput::action(Self::preview(self.fill_command(&seeds, mods, env)));
                }
                _ => {}
            },
            PointerPhase::Up => {
                if e.release == Some(ReleaseKind::Cancel) {
                    return self.drop_press();
                }
                if let Some(Press::Fill { .. }) = self.press.take() {
                    return ToolOutput::action(Action::CommitPreview);
                }
            }
            PointerPhase::Cancel => return self.drop_press(),
            PointerPhase::Hover => {}
        }
        ToolOutput::none()
    }

    fn key(&mut self, e: &KeyEvent, _: &ToolEnv) -> ToolOutput {
        if e.pressed && e.key == Key::Escape && self.press.is_some() {
            return ToolOutput { consumed: true, ..self.drop_press() };
        }
        ToolOutput::none()
    }
}
