//! The pending transformation that Move, Rotate and Scale share.
//!
//! A frame is the rectangle being transformed (the layer, or the selection's bounds clipped to the layer) with where it
//! stands now: its centre, an angle and a size. Every drag edits that one frame, so that move, then rotate, then scale
//! make a single matrix and the pixels are resampled once, with one undo step.
//!
//! Extension (GIMP has none): GIMP's move, rotate and scale tools each apply on their own and resample every time;
//! only its Unified Transform tool (`gimpunifiedtransformtool.c`) composes. Here the frame is kept between the three
//! tools while there is a selection (`ControlReason::ToolHandoff`), and without a selection Rotate and Scale behave
//! as before (switching tools applies). The frame is a rectangle that is moved, rotated and scaled in its own axes, so it
//! never shears: that is what scaling after a rotation should do.

use std::sync::{Arc, Mutex};

use gimp_engine::command::{SelectionOp, SelectionShape};
use gimp_engine::{projective, Affine, Command, Interpolation, LayerId, Projective, Rect, Value};

use crate::LayerRow;
use crate::tool::{Action, CursorHint, Overlay, OverlayShape, OverlayStyle, HandleKind, ToolEnv, ToolOutput};

/// The frame all three tools of a registry see.
pub type Shared = Arc<Mutex<Option<Frame>>>;

pub fn new_shared() -> Shared {
    Arc::new(Mutex::new(None))
}

/// GIMP 變形工具的 *Transform:*(`gimptransformoptions.c` `type`):圖層、選取、路徑或整張影像。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Layer,
    Selection,
    Path,
    Image,
}

impl Target {
    /// The option of the tools that offer it (Rotate and Scale); the others always transform the layer.
    pub fn of(env: &ToolEnv) -> Target {
        match env.options.get("transform-type") {
            Some(Value::String(s)) if s == "selection" => Target::Selection,
            Some(Value::String(s)) if s == "path" => Target::Path,
            Some(Value::String(s)) if s == "image" => Target::Image,
            _ => Target::Layer,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub target: Target,
    pub layer: LayerId,
    /// The other selected layers, transformed by the same matrix. The canvas then shows only the outline: the engine
    /// previews one layer at a time.
    pub others: Vec<LayerId>,
    /// What is transformed, in document coordinates, before any change.
    pub area: Rect,
    /// The document revision the area was read at.
    pub revision: u64,
    /// Started with a selection: the frame stays while the tool changes between move, rotate and scale.
    pub selection: bool,
    /// Where the middle of the area is now.
    pub center: (f32, f32),
    /// Degrees, in -180..180, counter-clockwise on screen with y down meaning the matrix' own sense (see `matrix`).
    pub angle: f32,
    /// The size now, signed: a negative value is a mirror.
    pub size: (f32, f32),
    /// The rotation pivot, `None` = the centre.
    pub pivot: Option<(f32, f32)>,
    pub interpolation: Interpolation,
    /// What a tool that moves corners (`quad_tool.rs`) did before this frame took over: the original rectangle and the
    /// matrix applied to it. `area` is then the box around the result and the frame transforms on top of it.
    pub warp: Option<(Rect, Projective)>,
}

/// `outer` after `inner` as 3x3 matrices (the last element normalized to 1).
fn compose(outer: Projective, inner: Projective) -> Projective {
    let rows = |[a, b, c, d, tx, ty, g, h]: Projective| [[a, c, tx], [b, d, ty], [g, h, 1.0]];
    let (o, i) = (rows(outer), rows(inner));
    let m: [[f32; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| o[r][k] * i[k][c]).sum()));
    let w = m[2][2];
    [m[0][0] / w, m[1][0] / w, m[0][1] / w, m[1][1] / w, m[0][2] / w, m[1][2] / w, m[2][0] / w, m[2][1] / w]
}

pub(crate) fn backward(options: &crate::tool::ToolOptions) -> bool {
    matches!(options.get("direction"), Some(gimp_engine::Value::String(d)) if d == "backward")
}

/// 反矩陣(最後一項正規化為 1);不可逆時原樣傳回,由引擎回報。
pub(crate) fn inverse(p: Projective) -> Projective {
    let [a, b, c, d, tx, ty, g, h] = p.map(f64::from);
    let m = [[a, c, tx], [b, d, ty], [g, h, 1.0]];
    // 伴隨矩陣:餘因子的轉置。
    let cofactor = |r: usize, k: usize| {
        let (r0, r1, k0, k1) = ((r + 1) % 3, (r + 2) % 3, (k + 1) % 3, (k + 2) % 3);
        m[r0][k0] * m[r1][k1] - m[r0][k1] * m[r1][k0]
    };
    let w = cofactor(2, 2);
    if (0..3).map(|k| m[0][k] * cofactor(0, k)).sum::<f64>().abs() < 1e-12 || w.abs() < 1e-12 {
        return p;
    }
    let v = |r: usize, k: usize| (cofactor(k, r) / w) as f32;
    [v(0, 0), v(1, 0), v(0, 1), v(1, 1), v(0, 2), v(1, 2), v(2, 0), v(2, 1)]
}

/// Which handles an overlay shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Handles {
    Rotate,
    Scale,
    None,
}

fn rotate_by((x, y): (f32, f32), degrees: f32) -> (f32, f32) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    (cos * x - sin * y, sin * x + cos * y)
}

/// Keeps an angle in -180..180.
fn wrap(angle: f32) -> f32 {
    angle - 360.0 * ((angle + 180.0) / 360.0).floor()
}

impl Frame {
    /// The area to transform: the active layer, clipped to the selection's bounds when there is a selection; with
    /// several layers selected, the box around all of them.
    pub fn begin(env: &ToolEnv) -> Result<Frame, &'static str> {
        let target = Target::of(env);
        if target != Target::Layer {
            return Self::begin_outline(target, env);
        }
        let rows = targets(env);
        let Some(row) = rows.first() else { return Err("No active layer") };
        if rows.iter().any(|l| l.locked || !l.visible) {
            return Err("The active layer is locked or not visible");
        }
        if rows.len() > 1 && env.selection_bounds.is_some() {
            return Err("Select only one layer");
        }
        let mut area = bounds(&rows);
        if let Some(s) = env.selection_bounds {
            let (x0, y0) = (area.x.max(s.x), area.y.max(s.y));
            let x1 = (area.x + area.w as i32).min(s.x + s.w as i32);
            let y1 = (area.y + area.h as i32).min(s.y + s.h as i32);
            if x1 <= x0 || y1 <= y0 {
                return Err("The selection does not intersect the layer");
            }
            area = Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
        }
        let center = (area.x as f32 + area.w as f32 / 2.0, area.y as f32 + area.h as f32 / 2.0);
        Ok(Frame {
            target,
            layer: row.id,
            others: rows[1..].iter().map(|l| l.id).collect(),
            area,
            revision: env.revision,
            selection: env.selection_bounds.is_some(),
            center,
            angle: 0.0,
            size: (area.w as f32, area.h as f32),
            pivot: None,
            interpolation: Interpolation::Linear,
            warp: None,
        })
    }

    /// The selection, the active path or the whole image: only the outline is previewed. A path is framed by the selection when there is
    /// one, else by its own bounds (`gimptransformtool.c` `gimp_transform_tool_bounds`).
    fn begin_outline(target: Target, env: &ToolEnv) -> Result<Frame, &'static str> {
        let area = match target {
            Target::Selection => env.selection_bounds.ok_or("There is no selection")?,
            Target::Image => Rect::new(0, 0, env.doc_size.w, env.doc_size.h),
            _ => {
                let path = env.path.ok_or("There is no path")?;
                env.selection_bounds.unwrap_or_else(|| path_bounds(path, env))
            }
        };
        Ok(Frame {
            target,
            layer: env.active_layer.unwrap_or(LayerId(0)),
            others: Vec::new(),
            area,
            revision: env.revision,
            selection: false,
            center: (area.x as f32 + area.w as f32 / 2.0, area.y as f32 + area.h as f32 / 2.0),
            angle: 0.0,
            size: (area.w as f32, area.h as f32),
            pivot: None,
            interpolation: Interpolation::Linear,
            warp: None,
        })
    }

    fn area_center(&self) -> (f32, f32) {
        (self.area.x as f32 + self.area.w as f32 / 2.0, self.area.y as f32 + self.area.h as f32 / 2.0)
    }

    /// Forward matrix in document coordinates: the area's centre goes to `center`, scaled by `size / area size` and
    /// rotated by `angle` (`x' = a x + c y + e`, `y' = b x + d y + f`).
    pub fn matrix(&self) -> Affine {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let (sx, sy) = (self.size.0 / self.area.w as f32, self.size.1 / self.area.h as f32);
        let (a, b, c, d) = (cos * sx, sin * sx, -sin * sy, cos * sy);
        let (cx, cy) = self.area_center();
        [a, b, c, d, self.center.0 - (a * cx + c * cy), self.center.1 - (b * cx + d * cy)]
    }

    /// The whole pending transformation of the original pixels.
    pub fn total(&self) -> Projective {
        let own = projective(self.matrix());
        self.warp.map_or(own, |(_, m)| compose(own, m))
    }

    /// Whether applying would change anything.
    pub fn changed(&self) -> bool {
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
        self.total().iter().zip(identity).any(|(m, i)| (m - i).abs() > 1e-4)
    }

    pub fn pivot_or_center(&self) -> (f32, f32) {
        self.pivot.unwrap_or(self.center)
    }

    /// A point of the frame's own axes (relative to its centre) in the document.
    pub fn to_doc(&self, local: (f32, f32)) -> (f32, f32) {
        let (x, y) = rotate_by(local, self.angle);
        (self.center.0 + x, self.center.1 + y)
    }

    /// A document vector in the frame's axes.
    pub fn to_local(&self, v: (f32, f32)) -> (f32, f32) {
        rotate_by(v, -self.angle)
    }

    /// The frame's rectangle in its own axes, relative to the centre: `[x0, y0, x1, y1]`.
    pub fn local_rect(&self) -> [f32; 4] {
        [-self.size.0 / 2.0, -self.size.1 / 2.0, self.size.0 / 2.0, self.size.1 / 2.0]
    }

    /// The same frame with its rectangle (in its own axes, relative to the current centre) replaced.
    pub fn with_local_rect(&self, r: [f32; 4]) -> Frame {
        let middle = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
        Frame { center: self.to_doc(middle), size: (r[2] - r[0], r[3] - r[1]), pivot: None, ..self.clone() }
    }

    pub fn translated(&self, by: (f32, f32)) -> Frame {
        Frame {
            center: (self.center.0 + by.0, self.center.1 + by.1),
            pivot: self.pivot.map(|p| (p.0 + by.0, p.1 + by.1)),
            ..self.clone()
        }
    }

    /// Turned by `degrees` about `pivot` (document coordinates).
    pub fn rotated(&self, degrees: f32, pivot: (f32, f32)) -> Frame {
        let (dx, dy) = rotate_by((self.center.0 - pivot.0, self.center.1 - pivot.1), degrees);
        Frame { center: (pivot.0 + dx, pivot.1 + dy), angle: wrap(self.angle + degrees), pivot: self.pivot, ..self.clone() }
    }

    /// The four corners of the frame in the document: top left, top right, bottom right, bottom left of the area.
    pub fn corners(&self) -> [(f32, f32); 4] {
        let [x0, y0, x1, y1] = self.local_rect();
        [self.to_doc((x0, y0)), self.to_doc((x1, y0)), self.to_doc((x1, y1)), self.to_doc((x0, y1))]
    }

    /// An identity transform clears the display preview instead of installing one, so a click without a move or a drag
    /// back to the start cannot leave a stale preview.
    pub fn preview(&self) -> Action {
        let pixels = self.target == Target::Layer && self.changed() && self.others.is_empty();
        Action::PreviewTransform(pixels.then(|| (self.layer, self.total(), self.interpolation)))
    }

    pub fn overlay(&self, handles: Handles) -> Overlay {
        let points = self.corners().to_vec();
        let mut shapes = vec![(OverlayStyle::Guide, OverlayShape::Polyline { points, closed: true })];
        match handles {
            Handles::Rotate => shapes.push((OverlayStyle::Handle, OverlayShape::Crosshair { at: self.pivot_or_center() })),
            Handles::Scale => {
                let r = self.local_rect();
                shapes.extend(handle_grid().map(|h| {
                    (OverlayStyle::Handle, OverlayShape::Handle { at: self.to_doc(handle_at(r, h)), kind: HandleKind::Square })
                }));
            }
            Handles::None => {}
        }
        Overlay { shapes }
    }

    /// The preview and outline of this frame.
    pub fn shown(&self, handles: Handles) -> ToolOutput {
        ToolOutput {
            actions: vec![self.preview()],
            overlay: Some(self.overlay(handles)),
            cursor: Some(CursorHint::Crosshair),
            ..Default::default()
        }
    }
}

/// The nine handles of a rectangle, each axis -1, 0 or 1 (`(0, 0)` is the middle).
pub fn handle_grid() -> impl Iterator<Item = (i8, i8)> {
    (-1..=1).flat_map(|y| (-1..=1).map(move |x| (x, y)))
}

pub fn handle_at([x0, y0, x1, y1]: [f32; 4], (hx, hy): (i8, i8)) -> (f32, f32) {
    let pick = |h: i8, a: f32, b: f32| match h {
        -1 => a,
        1 => b,
        _ => (a + b) / 2.0,
    };
    (pick(hx, x0, x1), pick(hy, y0, y1))
}

/// The selected layers (without those inside a selected group): the active one alone unless several are selected.
pub fn targets<'a>(env: &ToolEnv<'a>) -> Vec<&'a LayerRow> {
    let selected = crate::selected_roots(env.layers);
    if selected.len() > 1 {
        return selected;
    }
    env.active_layer.and_then(|id| env.layers.iter().find(|l| l.id == id)).into_iter().collect()
}

/// The box around `rows`, in document coordinates.
pub fn bounds(rows: &[&LayerRow]) -> Rect {
    let x0 = rows.iter().map(|l| l.offset.x).min().unwrap_or(0);
    let y0 = rows.iter().map(|l| l.offset.y).min().unwrap_or(0);
    let x1 = rows.iter().map(|l| l.offset.x + l.size.w as i32).max().unwrap_or(0);
    let y1 = rows.iter().map(|l| l.offset.y + l.size.h as i32).max().unwrap_or(0);
    Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
}

/// Whether the frame can still be used for the current document: same revision, same layer.
pub fn valid(frame: &Frame, env: &ToolEnv) -> bool {
    let layers = || std::iter::once(frame.layer).chain(frame.others.iter().copied()).eq(targets(env).iter().map(|l| l.id));
    frame.revision == env.revision && frame.target == Target::of(env) && (frame.target != Target::Layer || layers())
}

/// The box around the path's flattened strokes; a path with no extent is framed by the canvas.
fn path_bounds(path: &gimp_engine::PathInfo, env: &ToolEnv) -> Rect {
    let points = path.strokes.iter().flat_map(|s| s.flatten());
    let (x0, y0, x1, y1) = points.fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)));
    let (x, y) = (x0.floor() as i32, y0.floor() as i32);
    if x1 - x0 < 1.0 || y1 - y0 < 1.0 {
        return Rect::new(0, 0, env.doc_size.w, env.doc_size.h);
    }
    Rect::new(x, y, (x1.ceil() as i32 - x) as u32, (y1.ceil() as i32 - y) as u32)
}

/// Makes sure there is a usable frame; starts one from the document when there is none or it is out of date.
pub fn ensure(shared: &Shared, env: &ToolEnv) -> Result<(), &'static str> {
    let mut slot = shared.lock().unwrap();
    if slot.as_ref().is_some_and(|f| valid(f, env)) {
        return Ok(());
    }
    *slot = None;
    *slot = Some(Frame::begin(env)?);
    Ok(())
}

/// Drops the frame, on screen too.
pub fn discard(shared: &Shared) -> ToolOutput {
    *shared.lock().unwrap() = None;
    let mut out = ToolOutput::action(Action::PreviewTransform(None));
    out.overlay = Some(Overlay::empty());
    out
}

/// Applies the frame: one `Transform` command; with a selection the engine floats it first and the step anchors it again.
pub fn apply(shared: &Shared, env: &ToolEnv, label: &str) -> ToolOutput {
    let Some(frame) = shared.lock().unwrap().take() else { return ToolOutput::none() };
    if !frame.changed() {
        return ToolOutput::none();
    }
    if frame.revision != env.revision {
        return discard(shared);
    }
    commit(&frame, frame.total(), env, label)
}

/// The commands that apply `matrix` to what `frame` was begun on.
pub fn commit(frame: &Frame, matrix: Projective, env: &ToolEnv, label: &str) -> ToolOutput {
    // Corrective (Backward):套用畫面上那個變形的反矩陣(`gimptransformtool.c`)。
    let matrix = if backward(env.options) { inverse(matrix) } else { matrix };
    if frame.target != Target::Layer {
        let command = match frame.target {
            Target::Path => Command::TransformPath { doc: env.doc, matrix },
            Target::Image => Command::TransformImage { doc: env.doc, matrix, interpolation: frame.interpolation, resize: super::options::resize_of(env.options) },
            _ => Command::Select { doc: env.doc, op: SelectionOp::Replace, shape: SelectionShape::Transform { matrix, interpolation: frame.interpolation } },
        };
        let mut out = ToolOutput::action(Action::Execute(command));
        out.overlay = Some(Overlay::empty());
        return out;
    }
    let command = Command::Transform { doc: env.doc, layer: frame.layer, matrix, interpolation: frame.interpolation, resize: super::options::resize_of(env.options) };
    let mut out = if !frame.others.is_empty() {
        let mut actions = vec![Action::BeginTransaction { label: label.into() }];
        actions.extend(std::iter::once(frame.layer).chain(frame.others.iter().copied()).map(|layer| {
            Action::TxExecute(Command::Transform { doc: env.doc, layer, matrix, interpolation: frame.interpolation, resize: super::options::resize_of(env.options) })
        }));
        actions.push(Action::CommitTransaction);
        ToolOutput { actions, ..Default::default() }
    } else if frame.selection {
        // One confirmation: the transform floats the selection, and the same step anchors it again, so there is no
        // second Enter. Extension: GIMP leaves the floating selection to be anchored by hand.
        ToolOutput {
            actions: vec![
                Action::BeginTransaction { label: label.into() },
                Action::TxExecute(command),
                Action::TxExecute(Command::AnchorFloating { doc: env.doc }),
                Action::CommitTransaction,
            ],
            ..Default::default()
        }
    } else {
        // The engine drops the preview when the command commits, so the old pixels do not flash in between.
        ToolOutput::action(Action::Task { label: label.into(), command })
    };
    out.overlay = Some(Overlay::empty());
    out
}

/// Back to the untransformed frame.
pub fn reset(shared: &Shared, env: &ToolEnv, handles: Handles) -> ToolOutput {
    let mut out = discard(shared);
    let fresh = Frame::begin(env).ok();
    out.overlay = Some(fresh.as_ref().map_or_else(Overlay::empty, |f| f.overlay(handles)));
    *shared.lock().unwrap() = fresh;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(area: Rect) -> Frame {
        let center = (area.x as f32 + area.w as f32 / 2.0, area.y as f32 + area.h as f32 / 2.0);
        Frame {
            target: Target::Layer,
            layer: LayerId(1),
            others: Vec::new(),
            area,
            revision: 0,
            selection: true,
            center,
            angle: 0.0,
            size: (area.w as f32, area.h as f32),
            pivot: None,
            interpolation: Interpolation::Linear,
            warp: None,
        }
    }

    fn apply_matrix(m: Affine, p: (f32, f32)) -> (f32, f32) {
        (m[0] * p.0 + m[2] * p.1 + m[4], m[1] * p.0 + m[3] * p.1 + m[5])
    }

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3
    }

    #[test]
    fn the_corrective_matrix_undoes_the_one_on_screen() {
        let m: Projective = [1.2, 0.3, -0.4, 0.9, 15.0, -7.0, 0.001, -0.002];
        let back = compose(inverse(m), m);
        for (v, i) in back.iter().zip([1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]) {
            assert!((v - i).abs() < 1e-3, "{back:?}");
        }
    }

    #[test]
    fn a_fresh_frame_is_the_identity() {
        let f = frame(Rect::new(10, 20, 40, 30));
        assert_eq!(f.matrix(), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert!(!f.changed());
        assert!(matches!(f.preview(), Action::PreviewTransform(None)));
    }

    #[test]
    fn move_rotate_scale_compose_into_one_matrix_that_maps_the_corners() {
        let f = frame(Rect::new(0, 0, 40, 20));
        // Move by (100, 50), then a quarter turn about the centre, then scale the width to double in its own axes.
        let f = f.translated((100.0, 50.0));
        let f = f.rotated(90.0, f.pivot_or_center());
        assert!(close(f.center, (120.0, 60.0)));
        let r = f.local_rect();
        let f = f.with_local_rect([r[0], r[1], r[2] + 40.0, r[3]]); // the right side goes 40 further, in its own axes
        assert_eq!(f.size, (80.0, 20.0));
        let m = f.matrix();
        // The frame's corners are the matrix applied to the area's corners.
        let area = [(0.0, 0.0), (40.0, 0.0), (40.0, 20.0), (0.0, 20.0)];
        for (corner, original) in f.corners().into_iter().zip(area) {
            assert!(close(corner, apply_matrix(m, original)), "{corner:?} vs {original:?}");
        }
        // A quarter turn maps the frame's x axis to the document's y axis: the old right edge is now at the bottom.
        let (sx, sy) = (f.corners()[0], f.corners()[1]);
        assert!((sx.0 - sy.0).abs() < 1e-3 && sy.1 > sx.1, "{sx:?} {sy:?}");
        // No shear: the transformed edges stay perpendicular.
        let [a, b, _, d] = f.corners();
        let dot = (b.0 - a.0) * (d.0 - a.0) + (b.1 - a.1) * (d.1 - a.1);
        assert!(dot.abs() < 1e-2, "{dot}");
    }

    #[test]
    fn rotating_about_a_pivot_moves_the_centre_around_it() {
        let f = frame(Rect::new(0, 0, 20, 20)); // centre (10, 10)
        let f = f.rotated(90.0, (0.0, 0.0));
        assert!(close(f.center, (-10.0, 10.0)));
        assert_eq!(f.angle, 90.0);
        assert!(close(f.corners()[0], apply_matrix(f.matrix(), (0.0, 0.0))));
    }

    #[test]
    fn the_angle_stays_in_range_and_a_full_turn_is_the_identity() {
        let f = frame(Rect::new(0, 0, 20, 20));
        assert_eq!(f.rotated(190.0, f.center).angle, -170.0);
        let full = f.rotated(180.0, f.center).rotated(180.0, f.center);
        assert!(!full.changed());
    }

    #[test]
    fn a_pivot_follows_a_move_and_a_scale_resets_it() {
        let mut f = frame(Rect::new(0, 0, 20, 20));
        f.pivot = Some((3.0, 4.0));
        assert_eq!(f.translated((10.0, 10.0)).pivot, Some((13.0, 14.0)));
        assert_eq!(f.with_local_rect([-5.0, -5.0, 5.0, 5.0]).pivot, None);
    }

    #[test]
    fn a_mirror_is_a_negative_size_and_still_a_valid_matrix() {
        let f = frame(Rect::new(0, 0, 20, 10));
        let f = f.with_local_rect([10.0, -5.0, -10.0, 5.0]); // dragged the left side over the right
        assert_eq!(f.size, (-20.0, 10.0));
        let m = f.matrix();
        assert!(close(apply_matrix(m, (0.0, 0.0)), (20.0, 0.0)), "the left edge is now on the right");
    }
}
