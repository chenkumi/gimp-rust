//! Filters > Render > Gfig:幾何圖形編輯器的狀態(與 UI 框架無關)。
//! 物件種類、控制點的意義與星形 / 螺線 / 貝茲的幾何照 GIMP `plug-ins/gfig`(`gfig-star.c`、`gfig-spiral.c`、
//! `gfig-bezier.c`、`gfig-dobject.c`,GPL-3.0-or-later);存檔是 `GFIG Version 0.2`。
//! 未對齊:格線只有直角(沒有極座標與等角);樣式只有描邊色、線寬、填色(沒有筆刷、圖樣、漸層填色、沿筆劃的漸層);
//! 沒有物件複製 / 合併多張圖、控制點增刪;讀 GIMP 存的檔時只取幾何與顏色。

use gimp_engine::Rgba;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Line,
    Rectangle,
    Circle,
    Ellipse,
    Arc,
    Poly,
    Star,
    Spiral,
    Bezier,
}

impl Kind {
    pub const ALL: [Kind; 9] = [Kind::Line, Kind::Rectangle, Kind::Circle, Kind::Ellipse, Kind::Arc, Kind::Poly, Kind::Star, Kind::Spiral, Kind::Bezier];

    pub fn label(self) -> &'static str {
        ["Line", "Rectangle", "Circle", "Ellipse", "Arc", "Polygon", "Star", "Spiral", "Bezier"][self as usize]
    }

    /// `.gfig` 裡的標籤名。
    fn tag(self) -> &'static str {
        ["LINE", "RECTANGLE", "CIRCLE", "ELLIPSE", "ARC", "POLY", "STAR", "SPIRAL", "BEZIER"][self as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub stroke: Option<Rgba>,
    pub width: f32,
    pub fill: Option<Rgba>,
}

impl Default for Style {
    fn default() -> Self {
        Self { stroke: Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }), width: 2.0, fill: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub kind: Kind,
    pub points: Vec<(i32, i32)>,
    /// 多邊形邊數、星形尖數、螺線圈數(負值反向);貝茲 1 = 封閉。
    pub extra: i32,
    pub style: Style,
}

fn length(a: (i32, i32), b: (i32, i32)) -> f64 {
    f64::from(a.0 - b.0).hypot(f64::from(a.1 - b.1))
}

fn angle(a: (i32, i32), b: (i32, i32)) -> f64 {
    f64::from(b.1 - a.1).atan2(f64::from(b.0 - a.0))
}

/// 通過三點的圓;共線時沒有。
fn circle_through(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> Option<((f64, f64), f64)> {
    let d = 2.0 * (a.0 * (b.1 - c.1) + b.0 * (c.1 - a.1) + c.0 * (a.1 - b.1));
    if d.abs() < 1e-9 {
        return None;
    }
    let sq = |p: (f64, f64)| p.0 * p.0 + p.1 * p.1;
    let x = (sq(a) * (b.1 - c.1) + sq(b) * (c.1 - a.1) + sq(c) * (a.1 - b.1)) / d;
    let y = (sq(a) * (c.0 - b.0) + sq(b) * (a.0 - c.0) + sq(c) * (b.0 - a.0)) / d;
    Some(((x, y), (a.0 - x).hypot(a.1 - y)))
}

impl Object {
    /// 攤平的外框(影像座標)與是否封閉。
    pub fn outline(&self) -> (Vec<(f32, f32)>, bool) {
        use std::f64::consts::{PI, TAU};
        let p = &self.points;
        let f = |q: (i32, i32)| (q.0 as f32, q.1 as f32);
        let ring = |c: (f64, f64), rx: f64, ry: f64| {
            let steps = ((rx.max(ry) * TAU / 4.0).ceil() as usize).clamp(24, 720);
            (0..steps).map(|i| { let a = i as f64 * TAU / steps as f64; ((c.0 + rx * a.cos()) as f32, (c.1 + ry * a.sin()) as f32) }).collect::<Vec<_>>()
        };
        if p.len() < 2 {
            return (p.iter().map(|&q| f(q)).collect(), false);
        }
        let (o, e) = (p[0], p[1]);
        let centre = (f64::from(o.0), f64::from(o.1));
        match self.kind {
            Kind::Line => (p.iter().map(|&q| f(q)).collect(), false),
            Kind::Rectangle => (vec![f(o), f((e.0, o.1)), f(e), f((o.0, e.1))], true),
            Kind::Circle => (ring(centre, length(o, e), length(o, e)), true),
            Kind::Ellipse => (ring(centre, f64::from((o.0 - e.0).abs()), f64::from((o.1 - e.1).abs())), true),
            Kind::Poly => {
                let (n, r, a) = (self.extra.clamp(3, 200), length(o, e), angle(o, e));
                ((0..n).map(|i| { let t = a + f64::from(i) * TAU / f64::from(n); ((centre.0 + r * t.cos()) as f32, (centre.1 + r * t.sin()) as f32) }).collect(), true)
            }
            Kind::Star => {
                // 控制點:中心、外半徑(決定起始角)、內半徑。
                let (n, outer, a) = (self.extra.clamp(3, 200), length(o, e), angle(o, e));
                let inner = p.get(2).map_or(outer / 2.0, |&q| length(o, q));
                ((0..2 * n).map(|i| { let (t, r) = (a + f64::from(i) * PI / f64::from(n), if i % 2 == 1 { inner } else { outer }); ((centre.0 + r * t.cos()) as f32, (centre.1 + r * t.sin()) as f32) }).collect(), true)
            }
            Kind::Spiral => {
                let turns = if self.extra == 0 { 4 } else { self.extra.clamp(-100, 100) };
                let (radius, mut offset, clockwise) = (length(o, e), angle(o, e), f64::from(turns.signum()));
                if offset < 0.0 {
                    offset += TAU;
                }
                let constant = radius / (f64::from(turns) * TAU + offset);
                let grid = TAU / 180.0;
                let steps = (turns.abs() * 180 + turns.signum() * (offset / grid).round() as i32).max(1);
                ((0..=steps).map(|i| { let t = f64::from(i) * grid; ((centre.0 + constant * t * t.cos() * clockwise) as f32, (centre.1 + constant * t * t.sin()) as f32) }).collect(), false)
            }
            Kind::Arc => {
                let g = |q: (i32, i32)| (f64::from(q.0), f64::from(q.1));
                let Some(((cx, cy), r)) = p.get(2).and_then(|&third| circle_through(g(o), g(e), g(third))) else {
                    return (p.iter().map(|&q| f(q)).collect(), false);
                };
                // 從第一點經第二點到第三點的那一側。
                let at = |q: (i32, i32)| (f64::from(q.1) - cy).atan2(f64::from(q.0) - cx);
                let (start, mid, end) = (at(o), at(e), at(p[2]));
                let turn = |a: f64| (a - start).rem_euclid(TAU);
                let sweep = if turn(mid) <= turn(end) { turn(end) } else { turn(end) - TAU };
                let steps = ((r * sweep.abs() / 4.0).ceil() as usize).clamp(8, 720);
                ((0..=steps).map(|i| { let a = start + sweep * i as f64 / steps as f64; ((cx + r * a.cos()) as f32, (cy + r * a.sin()) as f32) }).collect(), false)
            }
            Kind::Bezier => {
                // 全部的點是同一條高次貝茲曲線的控制點(de Casteljau)。
                let mut control: Vec<(f64, f64)> = p.iter().map(|&q| (f64::from(q.0), f64::from(q.1))).collect();
                let closed = self.extra != 0;
                if closed {
                    control.push(control[0]);
                }
                let steps = (control.len() * 24).min(960);
                let curve = (0..=steps).map(|i| {
                    let t = i as f64 / steps as f64;
                    let mut q = control.clone();
                    for level in (1..q.len()).rev() {
                        for k in 0..level {
                            q[k] = (q[k].0 * (1.0 - t) + q[k + 1].0 * t, q[k].1 * (1.0 - t) + q[k + 1].1 * t);
                        }
                    }
                    (q[0].0 as f32, q[0].1 as f32)
                });
                (curve.collect(), closed)
            }
        }
    }

    /// 只要兩個點的形狀(拖曳即建立)。
    fn two_point(kind: Kind) -> bool {
        matches!(kind, Kind::Rectangle | Kind::Circle | Kind::Ellipse | Kind::Poly | Kind::Spiral | Kind::Star)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// 正在拉出新物件的第二點。
    Create,
    Point(usize),
    Move((i32, i32)),
}

#[derive(Clone, Debug, Default)]
pub struct Figure {
    pub objects: Vec<Object>,
    pub selected: Option<usize>,
    /// 逐點建立中的折線 / 弧 / 貝茲(最後一個物件)。
    pub creating: bool,
    drag: Option<Drag>,
    /// 0 = 不吸附。
    pub snap: i32,
}

/// 點到折線的距離。
pub(crate) fn distance_to(points: &[(f32, f32)], closed: bool, p: (f32, f32)) -> f32 {
    let n = points.len();
    (0..n.saturating_sub(usize::from(!closed)))
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let t = if dx == 0.0 && dy == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0) };
            (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
        })
        .fold(f32::INFINITY, f32::min)
}

impl Figure {
    fn snapped(&self, p: (i32, i32)) -> (i32, i32) {
        if self.snap < 2 {
            return p;
        }
        let s = |v: i32| (v + self.snap / 2).div_euclid(self.snap) * self.snap;
        (s(p.0), s(p.1))
    }

    /// `tool = None` 是選取:抓控制點、拖整個物件。`reach` 是抓取距離(影像像素)。
    pub fn press(&mut self, at: (i32, i32), tool: Option<Kind>, extra: i32, style: Style, reach: f32) {
        let Some(kind) = tool else {
            self.finish();
            let near_point = self.objects.iter().enumerate().rev().find_map(|(i, o)| o.points.iter().position(|&q| length(q, at) as f32 <= reach).map(|k| (i, k)));
            if let Some((i, k)) = near_point {
                (self.selected, self.drag) = (Some(i), Some(Drag::Point(k)));
                return;
            }
            let hit = self.objects.iter().rposition(|o| {
                let (line, closed) = o.outline();
                distance_to(&line, closed, (at.0 as f32, at.1 as f32)) <= reach
            });
            self.selected = hit;
            self.drag = hit.map(|_| Drag::Move(at));
            return;
        };
        let at = self.snapped(at);
        if self.creating && self.objects.last().is_some_and(|o| o.kind == kind) {
            if let Some(o) = self.objects.last_mut() {
                o.points.push(at);
                self.creating = !(kind == Kind::Arc && o.points.len() >= 3);
            }
        } else {
            self.finish();
            self.objects.push(Object { kind, points: vec![at], extra, style });
            self.creating = !Object::two_point(kind);
        }
        self.selected = Some(self.objects.len() - 1);
        self.drag = Some(Drag::Create);
    }

    pub fn drag_to(&mut self, at: (i32, i32)) {
        let Some(i) = self.selected else { return };
        match self.drag {
            Some(Drag::Point(k)) => {
                let at = self.snapped(at);
                self.objects[i].points[k] = at;
            }
            Some(Drag::Move(from)) => {
                let (dx, dy) = (at.0 - from.0, at.1 - from.1);
                self.objects[i].points.iter_mut().for_each(|q| *q = (q.0 + dx, q.1 + dy));
                self.drag = Some(Drag::Move(at));
            }
            Some(Drag::Create) => {
                let at = self.snapped(at);
                let o = &mut self.objects[i];
                if Object::two_point(o.kind) {
                    o.points.truncate(1);
                    o.points.push(at);
                    if o.kind == Kind::Star {
                        let c = o.points[0];
                        o.points.push(((c.0 + at.0) / 2, (c.1 + at.1) / 2));
                    }
                }
            }
            None => {}
        }
    }

    pub fn release(&mut self, at: (i32, i32)) {
        if self.drag == Some(Drag::Create) {
            let at = self.snapped(at);
            if let Some(o) = self.objects.last_mut() {
                if Object::two_point(o.kind) {
                    // 只點一下沒有大小,丟掉。
                    if o.points.len() < 2 || o.points[0] == o.points[1] {
                        self.objects.pop();
                        self.selected = None;
                    }
                } else if o.points.len() == 1 && length(o.points[0], at) > 3.0 {
                    // 按住拖出第一段。
                    o.points.push(at);
                }
            }
        }
        self.drag = None;
    }

    /// 結束逐點建立;點不夠的丟掉。
    pub fn finish(&mut self) {
        if !std::mem::take(&mut self.creating) {
            return;
        }
        if self.objects.last().is_some_and(|o| o.points.len() < if o.kind == Kind::Arc { 3 } else { 2 }) {
            self.objects.pop();
            self.selected = None;
        }
    }

    pub fn delete_selected(&mut self) {
        self.creating = false;
        self.drag = None;
        if let Some(i) = self.selected.take().filter(|&i| i < self.objects.len()) {
            self.objects.remove(i);
        }
    }

    /// 選取的物件往上 / 往下移一層。
    pub fn raise_selected(&mut self, up: bool) {
        self.finish();
        let Some(i) = self.selected else { return };
        let to = if up { (i + 1).min(self.objects.len().saturating_sub(1)) } else { i.saturating_sub(1) };
        self.objects.swap(i, to);
        self.selected = Some(to);
    }

    pub fn save(&self) -> String {
        let color = |c: Rgba| format!("{} {} {} {}", c.r, c.g, c.b, c.a);
        let mut out = format!("GFIG Version 0.2\nName: First%20Gfig\nVersion: 0.500000\nObjCount: {}\n<OPTIONS>\nGridSpacing: {}\nGridType: RECT_GRID\nDrawGrid: FALSE\nSnap2Grid: {}\nLockOnGrid: FALSE\nShowControl: TRUE\n</OPTIONS>\n", self.objects.len(), if self.snap > 1 { self.snap } else { 30 }, if self.snap > 1 { "TRUE" } else { "FALSE" });
        for o in &self.objects {
            out += &format!("<{} >\n<Style object>\n", o.kind.tag());
            out += &format!("PaintType:       {}\nFillType:       {}\nLineWidth: {}\n", i32::from(o.style.stroke.is_some()), i32::from(o.style.fill.is_some()), o.style.width);
            if let Some(c) = o.style.stroke {
                out += &format!("Foreground: {}\n", color(c));
            }
            if let Some(c) = o.style.fill {
                out += &format!("Background: {}\n", color(c));
            }
            out += "</Style>\n";
            o.points.iter().for_each(|q| out += &format!("{} {}\n", q.0, q.1));
            if matches!(o.kind, Kind::Bezier | Kind::Poly | Kind::Spiral | Kind::Star) {
                out += &format!("<EXTRA>\n{}\n</EXTRA>\n", o.extra);
            }
            out += &format!("</{}>\n", o.kind.tag());
        }
        out
    }

    pub fn load(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().map(str::trim);
        if !lines.next().is_some_and(|l| l.starts_with("GFIG Version")) {
            return Err("not a Gfig file".into());
        }
        let mut figure = Figure::default();
        let mut object: Option<Object> = None;
        let (mut in_style, mut in_extra) = (false, false);
        let (mut paint, mut fill_type, mut foreground, mut background) = (1, 0, None, None);
        for line in lines {
            if let Some(o) = object.as_mut() {
                if line == format!("</{}>", o.kind.tag()) {
                    let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
                    o.style.stroke = (paint != 0).then(|| foreground.unwrap_or(black));
                    o.style.fill = (fill_type != 0).then(|| background.unwrap_or(black));
                    figure.objects.extend(object.take().filter(|o| !o.points.is_empty()));
                } else if line.starts_with("<Style") {
                    in_style = true;
                } else if line == "</Style>" {
                    in_style = false;
                } else if line == "<EXTRA>" || line == "</EXTRA>" {
                    in_extra = line == "<EXTRA>";
                } else if in_style {
                    let (key, value) = line.split_once(':').unwrap_or((line, ""));
                    let numbers: Vec<f32> = value.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                    let color = || (numbers.len() == 4).then(|| Rgba { r: numbers[0], g: numbers[1], b: numbers[2], a: numbers[3] });
                    match key {
                        "PaintType" => paint = numbers.first().map_or(1, |&v| v as i32),
                        "FillType" => fill_type = numbers.first().map_or(0, |&v| v as i32),
                        "LineWidth" => o.style.width = numbers.first().copied().unwrap_or(2.0),
                        "Foreground" => foreground = color(),
                        "Background" => background = color(),
                        _ => {}
                    }
                } else if in_extra {
                    o.extra = line.parse().map_err(|_| "bad extra value".to_owned())?;
                } else if let Some((x, y)) = line.split_once(' ') {
                    o.points.push((x.parse().map_err(|_| "bad point".to_owned())?, y.trim().parse().map_err(|_| "bad point".to_owned())?));
                }
            } else if line.starts_with('<') && !line.starts_with("</") {
                let name = line[1..].split([' ', '>']).next().unwrap_or("");
                if let Some(kind) = Kind::ALL.into_iter().find(|k| k.tag() == name) {
                    object = Some(Object { kind, points: Vec::new(), extra: 0, style: Style::default() });
                    (paint, fill_type, foreground, background) = (1, 0, None, None);
                } else {
                    // `<OPTIONS>` 與全域 `<Style …>`:整段略過。
                    in_style = false;
                }
            }
        }
        Ok(figure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creating_editing_and_saving() {
        let mut f = Figure::default();
        let style = Style::default();
        f.press((10, 10), Some(Kind::Rectangle), 0, style, 4.0);
        f.drag_to((30, 20));
        f.release((30, 20));
        // 只點一下不留物件。
        f.press((50, 50), Some(Kind::Circle), 0, style, 4.0);
        f.release((50, 50));
        assert_eq!(f.objects.len(), 1);
        // 弧要三點。
        for p in [(0, 10), (10, 0), (20, 10)] {
            f.press(p, Some(Kind::Arc), 0, style, 4.0);
            f.release(p);
        }
        assert!(!f.creating);
        let (arc, closed) = f.objects[1].outline();
        assert!(!closed && arc.iter().all(|p| p.1 <= 10.01), "upper half through the middle point");
        // 抓矩形的角拖動。
        f.press((30, 20), None, 0, style, 4.0);
        f.drag_to((40, 25));
        f.release((40, 25));
        assert_eq!(f.objects[0].points, [(10, 10), (40, 25)]);
        let again = Figure::load(&f.save()).unwrap();
        assert_eq!(again.objects, f.objects);
    }
}
