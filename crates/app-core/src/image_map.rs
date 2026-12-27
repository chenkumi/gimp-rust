//! Filters > Web > Image Map:影像地圖編輯器的狀態與檔案格式(與 UI 框架無關)。
//! 輸出照 GIMP `plug-ins/imagemap`(`imap_main.c` 的 `save_as_csim` / `save_as_cern` / `save_as_ncsa`、各形狀的
//! `write_*`,GPL-3.0-or-later)。未對齊:沒有格線與參考線產生器、區域的 JavaScript 事件欄、多步復原;
//! 讀檔只認本檔寫出的欄位。

use gimp_engine::{PathInfo, Size};

use crate::gfig::distance_to;

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rect { x0: i32, y0: i32, x1: i32, y1: i32 },
    Circle { x: i32, y: i32, r: i32 },
    Poly(Vec<(i32, i32)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub shape: Shape,
    pub url: String,
    pub alt: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapFormat {
    Csim,
    Cern,
    Ncsa,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Rect,
    Circle,
    Poly,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    Create,
    Handle(usize),
    Move((i32, i32)),
}

#[derive(Clone, Debug, Default)]
pub struct ImageMap {
    pub areas: Vec<Area>,
    pub default_url: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub selected: Option<usize>,
    pub creating: bool,
    drag: Option<Drag>,
}

impl Shape {
    pub fn outline(&self) -> Vec<(f32, f32)> {
        match self {
            Shape::Rect { x0, y0, x1, y1 } => vec![(*x0, *y0), (*x1, *y0), (*x1, *y1), (*x0, *y1)].into_iter().map(|p| (p.0 as f32, p.1 as f32)).collect(),
            Shape::Circle { x, y, r } => (0..72).map(|i| { let a = i as f32 * std::f32::consts::TAU / 72.0; (*x as f32 + *r as f32 * a.cos(), *y as f32 + *r as f32 * a.sin()) }).collect(),
            Shape::Poly(p) => p.iter().map(|p| (p.0 as f32, p.1 as f32)).collect(),
        }
    }

    pub fn handles(&self) -> Vec<(i32, i32)> {
        match self {
            Shape::Rect { x0, y0, x1, y1 } => vec![(*x0, *y0), (*x1, *y0), (*x1, *y1), (*x0, *y1)],
            Shape::Circle { x, y, r } => vec![(x + r, *y)],
            Shape::Poly(p) => p.clone(),
        }
    }

    fn move_handle(&mut self, k: usize, at: (i32, i32)) {
        match self {
            Shape::Rect { x0, y0, x1, y1 } => {
                *(if k == 0 || k == 3 { x0 } else { x1 }) = at.0;
                *(if k < 2 { y0 } else { y1 }) = at.1;
            }
            Shape::Circle { x, y, r } => *r = f64::from(at.0 - *x).hypot(f64::from(at.1 - *y)).round() as i32,
            Shape::Poly(p) => p[k] = at,
        }
    }

    fn translate(&mut self, d: (i32, i32)) {
        match self {
            Shape::Rect { x0, y0, x1, y1 } => (*x0, *y0, *x1, *y1) = (*x0 + d.0, *y0 + d.1, *x1 + d.0, *y1 + d.1),
            Shape::Circle { x, y, .. } => (*x, *y) = (*x + d.0, *y + d.1),
            Shape::Poly(p) => p.iter_mut().for_each(|q| *q = (q.0 + d.0, q.1 + d.1)),
        }
    }

    /// 矩形的角排好順序。
    fn normalize(&mut self) {
        if let Shape::Rect { x0, y0, x1, y1 } = self {
            (*x0, *x1) = ((*x0).min(*x1), (*x0).max(*x1));
            (*y0, *y1) = ((*y0).min(*y1), (*y0).max(*y1));
        }
    }

    fn empty(&self) -> bool {
        match self {
            Shape::Rect { x0, y0, x1, y1 } => x0 == x1 || y0 == y1,
            Shape::Circle { r, .. } => *r == 0,
            Shape::Poly(p) => p.len() < 3,
        }
    }
}

impl ImageMap {
    pub fn press(&mut self, at: (i32, i32), tool: Tool, reach: f32) {
        if tool == Tool::Select {
            self.finish();
            let near = |q: (i32, i32)| f64::from(q.0 - at.0).hypot(f64::from(q.1 - at.1)) as f32 <= reach;
            let handle = self.areas.iter().enumerate().rev().find_map(|(i, a)| a.shape.handles().into_iter().position(near).map(|k| (i, k)));
            if let Some((i, k)) = handle {
                (self.selected, self.drag) = (Some(i), Some(Drag::Handle(k)));
                return;
            }
            let p = (at.0 as f32, at.1 as f32);
            let hit = self.areas.iter().rposition(|a| {
                distance_to(&a.shape.outline(), true, p) <= reach || inside(&a.shape.outline(), p)
            });
            self.selected = hit;
            self.drag = hit.map(|_| Drag::Move(at));
            return;
        }
        if tool == Tool::Poly && self.creating {
            if let Some(Area { shape: Shape::Poly(p), .. }) = self.areas.last_mut() {
                p.push(at);
            }
        } else {
            self.finish();
            let shape = match tool {
                Tool::Rect => Shape::Rect { x0: at.0, y0: at.1, x1: at.0, y1: at.1 },
                Tool::Circle => Shape::Circle { x: at.0, y: at.1, r: 0 },
                _ => Shape::Poly(vec![at]),
            };
            self.areas.push(Area { shape, url: String::new(), alt: String::new() });
            self.creating = tool == Tool::Poly;
        }
        self.selected = Some(self.areas.len() - 1);
        self.drag = Some(Drag::Create);
    }

    pub fn drag_to(&mut self, at: (i32, i32)) {
        let Some(area) = self.selected.and_then(|i| self.areas.get_mut(i)) else { return };
        match self.drag {
            Some(Drag::Handle(k)) => area.shape.move_handle(k, at),
            Some(Drag::Move(from)) => {
                area.shape.translate((at.0 - from.0, at.1 - from.1));
                self.drag = Some(Drag::Move(at));
            }
            Some(Drag::Create) => match &mut area.shape {
                Shape::Rect { x1, y1, .. } => (*x1, *y1) = at,
                s @ Shape::Circle { .. } => s.move_handle(0, at),
                Shape::Poly(_) => {}
            },
            None => {}
        }
    }

    pub fn release(&mut self) {
        if let Some(a) = self.selected.and_then(|i| self.areas.get_mut(i)) {
            a.shape.normalize();
        }
        if self.drag == Some(Drag::Create) && !self.creating && self.areas.last().is_some_and(|a| a.shape.empty()) {
            self.areas.pop();
            self.selected = None;
        }
        self.drag = None;
    }

    pub fn finish(&mut self) {
        if std::mem::take(&mut self.creating) && self.areas.last().is_some_and(|a| a.shape.empty()) {
            self.areas.pop();
            self.selected = None;
        }
    }

    pub fn delete_selected(&mut self) {
        self.creating = false;
        self.drag = None;
        if let Some(i) = self.selected.take().filter(|&i| i < self.areas.len()) {
            self.areas.remove(i);
        }
    }

    /// 清單順序(重疊時前面的優先)。
    pub fn move_selected(&mut self, up: bool) {
        self.finish();
        let Some(i) = self.selected else { return };
        let to = if up { i.saturating_sub(1) } else { (i + 1).min(self.areas.len().saturating_sub(1)) };
        self.areas.swap(i, to);
        self.selected = Some(to);
    }

    /// 每個路徑筆劃是一個區域,路徑名稱是網址;直角矩形成為 `rect`,其餘攤平成多邊形。
    pub fn add_paths(&mut self, paths: &[PathInfo]) {
        for path in paths {
            for stroke in &path.strokes {
                let mut p: Vec<(i32, i32)> = stroke.flatten().iter().map(|p| (p.0.round() as i32, p.1.round() as i32)).collect();
                p.dedup();
                if p.len() > 1 && p.first() == p.last() {
                    p.pop();
                }
                if p.len() < 3 {
                    continue;
                }
                let straight = stroke.nodes.iter().all(|n| n.handle_in == n.pos && n.handle_out == n.pos);
                let rect = straight && p.len() == 4 && (0..4).all(|i| p[i].0 == p[(i + 1) % 4].0 || p[i].1 == p[(i + 1) % 4].1);
                let shape = if rect {
                    let mut s = Shape::Rect { x0: p[0].0, y0: p[0].1, x1: p[2].0, y1: p[2].1 };
                    s.normalize();
                    s
                } else {
                    Shape::Poly(p)
                };
                self.areas.push(Area { shape, url: path.name.clone(), alt: String::new() });
            }
        }
    }

    pub fn write(&self, format: MapFormat, image_name: &str, size: Size) -> String {
        let title = if self.title.is_empty() { image_name.rsplit_once('.').map_or(image_name, |p| p.0) } else { &self.title };
        let mut out = String::new();
        // 註解行:CSIM 用 HTML 註解,其餘以 `#$` 開頭。
        let comment = |out: &mut String, key: &str, value: &str| {
            if !value.is_empty() {
                *out += &match format {
                    MapFormat::Csim => format!("<!-- #${key}:{} -->\n", value.replace("--", "- -")),
                    _ => format!("#${key}:{value}\n"),
                };
            }
        };
        if format == MapFormat::Csim {
            out += &format!("<img src=\"{}\" width=\"{}\" height=\"{}\" border=\"0\" usemap=\"#{}\" />\n\n<map name=\"{}\">\n", escape(image_name), size.w, size.h, escape(title), escape(title));
        }
        comment(&mut out, "-", "Image map file");
        comment(&mut out, "TITLE", title);
        comment(&mut out, "AUTHOR", &self.author);
        comment(&mut out, "FORMAT", match format { MapFormat::Csim => "", MapFormat::Cern => "cern", MapFormat::Ncsa => "ncsa" });
        self.description.lines().for_each(|l| comment(&mut out, "DESCRIPTION", l));
        if format != MapFormat::Csim && !self.default_url.is_empty() {
            out += &format!("default {}\n", self.default_url);
        }
        for area in &self.areas {
            let url = &area.url;
            let list = |p: &[(i32, i32)], f: &dyn Fn(&(i32, i32)) -> String, sep: &str| p.iter().map(f).collect::<Vec<_>>().join(sep);
            out += &match format {
                MapFormat::Csim => {
                    let (shape, coords) = match &area.shape {
                        Shape::Rect { x0, y0, x1, y1 } => ("rect", format!("{x0},{y0},{x1},{y1}")),
                        Shape::Circle { x, y, r } => ("circle", format!("{x},{y},{r}")),
                        Shape::Poly(p) => ("poly", list(p, &|q| format!("{},{}", q.0, q.1), ",")),
                    };
                    format!("<area shape=\"{shape}\" coords=\"{coords}\" alt=\"{}\" href=\"{}\" />", escape(&area.alt), escape(url))
                }
                MapFormat::Cern => match &area.shape {
                    Shape::Rect { x0, y0, x1, y1 } => format!("rect ({x0},{y0}) ({x1},{y1}) {url}"),
                    Shape::Circle { x, y, r } => format!("circ ({x},{y}) {r} {url}"),
                    Shape::Poly(p) => format!("poly {} ({},{}) {url}", list(p, &|q| format!("({},{})", q.0, q.1), " "), p[0].0, p[0].1),
                },
                MapFormat::Ncsa => match &area.shape {
                    Shape::Rect { x0, y0, x1, y1 } => format!("rect {url} {x0},{y0} {x1},{y1}"),
                    Shape::Circle { x, y, r } => format!("circle {url} {x},{y} {x},{}", y + r),
                    Shape::Poly(p) => format!("poly {url} {} {},{}", list(p, &|q| format!("{},{}", q.0, q.1), " "), p[0].0, p[0].1),
                },
            };
            out.push('\n');
        }
        if format == MapFormat::Csim {
            if !self.default_url.is_empty() {
                out += &format!("<area shape=\"default\" href=\"{}\" />\n", escape(&self.default_url));
            }
            out += "</map>\n";
        }
        out
    }

    /// 讀回三種格式(依內容判斷)。
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut map = ImageMap::default();
        let csim = text.contains("<map");
        let numbers = |s: &str| s.split(|c: char| !(c.is_ascii_digit() || c == '-')).filter_map(|v| v.parse::<i32>().ok()).collect::<Vec<_>>();
        let pairs = |v: &[i32]| v.chunks_exact(2).map(|c| (c[0], c[1])).collect::<Vec<_>>();
        let poly = |mut p: Vec<(i32, i32)>| {
            if p.len() > 1 && p.first() == p.last() {
                p.pop();
            }
            (p.len() >= 3).then_some(Shape::Poly(p))
        };
        for line in text.lines().map(str::trim) {
            if let Some(rest) = line.strip_prefix("<!-- #$").and_then(|l| l.strip_suffix("-->")).or_else(|| line.strip_prefix("#$")) {
                let (key, value) = rest.split_once(':').unwrap_or((rest, ""));
                let value = value.trim().to_owned();
                match key {
                    "TITLE" => map.title = value,
                    "AUTHOR" => map.author = value,
                    "DESCRIPTION" => map.description = if map.description.is_empty() { value } else { format!("{}\n{value}", map.description) },
                    _ => {}
                }
                continue;
            }
            let area = if csim {
                let Some(body) = line.strip_prefix("<area ") else { continue };
                let attribute = |name: &str| body.split_once(&format!("{name}=\"")).and_then(|(_, r)| r.split_once('"')).map(|(v, _)| unescape(v)).unwrap_or_default();
                if attribute("shape") == "default" {
                    map.default_url = attribute("href");
                    continue;
                }
                let v = numbers(&attribute("coords"));
                let shape = match (attribute("shape").as_str(), v.as_slice()) {
                    ("rect", &[x0, y0, x1, y1]) => Some(Shape::Rect { x0, y0, x1, y1 }),
                    ("circle", &[x, y, r]) => Some(Shape::Circle { x, y, r }),
                    ("poly", v) => poly(pairs(v)),
                    _ => None,
                };
                shape.map(|shape| Area { shape, url: attribute("href"), alt: attribute("alt") })
            } else {
                let mut words: Vec<&str> = line.split_whitespace().collect();
                if words.len() < 2 {
                    continue;
                }
                let kind = words.remove(0);
                if kind == "default" {
                    map.default_url = words[0].to_owned();
                    continue;
                }
                // CERN 的座標帶括號,網址在最後;NCSA 的網址在前面。
                let cern = words[0].starts_with('(');
                let url = if cern { words.pop() } else { Some(words.remove(0)) }.unwrap_or("").to_owned();
                let v = numbers(&words.join(" "));
                let shape = match (kind, v.as_slice()) {
                    ("rect", &[x0, y0, x1, y1]) => Some(Shape::Rect { x0, y0, x1, y1 }),
                    ("circ", &[x, y, r]) => Some(Shape::Circle { x, y, r }),
                    ("circle", &[x, y, ex, ey]) => Some(Shape::Circle { x, y, r: f64::from(ex - x).hypot(f64::from(ey - y)).round() as i32 }),
                    ("poly", v) => poly(pairs(v)),
                    _ => None,
                };
                shape.map(|shape| Area { shape, url, alt: String::new() })
            };
            map.areas.extend(area);
        }
        if map.areas.is_empty() && map.default_url.is_empty() && !csim {
            return Err("not an image map file".into());
        }
        Ok(map)
    }
}

/// 點在多邊形內(even-odd)。
pub(crate) fn inside(points: &[(f32, f32)], p: (f32, f32)) -> bool {
    let n = points.len();
    (0..n).filter(|&i| {
        let (a, b) = (points[i], points[(i + 1) % n]);
        (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0)
    })
    .count() % 2 == 1
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_areas_and_read_back_every_format() {
        let mut m = ImageMap::default();
        m.press((30, 20), Tool::Rect, 4.0);
        m.drag_to((10, 5));
        m.release();
        m.press((50, 50), Tool::Circle, 4.0);
        m.drag_to((60, 50));
        m.release();
        for p in [(0, 0), (20, 0), (10, 10)] {
            m.press(p, Tool::Poly, 4.0);
            m.release();
        }
        m.finish();
        m.areas.iter_mut().for_each(|a| a.url = "a.html".into());
        m.default_url = "d.html".into();
        m.title = "t".into();
        assert_eq!(m.areas[0].shape, Shape::Rect { x0: 10, y0: 5, x1: 30, y1: 20 });
        for format in [MapFormat::Csim, MapFormat::Cern, MapFormat::Ncsa] {
            let back = ImageMap::parse(&m.write(format, "x.png", Size { w: 100, h: 100 })).unwrap();
            assert_eq!((&back.areas, &back.default_url, &back.title), (&m.areas, &m.default_url, &m.title), "{format:?}");
        }
    }
}
