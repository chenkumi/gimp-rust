//! Shape: drag to make a line, rectangle, ellipse, polygon, star or spiral.
//!
//! Ported behaviour (GPL-3.0-or-later): `app/tools/gimpshapetool.c` (`gimp_shape_tool_create_path`,
//! `_create_spiral`, `_update_polygon`, `_button_release`: lines and spirals are stroked only),
//! `gimpshapeoptions.c` (defaults: line, fixed aspect ratio and expand from center off, 3 sides, clockwise, fill and
//! stroke on, stroke width 6, miter limit 10, butt cap, miter join, solid line).
//!
//! Without "Draw on active layer", or when that layer cannot be painted, the engine makes a vector layer and keeps
//! the path, like GIMP. Fill and stroke have their own colours (white and black) or the current pattern; the dash
//! offset is in pixels, custom dash lengths in line widths.

use gimp_engine::command::{StrokeCap, StrokeJoin, StrokeStyle};
use gimp_engine::extension::{ParamSpec, ParamType};
use gimp_engine::{Command, PathNode, PathStroke, Value};

use crate::tool::{
    Action, ControlAction, ControlReason, CursorHint, OptionChoice, OptionScope, OptionWidget, Overlay, OverlayShape, OverlayStyle,
    PointerEvent, PointerPhase, Tool, ToolEnv, ToolId, ToolInfo, ToolOptionSpec, ToolOutput, ToolTraits,
};

pub const SHAPE: &str = "gimp:shape";

const WHITE: gimp_engine::Rgba = gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
const BLACK: gimp_engine::Rgba = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
const CUSTOM_DASH: &str = "Custom";

fn dash_choices() -> Vec<(&'static str, &'static str)> {
    crate::DASH_PRESETS.iter().map(|d| (d.0, d.0)).chain([(CUSTOM_DASH, CUSTOM_DASH)]).collect()
}

fn spec(name: &str, label: &str, ty: ParamType, default: Value, range: Option<(f64, f64)>, widget: OptionWidget) -> ToolOptionSpec {
    ToolOptionSpec {
        param: ParamSpec { name: name.into(), label: label.into(), ty, default: Some(default), range },
        scope: OptionScope::Snapshot,
        widget,
        group: "Shape".into(),
        when: vec![],
    }
}

pub fn shape_info() -> ToolInfo {
    let choice = |items: &[(&str, &str)]| {
        OptionWidget::Choice(items.iter().map(|(v, l)| OptionChoice { value: Value::String((*v).into()), label: (*l).into() }).collect())
    };
    let text = |v: &str| Value::String(v.into());
    let check = |name: &str, label: &str, on: bool| spec(name, label, ParamType::Bool, Value::Bool(on), None, OptionWidget::Checkbox);
    let number = |name: &str, label: &str, default: f64, range| spec(name, label, ParamType::Float, Value::Float(default), Some(range), OptionWidget::Slider);
    // GIMP 只在相關的形狀顯示這些欄位。
    let only = |mut s: ToolOptionSpec, shapes: &[&str]| {
        s.when = vec![("shape-type".into(), shapes.iter().map(|v| Value::String((*v).into())).collect())];
        s
    };
    const CLOSED: [&str; 4] = ["rectangle", "ellipse", "polygon", "star"];
    let stroked = |mut s: ToolOptionSpec| {
        s.when = vec![("enable-stroke".into(), vec![Value::Bool(true)])];
        s
    };
    let shapes = [("line", "Line"), ("rectangle", "Rectangle"), ("ellipse", "Ellipse"), ("polygon", "Polygon"), ("star", "Star"), ("spiral", "Spiral")];
    ToolInfo {
        id: ToolId::new(SHAPE),
        label: "Shape".into(),
        group: "Path".into(),
        icon: "shape".into(),
        shortcut: None,
        options: vec![
            spec("shape-type", "Shape", ParamType::String, text("line"), None, choice(&shapes)),
            check("draw-on-layers", "Draw on active layer", false),
            check("fixed-aspect-ratio", "Fixed aspect ratio", false),
            check("expand-from-center", "Expand from center", false),
            only(number("number-of-sides", "Sides", 3.0, (3.0, 20.0)), &["polygon", "star", "spiral"]),
            only(spec("spiral-direction", "Direction", ParamType::String, text("cw"), None, choice(&[("cw", "Clockwise"), ("ccw", "Counter-clockwise")])), &["spiral"]),
            only(check("enable-fill", "Fill", true), &CLOSED),
            check("enable-stroke", "Stroke", true),
            only(spec("fill-style", "Fill with", ParamType::String, text("color"), None, choice(&[("color", "Solid color"), ("pattern", "Pattern")])), &CLOSED),
            only(spec("fill-color", "Fill color", ParamType::Color, Value::Color(WHITE), None, OptionWidget::ColorPicker), &CLOSED),
            stroked(spec("stroke-style", "Stroke with", ParamType::String, text("color"), None, choice(&[("color", "Solid color"), ("pattern", "Pattern")]))),
            stroked(spec("stroke-color", "Stroke color", ParamType::Color, Value::Color(BLACK), None, OptionWidget::ColorPicker)),
            number("stroke-width", "Stroke width", 6.0, (0.0, 2000.0)),
            stroked(spec("cap-style", "Cap style", ParamType::String, text("butt"), None, choice(&[("butt", "Butt"), ("round", "Round"), ("square", "Square")]))),
            stroked(spec("join-style", "Join style", ParamType::String, text("miter"), None, choice(&[("miter", "Miter"), ("round", "Round"), ("bevel", "Bevel")]))),
            stroked(number("miter-limit", "Miter limit", 10.0, (0.0, 100.0))),
            stroked(spec("dash-pattern", "Dash pattern", ParamType::String, text(crate::DASH_PRESETS[0].0), None, choice(&dash_choices()))),
            {
                let mut custom = spec("dash-custom", "Dashes", ParamType::String, text("7 2 1 2"), None, OptionWidget::Text);
                custom.when = vec![("enable-stroke".into(), vec![Value::Bool(true)]), ("dash-pattern".into(), vec![text(CUSTOM_DASH)])];
                custom
            },
            stroked(number("dash-offset", "Dash offset", 0.0, (0.0, 2000.0))),
        ],
        traits: ToolTraits::default(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Line,
    Rectangle,
    Ellipse,
    Polygon,
    Star,
    Spiral,
}

impl Shape {
    fn label(self) -> &'static str {
        match self {
            Shape::Line => "Line",
            Shape::Rectangle => "Rectangle",
            Shape::Ellipse => "Ellipse",
            Shape::Polygon => "Polygon",
            Shape::Star => "Star",
            Shape::Spiral => "Spiral",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub shape: Shape,
    pub fixed_aspect: bool,
    pub from_center: bool,
    pub sides: u32,
    /// GIMP `spiral-direction`: 1 clockwise, -1 counter-clockwise.
    pub direction: f32,
}

type Point = (f32, f32);

fn straight(points: &[Point], closed: bool) -> PathStroke {
    PathStroke { nodes: points.iter().map(|&p| PathNode::corner(p)).collect(), closed }
}

/// Appends the arc of the circle around `c` from angle `a` over `sweep` radians as cubics of at most 90 degrees.
fn arc(nodes: &mut Vec<PathNode>, c: Point, r: (f32, f32), a: f32, sweep: f32) {
    let n = (sweep.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = sweep / n as f32;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let at = |t: f32| (c.0 + r.0 * t.cos(), c.1 + r.1 * t.sin());
    let tangent = |t: f32| (-r.0 * t.sin() * k, r.1 * t.cos() * k);
    for i in 0..n {
        let (t0, t1) = (a + step * i as f32, a + step * (i + 1) as f32);
        let (p, d0, q, d1) = (at(t0), tangent(t0), at(t1), tangent(t1));
        match nodes.last_mut() {
            Some(last) => last.handle_out = (p.0 + d0.0, p.1 + d0.1),
            None => nodes.push(PathNode { pos: p, handle_in: p, handle_out: (p.0 + d0.0, p.1 + d0.1) }),
        }
        nodes.push(PathNode { pos: q, handle_in: (q.0 - d1.0, q.1 - d1.1), handle_out: q });
    }
}

/// `gimp_shape_tool_create_spiral`: semicircle-like arcs between points alternating above and below the start, the
/// radius growing each time, then turned towards the pointer.
fn spiral(start: Point, current: Point, p: Params) -> PathStroke {
    let n = p.sides * 2;
    let radius = (start.0 - current.0).hypot(start.1 - current.1);
    let unit = radius / n as f32;
    let mut dir = -p.direction;
    let mut r = unit;
    let mut from = start;
    let mut nodes = Vec::new();
    for _ in 0..=n {
        let shift = r / 2.0 - unit / 2.0;
        let to = (start.0, start.1 - shift * dir);
        // SVG arc (rx = ry = r / 4, small arc, positive sweep), the radius grown to reach when it is too short.
        let (hx, hy) = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
        let half = hx.hypot(hy);
        if half > 1e-6 {
            let radius = (r / 4.0).max(half);
            let k = ((radius * radius - half * half).max(0.0)).sqrt() / half;
            let c = ((from.0 + to.0) / 2.0 + k * hy, (from.1 + to.1) / 2.0 - k * hx);
            let a = (from.1 - c.1).atan2(from.0 - c.0);
            let sweep = ((to.1 - c.1).atan2(to.0 - c.0) - a).rem_euclid(std::f32::consts::TAU);
            arc(&mut nodes, c, (radius, radius), a, sweep);
            from = to;
        }
        dir = -dir;
        r += unit;
    }
    let turn = (current.1 - start.1).atan2(current.0 - start.0) - std::f32::consts::FRAC_PI_2;
    let (sin, cos) = turn.sin_cos();
    let rotate = |q: Point| {
        let (x, y) = (q.0 - start.0, q.1 - start.1);
        (start.0 + cos * x - sin * y, start.1 + sin * x + cos * y)
    };
    for node in &mut nodes {
        *node = PathNode { pos: rotate(node.pos), handle_in: rotate(node.handle_in), handle_out: rotate(node.handle_out) };
    }
    PathStroke { nodes, closed: false }
}

/// The path of a drag from `start` to `current`.
pub fn outline(start: Point, current: Point, p: Params) -> PathStroke {
    let away = |from: f32, to: f32, by: f32| if to > from { by } else { -by };
    match p.shape {
        Shape::Line => straight(&[start, current], false),
        Shape::Rectangle => {
            let (mut x, mut y) = start;
            let mut far = current;
            if p.fixed_aspect {
                let side = (start.0 - current.0).abs().max((start.1 - current.1).abs());
                far = (start.0 + away(start.0, current.0, side), start.1 + away(start.1, current.1, side));
            }
            if p.from_center {
                let (rx, ry) = (((far.0 - x) / 2.0).abs(), ((far.1 - y) / 2.0).abs());
                (x, y) = (start.0 - rx, start.1 - ry);
                far = (x + rx * 2.0, y + ry * 2.0);
            }
            straight(&[(x, y), (far.0, y), far, (x, far.1)], true)
        }
        Shape::Ellipse => {
            let (mut rx, mut ry) = ((start.0 - current.0) / 2.0, (start.1 - current.1) / 2.0);
            let mut c = (start.0 - rx, start.1 - ry);
            if p.fixed_aspect {
                let r = rx.abs().max(ry.abs());
                (rx, ry) = (if rx > 0.0 { r } else { -r }, if ry > 0.0 { r } else { -r });
                c = (start.0 - rx, start.1 - ry);
            }
            if p.from_center {
                c = start;
            }
            let mut nodes = Vec::new();
            arc(&mut nodes, c, (rx.abs(), ry.abs()), 0.0, std::f32::consts::TAU);
            // The last node is the first again: hand its incoming handle over and close.
            if let Some(last) = nodes.pop() {
                nodes[0].handle_in = last.handle_in;
            }
            PathStroke { nodes, closed: true }
        }
        Shape::Polygon | Shape::Star => {
            let star = p.shape == Shape::Star;
            let n = p.sides * if star { 2 } else { 1 };
            let (rx, ry) = (current.0 - start.0, current.1 - start.1);
            let (radius, offset) = (rx.hypot(ry), ry.atan2(rx));
            let points: Vec<Point> = (0..n)
                .map(|i| {
                    let a = i as f32 * std::f32::consts::TAU / n as f32 + offset;
                    let r = if star { radius * (((i + 1) % 2) + 1) as f32 / 2.0 } else { radius };
                    (start.0 + r * a.cos(), start.1 + r * a.sin())
                })
                .collect();
            straight(&points, true)
        }
        Shape::Spiral => spiral(start, current, p),
    }
}

/// The curve as points, for the on-canvas preview.
fn flatten(s: &PathStroke) -> Vec<Point> {
    let n = s.nodes.len();
    let segments = if s.closed { n } else { n.saturating_sub(1) };
    let mut out: Vec<Point> = s.nodes.first().map(|a| a.pos).into_iter().collect();
    for i in 0..segments {
        let (a, b) = (s.nodes[i], s.nodes[(i + 1) % n]);
        if a.handle_out == a.pos && b.handle_in == b.pos {
            out.push(b.pos);
            continue;
        }
        out.extend((1..=12).map(|k| {
            let t = k as f32 / 12.0;
            let u = 1.0 - t;
            let mix = |p0: f32, p1: f32, p2: f32, p3: f32| u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
            (mix(a.pos.0, a.handle_out.0, b.handle_in.0, b.pos.0), mix(a.pos.1, a.handle_out.1, b.handle_in.1, b.pos.1))
        }));
    }
    out
}

fn params(env: &ToolEnv) -> Params {
    let o = env.options;
    let shape = match o.get("shape-type") {
        Some(Value::String(s)) => match s.as_str() {
            "rectangle" => Shape::Rectangle,
            "ellipse" => Shape::Ellipse,
            "polygon" => Shape::Polygon,
            "star" => Shape::Star,
            "spiral" => Shape::Spiral,
            _ => Shape::Line,
        },
        _ => Shape::Line,
    };
    Params {
        shape,
        fixed_aspect: o.bool("fixed-aspect-ratio").unwrap_or(false),
        from_center: o.bool("expand-from-center").unwrap_or(false),
        sides: (o.float("number-of-sides").unwrap_or(3.0).round() as u32).clamp(3, 20),
        direction: if matches!(o.get("spiral-direction"), Some(Value::String(s)) if s == "ccw") { -1.0 } else { 1.0 },
    }
}

fn style(env: &ToolEnv) -> StrokeStyle {
    let o = env.options;
    let is = |name: &str, value: &str| matches!(o.get(name), Some(Value::String(s)) if s == value);
    StrokeStyle {
        pattern: env.pattern.filter(|_| is("stroke-style", "pattern")).cloned(),
        cap: if is("cap-style", "round") {
            StrokeCap::Round
        } else if is("cap-style", "square") {
            StrokeCap::Square
        } else {
            StrokeCap::Butt
        },
        join: if is("join-style", "round") {
            StrokeJoin::Round
        } else if is("join-style", "bevel") {
            StrokeJoin::Bevel
        } else {
            StrokeJoin::Miter
        },
        miter_limit: o.float("miter-limit").unwrap_or(10.0) as f32,
        dashes: match o.get("dash-custom") {
            // 長度以線寬為單位,實、虛交替。
            Some(Value::String(s)) if is("dash-pattern", CUSTOM_DASH) => s.split_whitespace().filter_map(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0).collect(),
            _ => crate::DASH_PRESETS.iter().find(|d| is("dash-pattern", d.0)).map(|d| d.1.to_vec()).unwrap_or_default(),
        },
        dash_offset: o.float("dash-offset").unwrap_or(0.0) as f32 / o.float("stroke-width").unwrap_or(6.0).max(0.01) as f32,
    }
}

fn color(env: &ToolEnv, name: &str, default: gimp_engine::Rgba) -> gimp_engine::Rgba {
    match env.options.get(name) {
        Some(Value::Color(c)) => *c,
        _ => default,
    }
}

fn command(start: Point, current: Point, env: &ToolEnv) -> Option<Command> {
    let p = params(env);
    let o = env.options;
    let layer = env.active_layer?;
    let on_layer = o.bool("draw-on-layers").unwrap_or(false);
    let open = matches!(p.shape, Shape::Line | Shape::Spiral);
    let fill = (o.bool("enable-fill").unwrap_or(true) && !open).then(|| color(env, "fill-color", WHITE));
    // With neither there would be nothing to see, so the outline is drawn on a raster layer, as GIMP does; a vector
    // layer follows the switches.
    let stroked = o.bool("enable-stroke").unwrap_or(true) || (on_layer && fill.is_none());
    let width = o.float("stroke-width").unwrap_or(6.0) as f32;
    Some(Command::DrawShape {
        doc: env.doc,
        layer,
        new_layer: (!on_layer).then(|| p.shape.label().into()),
        strokes: vec![outline(start, current, p)],
        fallback: p.shape.label().into(),
        fill,
        fill_pattern: env.pattern.filter(|_| matches!(o.get("fill-style"), Some(Value::String(s)) if s == "pattern")).cloned(),
        stroke: stroked.then(|| (color(env, "stroke-color", BLACK), width, style(env))),
    })
}

pub struct ShapeTool {
    info: ToolInfo,
    start: Option<Point>,
}

impl ShapeTool {
    pub fn new() -> Self {
        Self { info: shape_info(), start: None }
    }

    fn end(&mut self) -> ToolOutput {
        self.start = None;
        ToolOutput::none().with_overlay(Overlay::empty())
    }
}

impl Default for ShapeTool {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for ShapeTool {
    fn info(&self) -> &ToolInfo {
        &self.info
    }

    fn busy(&self) -> bool {
        self.start.is_some()
    }

    fn control(&mut self, _: ControlAction, _: ControlReason, _: &ToolEnv) -> ToolOutput {
        self.end()
    }

    fn pointer(&mut self, e: &PointerEvent, env: &ToolEnv) -> ToolOutput {
        match (e.phase, self.start) {
            (PointerPhase::Down, _) => {
                if env.active_layer.is_none() {
                    return ToolOutput::action(Action::Message("No active layer".into()));
                }
                self.start = Some(e.pos);
                ToolOutput { cursor: Some(CursorHint::Crosshair), ..Default::default() }
            }
            (PointerPhase::Move, Some(start)) => {
                let stroke = outline(start, e.pos, params(env));
                let shapes = vec![(OverlayStyle::Rubber, OverlayShape::Polyline { points: flatten(&stroke), closed: false })];
                ToolOutput::none().with_overlay(Overlay { shapes })
            }
            (PointerPhase::Up, Some(start)) => {
                let mut out = self.end();
                // A click without a drag draws nothing.
                if start != e.pos {
                    out.actions.extend(command(start, e.pos, env).map(Action::Execute));
                }
                out
            }
            (PointerPhase::Cancel, _) => self.end(),
            _ => ToolOutput::none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(shape: Shape) -> Params {
        Params { shape, fixed_aspect: false, from_center: false, sides: 3, direction: 1.0 }
    }

    fn points(s: &PathStroke) -> Vec<Point> {
        s.nodes.iter().map(|n| n.pos).collect()
    }

    #[test]
    fn rectangles_and_ellipses_follow_gimps_corner_and_center_rules() {
        let square = outline((10.0, 10.0), (30.0, 0.0), Params { fixed_aspect: true, ..p(Shape::Rectangle) });
        assert_eq!(points(&square), [(10.0, 10.0), (30.0, 10.0), (30.0, -10.0), (10.0, -10.0)]);
        // 從中心展開:大小照拖曳,中心是起點。
        let centred = outline((10.0, 10.0), (30.0, 20.0), Params { from_center: true, ..p(Shape::Rectangle) });
        assert_eq!(points(&centred), [(0.0, 5.0), (20.0, 5.0), (20.0, 15.0), (0.0, 15.0)]);
        let ellipse = outline((0.0, 0.0), (20.0, 10.0), p(Shape::Ellipse));
        assert_eq!(ellipse.nodes.len(), 4);
        assert_eq!(ellipse.nodes[0].pos, (20.0, 5.0));
    }

    #[test]
    fn polygons_point_at_the_pointer_and_stars_alternate_radii() {
        let t = outline((0.0, 0.0), (10.0, 0.0), p(Shape::Polygon));
        assert_eq!((t.nodes.len(), t.nodes[0].pos, t.closed), (3, (10.0, 0.0), true));
        let s = outline((0.0, 0.0), (10.0, 0.0), p(Shape::Star));
        let radii: Vec<f32> = s.nodes.iter().map(|n| n.pos.0.hypot(n.pos.1).round()).collect();
        assert_eq!(radii, [10.0, 5.0, 10.0, 5.0, 10.0, 5.0]);
    }

    #[test]
    fn a_spiral_starts_at_the_press_and_is_open() {
        let s = outline((0.0, 0.0), (0.0, 30.0), p(Shape::Spiral));
        assert!(!s.closed);
        let first = s.nodes[0].pos;
        assert!(first.0.abs() < 1e-4 && first.1.abs() < 1e-4, "{first:?}");
        // 最後一段的端點:n = 6,半徑 30,位移 6 × 5 / 2 = 15。
        let last = s.nodes.last().unwrap().pos;
        assert!(last.0.abs() < 1e-3 && (last.1.abs() - 15.0).abs() < 1e-3, "{last:?}");
    }
}
