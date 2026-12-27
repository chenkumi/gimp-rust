//! Paths tool: click to add anchors to a path, drag to pull out their handles; Edit and Move modes.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimppathtool.c` (shortcut B, Enter = `gimp_path_tool_to_selection_extended`),
//! `app/display/gimptoolpath.c` (`gimp_tool_path_get_function` for the three edit modes, `gimp_tool_path_button_press`
//! and `gimp_tool_path_key_press`), `app/path/gimpbezierstroke.c` (`gimp_bezier_stroke_anchor_insert`,
//! `_point_move_relative`, `_open`, `_anchor_convert`, `_connect_stroke`), `app/display/gimpcanvasitem-utils.c`
//! (`gimp_canvas_item_on_path_curve`: the pointer is on a curve when the nearest point is within the 13 px circle handle).
//!
//! Aligned (`TOGGLE_MASK` is Shift):
//! - Design (default): a click on empty canvas adds an anchor to the end of the selected anchor's open stroke (Shift starts
//!   a new component); dragging while adding pulls the new anchor's two handles out symmetrically (with "Polygonal", it
//!   drags the anchor itself). A press on an anchor selects it and drags it with its handles; Shift toggles it in the
//!   selection and a drag moves all selected anchors. A press on a handle of a selected anchor moves that handle alone,
//!   with Shift both move symmetrically. A press on a curve drags the curve (`VECTORS_MOVE_CURVE`: the two handles of the
//!   segment follow with the "feel good" weights, Shift = symmetric). Pressing an end anchor of an open component while
//!   another end anchor is selected connects them: closes the component, or joins two components (unless "Auto-connect on click" is off).
//! - Edit: a press on a curve inserts an anchor there (and drags it), Shift deletes the segment (opens the component);
//!   a press on an anchor drags a handle out of it, Shift deletes the anchor; Shift on a handle collapses it onto its
//!   anchor (`VECTORS_CONVERT_EDGE`).
//! - Move: dragging a handle or curve moves its component, Shift or empty canvas moves the whole path.
//! - With no active path, a click on another path's curve makes it the active one (`VECTORS_SELECT_PATH`).
//! - Backspace / Delete remove the selected anchors, arrows move them (1, Shift 10, Ctrl 50 screen pixels), Enter makes a
//!   selection from the path (Shift add, Ctrl subtract, both intersect), Esc deselects, a second Esc leaves the path.
//! - Handles show for the selected anchors only; the grab radius is half the 13 px circle handle.
//!
//! - Edit mode: dragging an anchor moves it with its handles (`VECTORS_MOVE_HANDLE` on an anchor), selected anchors are drawn
//!   with an inner square and control handles as circles.
//!
//! Not aligned: in Move mode a click on empty canvas over another path does not pick it. Every edit is one undo step when the
//! button is released (GIMP records the same).

use gimp_engine::command::SelectionShape;
use gimp_engine::{Command, PathId, PathNode, PathStroke, Value, VectorParams, VectorStroke};

use super::options::path_options;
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
        options: path_options(),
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

fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}

fn scale(a: P, k: f32) -> P {
    (a.0 * k, a.1 * k)
}

fn mix(a: P, b: P, t: f32) -> P {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// The point mirrored through `center`.
fn mirror(center: P, p: P) -> P {
    (2.0 * center.0 - p.0, 2.0 * center.1 - p.1)
}

/// A point of the cubic Bézier `a, b, c, d` at `t`.
fn bezier(a: P, b: P, c: P, d: P, t: f32) -> P {
    let (ab, bc, cd) = (mix(a, b, t), mix(b, c, t), mix(c, d, t));
    mix(mix(ab, bc, t), mix(bc, cd, t), t)
}

fn move_node(n: &mut PathNode, d: P) {
    (n.pos, n.handle_in, n.handle_out) = (add(n.pos, d), add(n.handle_in, d), add(n.handle_out, d));
}

/// Mirrors the nodes so the stroke runs the other way (the handles swap roles).
fn reverse(nodes: &mut [PathNode]) {
    nodes.reverse();
    for n in nodes {
        std::mem::swap(&mut n.handle_in, &mut n.handle_out);
    }
}

/// `gimp_bezier_stroke_reverse`:節點倒序、每個節點的進出控制柄互換;封閉筆劃保留原來的起點。
fn reverse_stroke(stroke: &mut PathStroke) {
    stroke.nodes.reverse();
    for n in &mut stroke.nodes {
        std::mem::swap(&mut n.handle_in, &mut n.handle_out);
    }
    if stroke.closed && !stroke.nodes.is_empty() {
        stroke.nodes.rotate_right(1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Design,
    Edit,
    Move,
}

fn mode_of(env: &ToolEnv) -> Mode {
    match env.options.get("path-mode") {
        Some(Value::String(s)) if s == "edit" => Mode::Edit,
        Some(Value::String(s)) if s == "move" => Mode::Move,
        _ => Mode::Design,
    }
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    /// The selected anchors and their handles follow the pointer; `last` is where the pointer was.
    Anchors { last: P },
    /// One handle (`out` or in) of the primary anchor; `symmetric` moves the other one opposite.
    Handle { out: bool, symmetric: bool },
    /// A just added anchor: its handles are pulled out symmetrically.
    New,
    /// A curve segment (`i` is its first anchor, `t` where it was grabbed).
    Curve { s: usize, i: usize, t: f32, last: P, symmetric: bool },
    /// A whole component, or the whole path.
    Stroke { s: usize, last: P },
    Path { last: P },
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug)]
enum Hit {
    /// A handle of a selected anchor.
    Handle(usize, usize, bool),
    Anchor(usize, usize),
    Curve { s: usize, i: usize, t: f32 },
    Nothing,
}

#[derive(Default)]
pub struct PathTool {
    strokes: Vec<PathStroke>,
    /// The primary anchor (the one clicked last): component and index.
    sel: Option<(usize, usize)>,
    /// All selected anchors, `sel` included.
    set: Vec<(usize, usize)>,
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
        let strokes = &self.strokes;
        let valid = |&(s, n): &(usize, usize)| strokes.get(s).is_some_and(|st| n < st.nodes.len());
        self.set.retain(valid);
        if self.sel.is_some_and(|c| !valid(&c)) {
            self.sel = self.set.last().copied();
        }
    }

    fn select_only(&mut self, s: usize, n: usize) {
        self.sel = Some((s, n));
        self.set = vec![(s, n)];
    }

    fn deselect(&mut self) {
        self.sel = None;
        self.set.clear();
    }

    fn overlay(&self) -> Overlay {
        let mut shapes = Vec::new();
        for (s, stroke) in self.strokes.iter().enumerate() {
            let line = stroke.flatten();
            if line.len() > 1 {
                shapes.push((OverlayStyle::Guide, OverlayShape::Polyline { points: line, closed: stroke.closed }));
            }
            for (n, node) in stroke.nodes.iter().enumerate() {
                let selected = self.set.contains(&(s, n));
                let kind = if selected { HandleKind::Selected } else { HandleKind::Square };
                shapes.push((OverlayStyle::Handle, OverlayShape::Handle { at: node.pos, kind }));
                if selected {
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

    /// The nearest point of a curve within the grab radius: component, first anchor of the segment, parameter, distance.
    fn nearest_curve(&self, pos: P, r: f32) -> Option<(usize, usize, f32, f32)> {
        const STEPS: u32 = 48;
        let mut best: Option<(usize, usize, f32, f32)> = None;
        for (s, st) in self.strokes.iter().enumerate() {
            let n = st.nodes.len();
            let segments = if st.closed && n > 1 { n } else { n.saturating_sub(1) };
            for i in 0..segments {
                let (a, b) = (st.nodes[i], st.nodes[(i + 1) % n]);
                let at = |t: f32| bezier(a.pos, a.handle_out, b.handle_in, b.pos, t);
                let (mut bt, mut bd) = (0.0, f32::MAX);
                for k in 0..=STEPS {
                    let t = k as f32 / STEPS as f32;
                    let d = dist(at(t), pos);
                    if d < bd {
                        (bt, bd) = (t, d);
                    }
                }
                let step = 1.0 / STEPS as f32;
                let (mut lo, mut hi) = ((bt - step).max(0.0), (bt + step).min(1.0));
                for _ in 0..16 {
                    let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
                    if dist(at(m1), pos) < dist(at(m2), pos) {
                        hi = m2;
                    } else {
                        lo = m1;
                    }
                }
                let t = (lo + hi) / 2.0;
                let d = dist(at(t), pos);
                if d <= r && best.is_none_or(|b| d < b.3) {
                    best = Some((s, i, t, d));
                }
            }
        }
        best
    }

    /// What is under `pos`: a handle of a selected anchor, else an anchor, else a curve (`gimp_tool_path_get_function`).
    fn hit(&self, pos: P, env: &ToolEnv) -> Hit {
        let r = GRAB * env.image_per_screen;
        for &(s, n) in &self.set {
            let node = self.strokes[s].nodes[n];
            for (out, h) in [(false, node.handle_in), (true, node.handle_out)] {
                if h != node.pos && dist(h, pos) < r {
                    return Hit::Handle(s, n, out);
                }
            }
        }
        let anchor = self
            .strokes
            .iter()
            .enumerate()
            .flat_map(|(s, st)| st.nodes.iter().enumerate().map(move |(n, node)| (s, n, dist(node.pos, pos))))
            .filter(|&(_, _, d)| d < r)
            .min_by(|a, b| a.2.total_cmp(&b.2));
        if let Some((s, n, _)) = anchor {
            return Hit::Anchor(s, n);
        }
        match self.nearest_curve(pos, r) {
            Some((s, i, t, _)) => Hit::Curve { s, i, t },
            None => Hit::Nothing,
        }
    }

    fn node_mut(&mut self) -> Option<&mut PathNode> {
        let (s, n) = self.sel?;
        self.strokes.get_mut(s)?.nodes.get_mut(n)
    }

    /// `gimp_stroke_is_extendable`: an end anchor of an open component.
    fn extendable(&self, (s, n): (usize, usize)) -> bool {
        let st = &self.strokes[s];
        !st.closed && (n == 0 || n + 1 == st.nodes.len())
    }

    /// `gimp_stroke_connect_stroke`: closes a component (its two ends) or joins two components; `to` becomes the selection.
    fn connect(&mut self, from: (usize, usize), to: (usize, usize)) {
        if from.0 == to.0 {
            self.strokes[from.0].closed = true;
            self.select_only(to.0, to.1);
            return;
        }
        let mut a = std::mem::take(&mut self.strokes[from.0].nodes);
        let mut b = std::mem::take(&mut self.strokes[to.0].nodes);
        if from.1 == 0 && a.len() > 1 {
            reverse(&mut a);
        }
        if to.1 != 0 && b.len() > 1 {
            reverse(&mut b);
        }
        let joined_at = a.len();
        a.extend(b);
        self.strokes[from.0].nodes = a;
        self.strokes.remove(to.0);
        let kept = if to.0 < from.0 { from.0 - 1 } else { from.0 };
        self.select_only(kept, joined_at);
    }

    /// `gimp_bezier_stroke_anchor_insert`: splits the segment after anchor `i` at `t`; the new anchor is `i + 1`.
    fn insert_anchor(&mut self, s: usize, i: usize, t: f32) {
        let st = &mut self.strokes[s];
        let n = st.nodes.len();
        let (a, b) = (st.nodes[i], st.nodes[(i + 1) % n]);
        let (q0, q1, q2) = (mix(a.pos, a.handle_out, t), mix(a.handle_out, b.handle_in, t), mix(b.handle_in, b.pos, t));
        let (r0, r1) = (mix(q0, q1, t), mix(q1, q2, t));
        let new = PathNode { pos: mix(r0, r1, t), handle_in: r0, handle_out: r1 };
        st.nodes[i].handle_out = q0;
        st.nodes[(i + 1) % n].handle_in = q2;
        st.nodes.insert(i + 1, new);
    }

    /// `gimp_bezier_stroke_point_move_relative`: dragging a point of a curve moves the segment's two handles; near an end
    /// it is just the handle of that end (the "feel good" weights).
    fn move_curve(&mut self, s: usize, i: usize, t: f32, delta: P, symmetric: bool) {
        let t = t.clamp(1e-3, 1.0 - 1e-3);
        let feel_good = if t <= 1.0 / 6.0 {
            0.0
        } else if t <= 0.5 {
            ((6.0 * t - 1.0) / 2.0).powi(3) / 2.0
        } else if t <= 5.0 / 6.0 {
            (1.0 - ((6.0 * (1.0 - t) - 1.0) / 2.0).powi(3)) / 2.0 + 0.5
        } else {
            1.0
        };
        let o0 = scale(delta, (1.0 - feel_good) / (3.0 * t * (1.0 - t) * (1.0 - t)));
        let o1 = scale(delta, feel_good / (3.0 * t * t * (1.0 - t)));
        let st = &mut self.strokes[s];
        let n = st.nodes.len();
        let j = (i + 1) % n;
        st.nodes[i].handle_out = add(st.nodes[i].handle_out, o0);
        st.nodes[j].handle_in = add(st.nodes[j].handle_in, o1);
        if symmetric {
            st.nodes[i].handle_in = mirror(st.nodes[i].pos, st.nodes[i].handle_out);
            st.nodes[j].handle_out = mirror(st.nodes[j].pos, st.nodes[j].handle_in);
        }
    }

    /// `gimp_stroke_open`: deletes the segment after anchor `i`. A closed component becomes open, starting after the cut;
    /// an open one is split in two.
    fn open_at(&mut self, s: usize, i: usize) {
        let st = &mut self.strokes[s];
        if st.closed {
            st.nodes.rotate_left(i + 1);
            st.closed = false;
        } else if i + 1 < st.nodes.len() {
            let tail = st.nodes.split_off(i + 1);
            self.strokes.push(PathStroke { nodes: tail, closed: false });
        }
    }

    fn remove_node(&mut self, s: usize, n: usize) {
        self.strokes[s].nodes.remove(n);
        if self.strokes[s].nodes.is_empty() {
            self.strokes.remove(s);
        } else {
            self.strokes[s].closed &= self.strokes[s].nodes.len() >= 2;
        }
    }

    fn remove_selected(&mut self) -> bool {
        if self.set.is_empty() {
            return false;
        }
        let mut set = std::mem::take(&mut self.set);
        // Back to front, so the indices still to come stay valid; a removed component takes the later ones down with it.
        set.sort_unstable_by(|a, b| b.cmp(a));
        for (s, n) in set {
            self.remove_node(s, n);
        }
        self.deselect();
        true
    }

    /// The pointer goes down on a new anchor or an end: the anchor joins the open component the selected anchor ends.
    fn add_anchor(&mut self, pos: P, new_component: bool) {
        let node = PathNode::corner(pos);
        let extend = self.sel.filter(|&c| !new_component && self.extendable(c));
        let at = match extend {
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
        };
        self.select_only(at.0, at.1);
    }

    /// The other path under `pos`, when the tool has none of its own (`VECTORS_SELECT_PATH`).
    fn pick_path(&self, pos: P, env: &ToolEnv) -> Option<PathId> {
        let r = GRAB * env.image_per_screen;
        env.paths.iter().filter(|p| p.visible).find_map(|p| {
            let probe = PathTool { strokes: p.strokes.clone(), ..Default::default() };
            let near_anchor = p.strokes.iter().flat_map(|s| &s.nodes).any(|n| dist(n.pos, pos) < r);
            (near_anchor || probe.nearest_curve(pos, r).is_some()).then_some(p.id)
        })
    }

    fn press(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        self.sync(env);
        self.changed = false;
        if env.path.is_none() {
            if let Some(id) = self.pick_path(e.pos, env) {
                let mut out = self.show();
                out.actions = vec![Action::Execute(Command::SetActivePath { doc: env.doc, path: Some(id) })];
                return out;
            }
        }
        let hit = self.hit(e.pos, env);
        let polygonal = matches!(env.options.get("polygonal"), Some(Value::Bool(true)));
        match mode_of(env) {
            Mode::Design => self.press_design(hit, e, env, polygonal),
            Mode::Edit => self.press_edit(hit, e, env, polygonal),
            Mode::Move => self.press_move(hit, e),
        }
    }

    /// An end anchor is selected and `target` is another one: connect them (`VECTORS_CONNECT_STROKES`).
    fn connectable(&self, target: (usize, usize), shift: bool) -> Option<(usize, usize)> {
        let from = self.sel?;
        (!shift && from != target && self.extendable(from) && self.extendable(target)).then_some(from)
    }

    fn press_design(&mut self, hit: Hit, e: &PointerEvent, env: &ToolEnv, polygonal: bool) -> ToolOutput {
        let shift = e.mods.shift;
        match hit {
            Hit::Handle(s, n, out) => {
                self.sel = Some((s, n));
                self.drag = Some(Drag::Handle { out, symmetric: shift });
            }
            Hit::Anchor(s, n) => {
                if let Some(from) = self.connectable((s, n), false).filter(|_| env.options.bool("path-auto-connect") != Some(false)) {
                    self.connect(from, (s, n));
                    return self.commit(env);
                }
                if shift {
                    // Toggle it in the selection; a deselected anchor is not dragged.
                    if let Some(i) = self.set.iter().position(|&c| c == (s, n)) {
                        self.set.remove(i);
                        self.sel = self.set.last().copied();
                        return self.show();
                    }
                    self.set.push((s, n));
                    self.sel = Some((s, n));
                } else if self.set.len() < 2 || !self.set.contains(&(s, n)) {
                    self.select_only(s, n);
                } else {
                    self.sel = Some((s, n));
                }
                self.drag = Some(Drag::Anchors { last: e.pos });
            }
            Hit::Curve { s, i, t } => {
                // The anchors whose handles move are selected: both in the middle, the nearer one near an end.
                let j = (i + 1) % self.strokes[s].nodes.len();
                if t < 5.0 / 6.0 {
                    self.select_only(s, i);
                }
                if t > 1.0 / 6.0 {
                    if t >= 5.0 / 6.0 {
                        self.select_only(s, j);
                    } else {
                        self.set.push((s, j));
                        self.sel = Some((s, j));
                    }
                }
                self.drag = Some(Drag::Curve { s, i, t, last: e.pos, symmetric: shift });
            }
            Hit::Nothing => {
                self.add_anchor(e.pos, shift);
                self.drag = Some(if polygonal { Drag::Anchors { last: e.pos } } else { Drag::New });
                self.changed = true;
            }
        }
        self.show()
    }

    fn press_edit(&mut self, hit: Hit, e: &PointerEvent, env: &ToolEnv, polygonal: bool) -> ToolOutput {
        let shift = e.mods.shift;
        match hit {
            Hit::Handle(s, n, out) => {
                if shift {
                    let node = &mut self.strokes[s].nodes[n];
                    if out {
                        node.handle_out = node.pos;
                    } else {
                        node.handle_in = node.pos;
                    }
                    return self.commit(env);
                }
                self.sel = Some((s, n));
                self.drag = Some(Drag::Handle { out, symmetric: false });
            }
            Hit::Anchor(s, n) => {
                if let Some(from) = self.connectable((s, n), false).filter(|_| env.options.bool("path-auto-connect") != Some(false)) {
                    self.connect(from, (s, n));
                    return self.commit(env);
                }
                if shift {
                    self.remove_node(s, n);
                    self.deselect();
                    return self.commit(env);
                }
                // `VECTORS_MOVE_HANDLE` / `VECTORS_MOVE_ANCHOR`:拖錨點是移動它(連同控制柄),`polygonal` 與否都一樣;
                // 控制柄要選取錨點後從控制柄拖。
                self.select_only(s, n);
                self.drag = Some(Drag::Anchors { last: e.pos });
            }
            Hit::Curve { s, i, t } => {
                if shift {
                    self.open_at(s, i);
                    self.deselect();
                    return self.commit(env);
                }
                self.insert_anchor(s, i, t);
                self.select_only(s, i + 1);
                if polygonal {
                    let node = &mut self.strokes[s].nodes[i + 1];
                    (node.handle_in, node.handle_out) = (node.pos, node.pos);
                }
                self.drag = Some(Drag::Anchors { last: e.pos });
                self.changed = true;
            }
            Hit::Nothing => {}
        }
        self.show()
    }

    fn press_move(&mut self, hit: Hit, e: &PointerEvent) -> ToolOutput {
        let stroke = match hit {
            Hit::Handle(s, ..) | Hit::Anchor(s, _) | Hit::Curve { s, .. } if !e.mods.shift => Some(s),
            _ => None,
        };
        if self.strokes.is_empty() {
            return self.show();
        }
        self.drag = Some(match stroke {
            Some(s) => Drag::Stroke { s, last: e.pos },
            None => Drag::Path { last: e.pos },
        });
        self.show()
    }

    fn moved(&mut self, e: &PointerEvent) -> ToolOutput {
        let Some(drag) = self.drag else { return ToolOutput::none() };
        let pos = e.pos;
        match drag {
            Drag::Anchors { last } => {
                let d = sub(pos, last);
                for &(s, n) in &self.set {
                    if let Some(node) = self.strokes.get_mut(s).and_then(|st| st.nodes.get_mut(n)) {
                        move_node(node, d);
                    }
                }
                self.drag = Some(Drag::Anchors { last: pos });
            }
            Drag::Handle { out, symmetric } => {
                let Some(node) = self.node_mut() else { return ToolOutput::none() };
                let center = node.pos;
                let (this, other) = if out { (&mut node.handle_out, &mut node.handle_in) } else { (&mut node.handle_in, &mut node.handle_out) };
                *this = pos;
                if symmetric {
                    *other = mirror(center, pos);
                }
            }
            Drag::New => {
                let Some(node) = self.node_mut() else { return ToolOutput::none() };
                node.handle_out = pos;
                node.handle_in = mirror(node.pos, pos);
            }
            Drag::Curve { s, i, t, last, symmetric } => {
                self.move_curve(s, i, t, sub(pos, last), symmetric);
                self.drag = Some(Drag::Curve { s, i, t, last: pos, symmetric });
            }
            Drag::Stroke { s, last } => {
                let d = sub(pos, last);
                self.strokes[s].nodes.iter_mut().for_each(|n| move_node(n, d));
                self.drag = Some(Drag::Stroke { s, last: pos });
            }
            Drag::Path { last } => {
                let d = sub(pos, last);
                self.strokes.iter_mut().flat_map(|st| st.nodes.iter_mut()).for_each(|n| move_node(n, d));
                self.drag = Some(Drag::Path { last: pos });
            }
        }
        self.changed = true;
        self.show()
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

    /// "vector-layer" (`gimp_path_tool_create_vector_layer`): a new vector layer of the active path, or, when the active
    /// layer already is one, its colours and line width again.
    fn command(&mut self, name: &str, env: &ToolEnv) -> ToolOutput {
        if matches!(name, "reverse-stroke" | "shift-start") {
            self.sync(env);
            let Some((s, n)) = self.sel else {
                return ToolOutput::action(Action::Message("Select an anchor of the stroke first.".into()));
            };
            let Some(stroke) = self.strokes.get_mut(s) else { return ToolOutput::none() };
            if name == "reverse-stroke" {
                reverse_stroke(stroke);
            } else {
                // `gimp_stroke_shift_start`:只有封閉筆劃有起點可換。
                if !stroke.closed {
                    return ToolOutput::action(Action::Message("Only a closed stroke has a start to move.".into()));
                }
                stroke.nodes.rotate_left(n);
            }
            self.deselect();
            return self.commit(env);
        }
        if name != "vector-layer" {
            return ToolOutput::none();
        }
        let active = env.layers.iter().find(|l| Some(l.id) == env.active_layer);
        let current = active.and_then(|l| Some((l.id, l.vector.clone()?)));
        let path = current.as_ref().map(|(_, v)| v.path).or_else(|| env.path.filter(|p| !p.strokes.is_empty()).map(|p| p.id));
        let Some(path) = path else {
            return ToolOutput::action(Action::Message("There is no path to make a vector layer from.".into()));
        };
        let on = |name: &str| env.options.bool(name).unwrap_or(true);
        let width = match env.options.get("vector-width") {
            Some(Value::Float(w)) => *w as f32,
            _ => 6.0,
        };
        let style = current.as_ref().and_then(|(_, v)| v.stroke.as_ref()).map(|s| s.style.clone()).unwrap_or_default();
        let params = VectorParams {
            fill_pattern: None,
            path,
            fill: on("vector-fill").then_some(env.bg),
            stroke: on("vector-stroke").then_some(VectorStroke { width, color: env.fg, style }),
        };
        let command = match current {
            Some((layer, _)) => Command::SetVectorLayer { doc: env.doc, layer, params },
            None => Command::AddVectorLayer { doc: env.doc, params },
        };
        ToolOutput::action(Action::Execute(command))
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
            Key::Arrow(dir) if !self.set.is_empty() => {
                let pixels = if e.mods.ctrl { 50.0 } else if e.mods.shift { 10.0 } else { 1.0 } * env.image_per_screen;
                let d = match dir {
                    Dir::Left => (-pixels, 0.0),
                    Dir::Right => (pixels, 0.0),
                    Dir::Up => (0.0, -pixels),
                    Dir::Down => (0.0, pixels),
                };
                for &(s, n) in &self.set {
                    move_node(&mut self.strokes[s].nodes[n], d);
                }
                self.commit(env).consumed()
            }
            Key::Escape if !self.set.is_empty() => {
                self.deselect();
                self.show().consumed()
            }
            // Nothing selected: leave the path (the next click on a path picks it, a click elsewhere starts a new one).
            Key::Escape if env.path.is_some() => {
                let mut out = self.show().consumed();
                out.actions = vec![Action::Execute(Command::SetActivePath { doc: env.doc, path: None })];
                out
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
