//! Paths tool: click to add anchors to a path, drag to pull out their handles.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimppathtool.c` (shortcut B, Enter = `gimp_path_tool_to_selection_extended`),
//! `app/display/gimptoolpath.c` (`gimp_tool_path_button_press` and `gimp_tool_path_key_press`, Design mode:
//! `VECTORS_CREATE_PATH`, `CREATE_STROKE`, `ADD_ANCHOR`, `MOVE_ANCHOR`, `MOVE_HANDLE`, `CONNECT_STROKES`).
//!
//! Aligned (Design mode, the default):
//! - A click on empty canvas adds an anchor to the end of the selected anchor's open stroke, or starts a new
//!   component; dragging while adding pulls the new anchor's two handles out symmetrically.
//! - A press on an anchor selects it and drags it with its handles; a press on a handle of the selected anchor moves
//!   that handle alone, with Shift both move symmetrically (`restriction SYMMETRIC`, the toggle modifier).
//! - A click on the first anchor of an open component while its last anchor is selected closes it
//!   (`VECTORS_CONNECT_STROKES`, auto-connect on).
//! - Backspace / Delete remove the selected anchor, arrows move it (1, Shift 10, Ctrl 50 screen pixels), Enter makes a
//!   selection from the path (Shift add, Ctrl subtract, both intersect), Esc deselects.
//! - Handles show for the selected anchor only; the grab radius is half the 13 px circle handle.
//!
//! Not aligned: no Edit mode (insert anchors on a segment, delete a segment, make a corner) and no Move mode, no
//! dragging a curve segment, no selecting several anchors, no picking another path on the canvas (use the Paths panel),
//! no "polygonal" option, and every edit is one undo step when the button is released (GIMP records the same).

use gimp_engine::command::SelectionShape;
use gimp_engine::{Command, PathNode, PathStroke};

use super::select::op_from_mods;
use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, Dir, HandleKind, Key, KeyEvent, Mods, Overlay, OverlayShape,
    OverlayStyle, PointerEvent, PointerPhase, Shortcut, Tool, ToolEnv, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const PATH: &str = "gimp:path";

/// `GIMP_CANVAS_HANDLE_SIZE_CIRCLE` (13) / 2 screen pixels.
const GRAB: f32 = 6.5;

pub fn path_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(PATH),
        label: "Paths".into(),
        group: "Path".into(),
        icon: "path".into(),
        shortcut: Some(Shortcut { key: Key::Char('b'), mods: Mods::default() }),
        options: Vec::new(),
        traits: ToolTraits::default(),
    }
}

type P = (f32, f32);

fn dist(a: P, b: P) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn add(a: P, d: P) -> P {
    (a.0 + d.0, a.1 + d.1)
}

/// The point mirrored through `center`.
fn mirror(center: P, p: P) -> P {
    (2.0 * center.0 - p.0, 2.0 * center.1 - p.1)
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    /// The anchor and its handles follow the pointer; `last` is where the pointer was.
    Anchor { last: P },
    /// One handle (`out` or in); `symmetric` moves the other one opposite.
    Handle { out: bool, symmetric: bool },
    /// A just added anchor: its handles are pulled out symmetrically.
    New,
}

#[derive(Default)]
pub struct PathTool {
    strokes: Vec<PathStroke>,
    /// The selected anchor: component and index.
    sel: Option<(usize, usize)>,
    drag: Option<Drag>,
    changed: bool,
    shown: Option<Overlay>,
}

impl PathTool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the document's path when nothing of ours is in flight.
    fn sync(&mut self, env: &ToolEnv) {
        if self.drag.is_some() || env.in_flight > 0 {
            return;
        }
        self.strokes = env.path.map(|p| p.strokes.clone()).unwrap_or_default();
        if self.sel.is_some_and(|(s, n)| self.strokes.get(s).is_none_or(|st| n >= st.nodes.len())) {
            self.sel = None;
        }
    }

    fn overlay(&self) -> Overlay {
        let mut shapes = Vec::new();
        for (s, stroke) in self.strokes.iter().enumerate() {
            let line = stroke.flatten();
            if line.len() > 1 {
                shapes.push((OverlayStyle::Guide, OverlayShape::Polyline { points: line, closed: stroke.closed }));
            }
            for (n, node) in stroke.nodes.iter().enumerate() {
                shapes.push((OverlayStyle::Handle, OverlayShape::Handle { at: node.pos, kind: HandleKind::Square }));
                if self.sel == Some((s, n)) {
                    for h in [node.handle_in, node.handle_out].into_iter().filter(|&h| h != node.pos) {
                        shapes.push((OverlayStyle::Guide, OverlayShape::Polyline { points: vec![node.pos, h], closed: false }));
                        shapes.push((OverlayStyle::Handle, OverlayShape::Handle { at: h, kind: HandleKind::Circle }));
                    }
                }
            }
        }
        Overlay { shapes }
    }

    fn show(&mut self) -> ToolOutput {
        let o = self.overlay();
        self.shown = Some(o.clone());
        ToolOutput { overlay: Some(o), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    fn commit(&mut self, env: &ToolEnv) -> ToolOutput {
        self.changed = false;
        let mut out = self.show();
        out.actions = vec![Action::Execute(Command::EditPath { doc: env.doc, strokes: self.strokes.clone() })];
        out
    }

    /// The anchor under `pos` and, for the selected anchor, its handles: `(component, anchor, Some(out))` for a handle.
    fn hit(&self, pos: P, env: &ToolEnv) -> Option<(usize, usize, Option<bool>)> {
        let r = GRAB * env.image_per_screen;
        if let Some((s, n)) = self.sel {
            let node = self.strokes[s].nodes[n];
            for (out, h) in [(false, node.handle_in), (true, node.handle_out)] {
                if h != node.pos && dist(h, pos) < r {
                    return Some((s, n, Some(out)));
                }
            }
        }
        self.strokes
            .iter()
            .enumerate()
            .flat_map(|(s, st)| st.nodes.iter().enumerate().map(move |(n, node)| (s, n, dist(node.pos, pos))))
            .filter(|&(_, _, d)| d < r)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(s, n, _)| (s, n, None))
    }

    fn node_mut(&mut self) -> Option<&mut PathNode> {
        let (s, n) = self.sel?;
        self.strokes.get_mut(s)?.nodes.get_mut(n)
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        self.sync(env);
        self.changed = false;
        match self.hit(e.pos, env) {
            Some((s, n, Some(out))) => {
                self.sel = Some((s, n));
                self.drag = Some(Drag::Handle { out, symmetric: e.mods.shift });
            }
            Some((s, n, None)) => {
                // The first anchor of an open component, with the last one selected: close it.
                let stroke = &self.strokes[s];
                if n == 0 && !stroke.closed && stroke.nodes.len() >= 3 && self.sel == Some((s, stroke.nodes.len() - 1)) && !e.mods.shift {
                    self.strokes[s].closed = true;
                    self.sel = Some((s, 0));
                    return self.commit(env);
                }
                self.sel = Some((s, n));
                self.drag = Some(Drag::Anchor { last: e.pos });
            }
            None => {
                let node = PathNode::corner(e.pos);
                let extend = self.sel.filter(|&(s, n)| {
                    let st = &self.strokes[s];
                    !st.closed && (n + 1 == st.nodes.len() || (n == 0 && st.nodes.len() > 1))
                });
                self.sel = Some(match extend {
                    Some((s, 0)) if self.strokes[s].nodes.len() > 1 => {
                        self.strokes[s].nodes.insert(0, node);
                        (s, 0)
                    }
                    Some((s, _)) => {
                        self.strokes[s].nodes.push(node);
                        (s, self.strokes[s].nodes.len() - 1)
                    }
                    None => {
                        self.strokes.push(PathStroke { nodes: vec![node], closed: false });
                        (self.strokes.len() - 1, 0)
                    }
                });
                self.drag = Some(Drag::New);
                self.changed = true;
            }
        }
        self.show()
    }

    fn moved(&mut self, e: &PointerEvent) -> ToolOutput {
        let Some(drag) = self.drag else { return ToolOutput::none() };
        let pos = e.pos;
        let Some(node) = self.node_mut() else { return ToolOutput::none() };
        match drag {
            Drag::Anchor { last } => {
                let d = (pos.0 - last.0, pos.1 - last.1);
                (node.pos, node.handle_in, node.handle_out) = (add(node.pos, d), add(node.handle_in, d), add(node.handle_out, d));
                self.drag = Some(Drag::Anchor { last: pos });
            }
            Drag::Handle { out, symmetric } => {
                let center = node.pos;
                let (this, other) = if out { (&mut node.handle_out, &mut node.handle_in) } else { (&mut node.handle_in, &mut node.handle_out) };
                *this = pos;
                if symmetric {
                    *other = mirror(center, pos);
                }
            }
            Drag::New => {
                node.handle_out = pos;
                node.handle_in = mirror(node.pos, pos);
            }
        }
        self.changed = true;
        self.show()
    }

    fn remove_selected(&mut self) -> bool {
        let Some((s, n)) = self.sel.take() else { return false };
        self.strokes[s].nodes.remove(n);
        if self.strokes[s].nodes.is_empty() {
            self.strokes.remove(s);
        } else {
            self.strokes[s].closed &= self.strokes[s].nodes.len() >= 2;
        }
        true
    }
}

impl Tool for PathTool {
    fn info(&self) -> &ToolInfo {
        static INFO: std::sync::OnceLock<ToolInfo> = std::sync::OnceLock::new();
        INFO.get_or_init(path_info)
    }

    fn activate(&mut self, env: &ToolEnv) -> ToolOutput {
        self.sync(env);
        self.show()
    }

    fn control(&mut self, _action: ControlAction, reason: ControlReason, _env: &ToolEnv) -> ToolOutput {
        self.drag = None;
        self.changed = false;
        if matches!(reason, ControlReason::ToolChanged | ControlReason::ToolHandoff | ControlReason::DocumentClosed) {
            *self = Self::default();
            return ToolOutput::none().with_overlay(Overlay::empty());
        }
        ToolOutput::none()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match e.phase {
            PointerPhase::Down => self.press(e, env),
            PointerPhase::Move => self.moved(e),
            PointerPhase::Up => {
                let was_dragging = self.drag.take().is_some();
                if was_dragging && self.changed {
                    self.commit(env)
                } else {
                    self.show()
                }
            }
            PointerPhase::Cancel => {
                self.drag = None;
                self.changed = false;
                self.sync(env);
                self.show()
            }
            PointerPhase::Hover => ToolOutput::none(),
        }
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed {
            return ToolOutput::none();
        }
        self.sync(env);
        match e.key {
            Key::Enter => match env.path {
                Some(p) if !p.strokes.is_empty() => ToolOutput::action(Action::Execute(Command::Select {
                    doc: env.doc,
                    op: op_from_mods(e.mods),
                    shape: SelectionShape::FromPath(p.id),
                }))
                .consumed(),
                _ => ToolOutput::none(),
            },
            Key::Backspace | Key::Delete if self.remove_selected() => self.commit(env).consumed(),
            Key::Arrow(dir) if self.sel.is_some() => {
                let pixels = if e.mods.ctrl { 50.0 } else if e.mods.shift { 10.0 } else { 1.0 } * env.image_per_screen;
                let d = match dir {
                    Dir::Left => (-pixels, 0.0),
                    Dir::Right => (pixels, 0.0),
                    Dir::Up => (0.0, -pixels),
                    Dir::Down => (0.0, pixels),
                };
                if let Some(node) = self.node_mut() {
                    (node.pos, node.handle_in, node.handle_out) = (add(node.pos, d), add(node.handle_in, d), add(node.handle_out, d));
                }
                self.commit(env).consumed()
            }
            Key::Escape if self.sel.is_some() => {
                self.sel = None;
                self.show().consumed()
            }
            _ => ToolOutput::none(),
        }
    }

    fn refresh(&mut self, env: &ToolEnv) -> ToolOutput {
        self.sync(env);
        let now = self.overlay();
        if self.shown.as_ref() == Some(&now) {
            return ToolOutput::none();
        }
        self.show()
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }
}
