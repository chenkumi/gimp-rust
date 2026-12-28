//! Intelligent Scissors: a closed curve that follows the edges of the image, turned into a selection.
//!
//! Sources (GPL-3.0-or-later): `app/tools/gimpiscissorstool.c` (`button_press`, `button_release`, `motion`,
//! `key_press`, `commit`, `mouse_over_vertex`, `clicked_on_segment`, `calculate_segment`, `find_optimal_path`,
//! `calculate_link`, `plot_pixels`, `find_max_gradient`, the weight tables), `gimptilehandleriscissors.c` (the gradient
//! map) and `app/gegl/gimp-gegl-loops.cc` (`gimp_gegl_convolve`).
//!
//! Not aligned:
//! - The gradient map is computed on the stored (sRGB) bytes, with the derivatives' offset stored as 128, the value
//!   GIMP reads them back against. GIMP's current code blurs and derives in linear light and writes into an sRGB
//!   buffer, which stores the 0.5 offset as 188: read literally, every flat area gets a gradient of 120 (of 255) that
//!   outweighs real edges when snapping. Not checked against a running GIMP.
//! - GIMP computes the map per buffer tile, clamping at the tile edges and zeroing each tile's border; here only the
//!   image border is zero.
//! - The pointer over an anchor shows the move cursor; the status hints are those of `oper_update`.
//! - The selection operation comes from the modifiers at the first press (there is no operation option yet).

use std::collections::HashMap;

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::Command;

use super::free_select::inside;
use super::options::iscissors_options;
use super::select::op_from_mods;
use crate::tool::{
    Action, ActiveModifiers, ControlAction, ControlReason, CoordPrecision, CursorHint, DirtyKind, HandleKind, Key, KeyEvent,
    Mods, Overlay, OverlayShape, OverlayStyle, PointerEvent, PointerPhase, ReleaseKind, Shortcut, Tool, ToolEnv,
    ToolEvent, ToolId, ToolInfo, ToolOutput, ToolTraits,
};

pub const ISCISSORS: &str = "gimp:iscissors";

/// `GRADIENT_SEARCH`: the square searched for an edge to snap to.
const SEARCH: i32 = 32;
const EXTEND_BY: f64 = 0.2;
const FIXED: f64 = 5.0;
const OMEGA_D: f64 = 0.2;
const OMEGA_G: f64 = 0.8;
const SEED_POINT: u32 = 9;
const MIN_GRADIENT: f32 = 63.0;
const MAX_GRADIENT: f32 = 179.606;
/// Half of `GIMP_TOOL_HANDLE_SIZE_CIRCLE` (13), in screen pixels: vertices and segments are grabbed within it.
const GRAB: f32 = 6.5;
/// Side of the blocks the gradient map is computed in, as they are needed.
const BLOCK: i32 = 128;

/// `move[8]`.
const MOVE: [(i32, i32); 8] = [(1, 0), (0, 1), (-1, 1), (1, 1), (-1, 0), (0, -1), (1, -1), (-1, -1)];

type Pt = (i32, i32);

pub fn iscissors_info() -> ToolInfo {
    ToolInfo {
        id: ToolId::new(ISCISSORS),
        label: "Scissors Select".into(),
        group: "Select".into(),
        icon: "scissors-select".into(),
        shortcut: Some(Shortcut { key: Key::Char('i'), mods: Mods::default() }),
        options: iscissors_options(),
        traits: ToolTraits {
            wants_click: true,
            active_modifiers: ActiveModifiers::Separate,
            precision: CoordPrecision::Subpixel,
            on_dirty: vec![(DirtyKind::ImageSize, ControlAction::Halt), (DirtyKind::ActiveLayer, ControlAction::Halt)],
            preserve: false,
            handoff_group: None,
        },
    }
}

// ───────────── the gradient map ─────────────

/// Two bytes per pixel: gradient magnitude and direction (255 = too weak to have one).
pub(crate) struct GradientMap {
    w: i32,
    h: i32,
    rgba: Vec<u8>,
    blocks: HashMap<Pt, Vec<[u8; 2]>>,
}

impl GradientMap {
    pub(crate) fn new(w: u32, h: u32, rgba: Vec<u8>) -> Self {
        GradientMap { w: w as i32, h: h as i32, rgba, blocks: HashMap::new() }
    }

    pub(crate) fn get(&mut self, x: i32, y: i32) -> Option<[u8; 2]> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        let key = (x / BLOCK, y / BLOCK);
        if !self.blocks.contains_key(&key) {
            let block = self.block(key);
            self.blocks.insert(key, block);
        }
        Some(self.blocks[&key][((y % BLOCK) * BLOCK + x % BLOCK) as usize])
    }

    fn block(&self, (bx, by): Pt) -> Vec<[u8; 2]> {
        let (x0, y0) = (bx * BLOCK, by * BLOCK);
        // The source blurred to get rid of noise (`blur_32`).
        let side = BLOCK + 2;
        let clamp = |x: i32, y: i32| (x.clamp(0, self.w - 1), y.clamp(0, self.h - 1));
        let source = |x: i32, y: i32, c: usize| {
            let (x, y) = clamp(x, y);
            u32::from(self.rgba[((y * self.w + x) * 4) as usize + c])
        };
        let mut blurred = vec![[0f32; 4]; (side * side) as usize];
        for j in 0..side {
            for i in 0..side {
                let (x, y) = clamp(x0 + i - 1, y0 + j - 1);
                for c in 0..4 {
                    let mut total = 23 * source(x, y, c);
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            total += source(x + dx, y + dy, c);
                        }
                    }
                    blurred[(j * side + i) as usize][c] = (total as f32 / 32.0).round();
                }
            }
        }
        let at = |x: i32, y: i32| {
            let (x, y) = clamp(x, y);
            blurred[((y - y0 + 1) * side + (x - x0 + 1)) as usize]
        };
        const HORZ: [f32; 9] = [1.0, 0.0, -1.0, 2.0, 0.0, -2.0, 1.0, 0.0, -1.0];
        const VERT: [f32; 9] = [1.0, 2.0, 1.0, 0.0, 0.0, 0.0, -1.0, -2.0, -1.0];
        let mut out = vec![[0u8, 255u8]; (BLOCK * BLOCK) as usize];
        for y in y0..(y0 + BLOCK).min(self.h) {
            for x in x0..(x0 + BLOCK).min(self.w) {
                if x == 0 || y == 0 || x == self.w - 1 || y == self.h - 1 {
                    continue;
                }
                let (mut h, mut v) = ([0f32; 4], [0f32; 4]);
                for k in 0..9 {
                    let p = at(x + (k as i32 % 3) - 1, y + (k as i32 / 3) - 1);
                    for c in 0..4 {
                        h[c] += HORZ[k] * p[c];
                        v[c] += VERT[k] * p[c];
                    }
                }
                // The channel that differs the most from no change (stored as 128).
                let strongest = |d: [f32; 4]| {
                    (0..4)
                        .map(|c| i32::from(((d[c] / 255.0 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8) - 128)
                        .fold(None::<i32>, |best, d| Some(best.map_or(d, |b| if d.abs() > b.abs() { d } else { b })))
                        .unwrap_or(0) as f32
                };
                let (hmax, vmax) = (strongest(h), strongest(v));
                let gradient = hmax.hypot(vmax);
                let magnitude = (gradient * 255.0 / MAX_GRADIENT).min(255.0) as u8;
                let direction = if gradient > MIN_GRADIENT {
                    let d = if hmax == 0.0 {
                        std::f64::consts::FRAC_PI_2.copysign(f64::from(vmax))
                    } else {
                        (f64::from(vmax) / f64::from(hmax)).atan()
                    };
                    (254.0 * (d + std::f64::consts::FRAC_PI_2) / std::f64::consts::PI) as u8
                } else {
                    255
                };
                out[((y - y0) * BLOCK + (x - x0)) as usize] = [magnitude, direction];
            }
        }
        out
    }

    /// `find_max_gradient`: the strongest edge near `p`, nearer ones weighted up.
    fn snap(&mut self, p: Pt) -> Pt {
        let radius = SEARCH / 2;
        let (cx, cy) = (p.0.clamp(0, self.w), p.1.clamp(0, self.h));
        let (x1, y1) = ((cx - radius).clamp(0, self.w), (cy - radius).clamp(0, self.h));
        let (x2, y2) = ((cx + radius).clamp(0, self.w), (cy + radius).clamp(0, self.h));
        let (mut best, mut at) = (0f32, (cx, cy));
        for y in y1..y2 {
            for x in x1..x2 {
                let Some([g, _]) = self.get(x, y) else { continue };
                // The weight's centre is that of the clipped square, as in GIMP.
                let (i, j) = (y - y1 - radius, x - x1 - radius);
                let g = f32::from(g) * (1.0 / (1.0 + f64::from(i * i + j * j).sqrt())) as f32;
                if g > best {
                    (best, at) = (g, (x, y));
                }
            }
        }
        at
    }

    /// `calculate_link`: the cost of the step from `p` to the neighbour at `offset`, along `link` (0 horizontal,
    /// 1 vertical, 2 and 3 the diagonals).
    fn link_cost(&mut self, p: Pt, offset: Pt, link: usize) -> i32 {
        let [grad, dir1] = self.get(p.0, p.1).unwrap_or([0, 255]);
        let grad = 255 - i32::from(grad);
        let weight = if link > 1 { (f64::from(grad) * std::f64::consts::SQRT_2) as i32 } else { grad };
        let value = (f64::from(weight) * OMEGA_G) as i32;
        let [_, dir2] = self.get(p.0 + offset.0, p.1 + offset.1).unwrap_or([0, 255]);
        (f64::from(value) + f64::from(direction_value(dir1, link) + direction_value(dir2, link)) * OMEGA_D) as i32
    }

    /// `calculate_segment`: the cheapest path from `a` to `b`, listed from `b` back to `a`.
    pub(crate) fn path(&mut self, a: Pt, b: Pt) -> Vec<Pt> {
        let clamp = |p: Pt| (p.0.clamp(0, self.w - 1), p.1.clamp(0, self.h - 1));
        let ((xs, ys), (xe, ye)) = (clamp(a), clamp(b));
        let (mut x1, mut y1) = (xs.min(xe), ys.min(ye));
        let (mut x2, mut y2) = (xs.max(xe) + 1, ys.max(ye) + 1);
        let ew = (f64::from(x2 - x1) * EXTEND_BY + FIXED) as i32;
        let eh = (f64::from(y2 - y1) * EXTEND_BY + FIXED) as i32;
        if xe >= xs {
            x2 += ew.clamp(0, self.w - x2);
        } else {
            x1 -= ew.clamp(0, x1);
        }
        if ye >= ys {
            y2 += eh.clamp(0, self.h - y2);
        } else {
            y1 -= eh.clamp(0, y1);
        }
        let (w, h) = (x2 - x1, y2 - y1);
        // Each entry: cumulative cost << 8 | link to the previous pixel.
        let mut dp = vec![0u32; (w * h) as usize];
        let (dirx, diry) = (if xs == x1 { 1 } else { -1 }, if ys == y1 { 1 } else { -1 });
        let same = dirx * diry == 1;
        for i in 0..h {
            for j in 0..w {
                let p = (xs + j * dirx, ys + i * diry);
                let d = ((p.1 - y1) * w + (p.0 - x1)) as usize;
                // The neighbours already done, indexed by the direction towards them.
                let mut near: [Option<Pt>; 8] = [None; 8];
                if j > 0 {
                    near[if dirx == 1 { 4 } else { 0 }] = Some((-dirx, 0));
                }
                if i > 0 {
                    near[if diry == 1 { 5 } else { 1 }] = Some((0, -diry));
                    if j > 0 {
                        let link = if same { 3 } else { 2 };
                        near[if diry == 1 { link + 4 } else { link }] = Some((-dirx, -diry));
                    }
                    if j != w - 1 {
                        let link = if same { 2 } else { 3 };
                        near[if diry == 1 { link + 4 } else { link }] = Some((dirx, -diry));
                    }
                }
                let at = |o: Pt| (d as i32 + o.1 * w + o.0) as usize;
                let mut costs = [(0i32, 0i32); 8];
                let mut best: Option<(i32, usize)> = None;
                for k in 0..8 {
                    let Some(o) = near[k] else { continue };
                    let step = self.link_cost(p, o, k % 4);
                    let before = (dp[at(o)] >> 8) as i32;
                    costs[k] = (step, before);
                    if best.is_none_or(|(c, _)| before + step < c) {
                        best = Some((before + step, k));
                    }
                }
                match best {
                    Some((total, link)) => {
                        dp[d] = ((total as u32) << 8) + link as u32;
                        // A neighbour that is cheaper to reach through this pixel is turned towards it.
                        for k in (0..8).filter(|&k| k != link) {
                            let Some(o) = near[k] else { continue };
                            let new = costs[k].0 + total;
                            if costs[k].1 > new {
                                dp[at(o)] = ((new as u32) << 8) + ((k + 4) % 8) as u32;
                            }
                        }
                    }
                    None if i == 0 && j == 0 => dp[d] = SEED_POINT,
                    None => {}
                }
            }
        }
        let mut out = Vec::new();
        let (mut x, mut y) = (xe, ye);
        // Links always lead to the seed; the bound only guards against a broken map.
        while out.len() < dp.len() {
            out.push((x, y));
            let link = dp[((y - y1) * w + (x - x1)) as usize] & 0xff;
            if link == SEED_POINT {
                break;
            }
            x += MOVE[link as usize].0;
            y += MOVE[link as usize].1;
        }
        out
    }
}

/// `direction_value[dir][link]`.
fn direction_value(dir: u8, link: usize) -> i32 {
    if dir == 255 {
        return 255;
    }
    let d = i32::from(dir);
    match link {
        0 => (127 - (127 - d).abs()) * 2,
        1 => (127 - d).abs() * 2,
        2 => (191 - d).abs() * 2,
        _ => (63 - d).abs() * 2,
    }
}

// ───────────── the tool ─────────────

#[derive(Clone, Debug)]
struct Segment {
    a: Pt,
    b: Pt,
    points: Vec<Pt>,
}

#[derive(Clone, Debug, Default)]
struct Curve {
    segments: Vec<Segment>,
    closed: bool,
}

impl Curve {
    /// The outline: the segments in reverse order, as each segment's points run from its end to its start.
    fn outline(&self) -> Vec<(f32, f32)> {
        self.segments.iter().rev().flat_map(|s| s.points.iter().map(|&(x, y)| (x as f32, y as f32))).collect()
    }
}

#[derive(Clone)]
enum Press {
    /// The end of the last segment follows the pointer.
    Place { before: Curve },
    /// A vertex is dragged: the segment starting at it and the one ending at it.
    Adjust { before: Curve, starts: Option<usize>, ends: Option<usize> },
}

#[derive(Default)]
pub struct IscissorsTool {
    map: Option<GradientMap>,
    curve: Curve,
    /// The first point has been released.
    started: bool,
    press: Option<Press>,
    op: Option<SelectionOp>,
    /// The selection was sent; the curve stays on screen until its result arrives.
    pending: bool,
    /// The curve before each edit (`undo_stack`), and the undone ones (`redo_stack`). An empty curve = not started.
    undo: Vec<Curve>,
    redo: Vec<Curve>,
}

impl IscissorsTool {
    pub fn new() -> Self {
        Self::default()
    }

    fn cleared(&mut self) -> ToolOutput {
        *self = Self::default();
        ToolOutput { overlay: Some(Overlay::empty()), status: Some(None), ..Default::default() }
    }

    fn shown(&self, interactive: bool) -> ToolOutput {
        let f = |p: Pt| (p.0 as f32, p.1 as f32);
        let mut shapes = Vec::new();
        for (i, s) in self.curve.segments.iter().enumerate() {
            if s.points.len() > 1 {
                let points = s.points.iter().map(|&p| f(p)).collect();
                shapes.push((OverlayStyle::Rubber, OverlayShape::Polyline { points, closed: false }));
            }
            let moving = match &self.press {
                Some(Press::Place { .. }) => i + 1 == self.curve.segments.len(),
                Some(Press::Adjust { starts, ends, .. }) => *starts == Some(i) || *ends == Some(i),
                None => false,
            };
            if moving && !interactive && s.a != s.b {
                shapes.push((OverlayStyle::Rubber, OverlayShape::Polyline { points: vec![f(s.a), f(s.b)], closed: false }));
            }
        }
        for (i, s) in self.curve.segments.iter().enumerate() {
            shapes.push((OverlayStyle::Handle, OverlayShape::Handle { at: f(s.a), kind: HandleKind::Circle }));
            if i + 1 == self.curve.segments.len() && !self.curve.closed {
                shapes.push((OverlayStyle::Handle, OverlayShape::Handle { at: f(s.b), kind: HandleKind::Circle }));
            }
        }
        ToolOutput { overlay: Some(Overlay { shapes }), cursor: Some(CursorHint::Crosshair), ..Default::default() }
    }

    fn calculate(&mut self, i: usize) {
        let (Some(map), Some(s)) = (self.map.as_mut(), self.curve.segments.get_mut(i)) else { return };
        s.points = map.path(s.a, s.b);
    }

    /// Where the pointer means: on the nearest strong edge unless Shift is held, inside the image.
    fn target(&mut self, e: &PointerEvent, env: &ToolEnv) -> Pt {
        let mut p = (e.pos.0.round() as i32, e.pos.1.round() as i32);
        if !e.mods.shift {
            if let Some(map) = self.map.as_mut() {
                p = map.snap(p);
            }
        }
        (p.0.clamp(0, env.doc_size.w as i32 - 1), p.1.clamp(0, env.doc_size.h as i32 - 1))
    }

    /// `icurve_close`.
    fn close(&mut self) {
        let Some(first) = self.curve.segments.first().map(|s| s.a) else { return };
        if let Some(last) = self.curve.segments.last_mut() {
            last.b = first;
        }
        self.curve.closed = true;
    }

    /// `gimp_iscissors_tool_push_undo` + `free_redo`: `before` is the curve as it was ahead of an edit.
    fn edited(&mut self, before: Curve) {
        self.undo.push(before);
        self.redo.clear();
    }

    /// Puts an undone or redone curve back on screen.
    fn restore(&mut self, curve: Curve) -> ToolOutput {
        self.curve = curve;
        self.started = !self.curve.segments.is_empty();
        if self.started { self.shown(true) } else { ToolOutput { overlay: Some(Overlay::empty()), status: Some(None), ..Default::default() } }
    }

    /// `oper_update`: what a click would do at this point.
    fn hint(&self, e: &PointerEvent) -> &'static str {
        const ADD: &str = "Click or Click-Drag to add a point (try Shift: disable auto-snap)";
        if !self.started {
            return ADD;
        }
        match self.vertex(e.pos, e.image_per_screen) {
            (Some(_), Some(_)) if e.mods.ctrl => "Click to remove this point",
            (Some(_), Some(_)) => "Click-Drag to move this point (try Shift: disable auto-snap, Ctrl: remove this point)",
            (Some(0), None) if !self.curve.closed => "Click to close the curve",
            _ if self.segment_under(e.pos, e.image_per_screen).is_some() => "Click to add a point on this segment",
            _ if !self.curve.closed => ADD,
            _ if inside(&self.curve.outline(), e.pos) => "Click or press Enter to convert to a selection",
            _ => "Press Enter to convert to a selection",
        }
    }

    /// Joins the last point to the first one with a new segment (Enter and `commit`); needs two segments.
    fn close_with_segment(&mut self) -> bool {
        if self.curve.closed || self.curve.segments.len() < 2 {
            return false;
        }
        let (first, last) = (self.curve.segments[0].a, self.curve.segments[self.curve.segments.len() - 1].b);
        self.curve.segments.push(Segment { a: last, b: first, points: Vec::new() });
        self.close();
        self.calculate(self.curve.segments.len() - 1);
        true
    }

    fn commit(&mut self, env: &ToolEnv) -> ToolOutput {
        self.close_with_segment();
        let points = self.curve.outline();
        if !self.curve.closed || points.len() < 3 {
            return self.cleared();
        }
        let antialias = env.options.bool("antialias").unwrap_or(true);
        let shape = SelectionShape::Polygon { points, antialias };
        let shape = match env.options.bool("feather") {
            Some(true) => SelectionShape::Feathered {
                shape: Box::new(shape),
                radius: env.options.float("feather-radius").map_or(10.0, |r| r as f32),
            },
            _ => shape,
        };
        let op = self.op.unwrap_or(SelectionOp::Replace);
        self.pending = true;
        self.press = None;
        let mut out = self.shown(true);
        // A transaction, so that the undo step carries the tool's name.
        out.actions = vec![
            Action::BeginTransaction { label: "Scissors Select".into() },
            Action::TxExecute(Command::Select { doc: env.doc, op, shape }),
            Action::CommitTransaction,
        ];
        out
    }

    /// The vertex under `p`: the segment starting there and the one ending there (`mouse_over_vertex`).
    fn vertex(&self, p: (f32, f32), per_screen: f32) -> (Option<usize>, Option<usize>) {
        let near = |v: Pt| (v.0 as f32 - p.0).hypot(v.1 as f32 - p.1) < GRAB * per_screen;
        let (mut starts, mut ends) = (None, None);
        for (i, s) in self.curve.segments.iter().enumerate() {
            if near(s.a) {
                starts = Some(i);
            } else if near(s.b) {
                ends = Some(i);
            }
            if starts.is_some() && ends.is_some() {
                break;
            }
        }
        (starts, ends)
    }

    fn segment_under(&self, p: (f32, f32), per_screen: f32) -> Option<usize> {
        let r = 6.0 * per_screen;
        self.curve.segments.iter().position(|s| s.points.iter().any(|&q| (q.0 as f32 - p.0).hypot(q.1 as f32 - p.1) < r))
    }

    fn down(&mut self, e: &PointerEvent, env: &ToolEnv, interactive: bool) -> ToolOutput {
        let rounded = (e.pos.0.round() as i32, e.pos.1.round() as i32);
        if !self.started {
            self.redo.clear();
            if self.map.is_none() {
                let handle = env.active_layer.and_then(|l| env.query.source_handle(l));
                let Some((image, _)) = handle.and_then(|h| (h.read)(true)) else { return ToolOutput::none() };
                self.map = Some(GradientMap::new(env.doc_size.w, env.doc_size.h, image.data));
            }
            self.op = Some(op_from_mods(e.mods));
            let p = self.target(e, env);
            self.press = Some(Press::Place { before: Curve::default() });
            self.curve.segments = vec![Segment { a: p, b: p, points: Vec::new() }];
            return self.shown(interactive);
        }
        let before = self.curve.clone();
        let (starts, ends) = self.vertex(e.pos, e.image_per_screen);
        // A vertex in two segments is dragged; the free end of an open curve is not (a click there adds a point).
        let adjust = match (starts, ends) {
            (Some(a), Some(b)) => Some((a, b)),
            (None, None) => self.segment_under(e.pos, e.image_per_screen).map(|i| {
                // A new vertex splits the segment.
                let end = self.curve.segments[i].b;
                self.curve.segments[i].b = rounded;
                self.curve.segments.insert(i + 1, Segment { a: rounded, b: end, points: Vec::new() });
                (i + 1, i)
            }),
            _ => None,
        };
        if let Some((a, b)) = adjust {
            self.press = Some(Press::Adjust { before, starts: Some(a), ends: Some(b) });
            self.curve.segments[a].a = rounded;
            self.curve.segments[b].b = rounded;
            if interactive {
                self.calculate(a);
                self.calculate(b);
            }
        } else if self.curve.closed {
            if inside(&self.curve.outline(), e.pos) {
                return self.commit(env);
            }
            return ToolOutput::none();
        } else {
            let Some(last) = self.curve.segments.last_mut() else { return ToolOutput::none() };
            if last.a == last.b {
                last.b = rounded;
            } else {
                let a = last.b;
                self.curve.segments.push(Segment { a, b: rounded, points: Vec::new() });
            }
            self.press = Some(Press::Place { before });
            if interactive {
                self.calculate(self.curve.segments.len() - 1);
            }
        }
        self.shown(interactive)
    }

    fn moved(&mut self, e: &PointerEvent, env: &ToolEnv, interactive: bool) -> ToolOutput {
        let Some(press) = self.press.clone() else { return ToolOutput::none() };
        let p = self.target(e, env);
        let changed = match press {
            Press::Place { .. } => {
                let n = self.curve.segments.len() - 1;
                let s = &mut self.curve.segments[n];
                s.b = p;
                if !self.started {
                    s.a = p;
                }
                [self.started.then_some(n), None]
            }
            Press::Adjust { starts, ends, .. } => {
                if let Some(i) = starts {
                    self.curve.segments[i].a = p;
                }
                if let Some(i) = ends {
                    self.curve.segments[i].b = p;
                }
                [starts, ends]
            }
        };
        if interactive {
            for i in changed.into_iter().flatten() {
                self.calculate(i);
            }
        }
        self.shown(interactive)
    }

    fn up(&mut self, e: &PointerEvent, interactive: bool) -> ToolOutput {
        let Some(press) = self.press.take() else { return ToolOutput::none() };
        let before = match &press {
            Press::Place { before } | Press::Adjust { before, .. } => before.clone(),
        };
        let cancelled = e.release == Some(ReleaseKind::Cancel);
        // A click that added nothing is not an edit.
        let mut reverted = false;
        if e.release == Some(ReleaseKind::Cancel) {
            match press {
                Press::Place { before } | Press::Adjust { before, .. } => self.curve = before,
            }
        } else {
            match press {
                Press::Place { before } if self.started => {
                    let n = self.curve.segments.len() - 1;
                    let (first, s) = (self.curve.segments[0].a, self.curve.segments[n].clone());
                    let (vx, vy) = (first.0 as f32 - s.b.0 as f32, first.1 as f32 - s.b.1 as f32);
                    if vx.hypot(vy) < GRAB * e.image_per_screen && n > 0 {
                        self.close();
                        if !interactive {
                            self.calculate(n);
                        }
                    } else if s.a != s.b {
                        if !interactive {
                            self.calculate(n);
                        }
                    } else {
                        self.curve = before;
                        reverted = true;
                    }
                }
                Press::Place { .. } => self.started = true,
                Press::Adjust { starts, ends, .. } => match (starts, ends) {
                    // Ctrl removes the vertex: the segment ending at it takes over the other's end.
                    (Some(a), Some(b)) if e.mods.ctrl => {
                        self.curve.segments[b].b = self.curve.segments[a].b;
                        self.curve.segments.remove(a);
                        self.calculate(if a < b { b - 1 } else { b });
                    }
                    _ => {
                        if !interactive {
                            for i in [starts, ends].into_iter().flatten() {
                                self.calculate(i);
                            }
                        }
                    }
                },
            }
        }
        if !self.started {
            return self.cleared();
        }
        if !cancelled && !reverted {
            self.edited(before);
        }
        self.shown(true)
    }

    /// Backspace on an open curve.
    fn remove_last(&mut self) -> ToolOutput {
        let before = self.curve.clone();
        if self.curve.segments.len() > 1 {
            self.curve.segments.pop();
        } else {
            match self.curve.segments.first_mut() {
                Some(s) if s.a != s.b => {
                    s.b = s.a;
                    s.points.clear();
                }
                _ => return self.cleared(),
            }
        }
        self.edited(before);
        self.shown(true)
    }
}

impl Tool for IscissorsTool {
    fn info(&self) -> &ToolInfo {
        static INFO: std::sync::OnceLock<ToolInfo> = std::sync::OnceLock::new();
        INFO.get_or_init(iscissors_info)
    }

    fn control(&mut self, action: ControlAction, reason: ControlReason, env: &ToolEnv) -> ToolOutput {
        if self.pending {
            return self.cleared();
        }
        let leaving = matches!(reason, ControlReason::ToolChanged | ControlReason::ToolHandoff | ControlReason::DocumentSaving);
        if action == ControlAction::Commit && leaving {
            return if self.started { self.commit(env) } else { ToolOutput::none() };
        }
        self.cleared()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        if self.pending {
            return ToolOutput::none();
        }
        let interactive = env.options.bool("interactive").unwrap_or(false);
        match e.phase {
            PointerPhase::Down => self.down(e, env, interactive),
            PointerPhase::Move => self.moved(e, env, interactive),
            PointerPhase::Up => self.up(e, interactive),
            PointerPhase::Cancel => self.cleared(),
            PointerPhase::Hover => {
                // 停在控制點上換成移動游標(`gimp_iscissors_tool_cursor_update`)。
                let over = self.started && matches!(self.vertex(e.pos, e.image_per_screen), (Some(_), Some(_))) && !e.mods.ctrl;
                let cursor = if over { CursorHint::Move } else { CursorHint::Crosshair };
                ToolOutput { status: Some(Some(self.hint(e))), cursor: Some(cursor), ..Default::default() }
            }
        }
    }

    fn undo(&mut self, _: &ToolEnv) -> Option<ToolOutput> {
        if self.pending || self.press.is_some() {
            return None;
        }
        let curve = self.undo.pop()?;
        self.redo.push(self.curve.clone());
        Some(self.restore(curve))
    }

    fn redo(&mut self, _: &ToolEnv) -> Option<ToolOutput> {
        if self.pending || self.press.is_some() {
            return None;
        }
        let curve = self.redo.pop()?;
        self.undo.push(self.curve.clone());
        Some(self.restore(curve))
    }

    fn event(&mut self, e: &ToolEvent, _: &ToolEnv) -> ToolOutput {
        match e {
            // Our selection arrived (or failed): the curve has done its job. Other selection changes keep it.
            ToolEvent::ActionFailed { .. } | ToolEvent::SelectionChanged if self.pending => self.cleared(),
            _ => ToolOutput::none(),
        }
    }

    fn pending(&self, _env: &ToolEnv) -> bool {
        self.started && !self.pending && (self.curve.closed || self.curve.segments.len() >= 2)
    }

    fn key(&mut self, e: &KeyEvent, env: &ToolEnv) -> ToolOutput {
        if !e.pressed || !self.started || self.pending || self.press.is_some() {
            return ToolOutput::none();
        }
        let out = match e.key {
            Key::Enter if self.curve.closed => self.commit(env),
            // The first Enter closes the curve, the next one selects.
            Key::Enter if !self.curve.closed && self.curve.segments.len() >= 2 => {
                let before = self.curve.clone();
                self.close_with_segment();
                self.edited(before);
                self.shown(true)
            }
            Key::Escape => self.cleared(),
            Key::Backspace if !self.curve.closed => self.remove_last(),
            _ => return ToolOutput::none(),
        };
        ToolOutput { consumed: true, ..out }
    }

    fn busy(&self) -> bool {
        self.press.is_some() || self.pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Black on the left of x = 20, white from there on.
    fn step() -> GradientMap {
        let rgba = (0..40 * 40).flat_map(|i| if i % 40 < 20 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        GradientMap::new(40, 40, rgba)
    }

    #[test]
    fn flat_areas_and_the_image_border_have_no_gradient() {
        let mut map = step();
        assert_eq!(map.get(5, 5), Some([0, 255]));
        assert_eq!(map.get(0, 5), Some([0, 255]));
    }

    #[test]
    fn a_point_near_an_edge_snaps_to_it_and_the_path_follows_it() {
        let mut map = step();
        let a = map.snap((16, 5));
        assert!((18..=21).contains(&a.0), "{a:?}");
        let path = map.path((a.0, 5), (a.0, 30));
        assert_eq!((path[0], *path.last().unwrap()), ((a.0, 30), (a.0, 5)));
        assert!(path.iter().all(|p| (18..=21).contains(&p.0)), "{path:?}");
    }
}
