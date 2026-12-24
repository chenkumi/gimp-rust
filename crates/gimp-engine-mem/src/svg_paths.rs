//! 路徑的 SVG 匯出與匯入。
//!
//! 對照 `app/path/gimppath-export.c`(`gimp_path_export`、`_image_size`、`_path_data`)與 `gimppath-import.c`
//! (GPL-3.0-or-later)。匯入的圖形(rect / circle / ellipse / line / polyline / polygon)先寫成 path 資料再解析。
//! 未對齊:圓弧與二次曲線由 `svgtypes` 轉成三次曲線,控制點可能與 GIMP 的轉法差一點。

use gimp_engine::{EngineError, PathInfo, PathNode, PathStroke, Resolution, Result, Size, Unit};
use svgtypes::{SimplePathSegment, SimplifyingPathParser, Transform, ViewBox};

/// C 的 `%g`:6 位有效數字,去掉多餘的 0(影像尺寸用不到指數形式)。
fn g(v: f64) -> String {
    let digits = if v == 0.0 { 0 } else { v.abs().log10().floor() as i32 };
    let s = format!("{:.*}", (5 - digits).max(0) as usize, v);
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn path_data(strokes: &[PathStroke]) -> String {
    const NEWLINE: &str = "\n           ";
    let mut out = String::new();
    let mut closed = false;
    let p = |q: (f32, f32)| format!("{:.2},{:.2}", q.0, q.1);
    for s in strokes {
        if closed {
            out.push_str(NEWLINE);
        }
        closed = s.closed;
        let Some(first) = s.nodes.first() else { continue };
        out.push_str(&format!("M {}", p(first.pos)));
        let n = s.nodes.len();
        let segments = if closed { n } else { n - 1 };
        if segments > 0 {
            out.push_str(NEWLINE);
            out.push('C');
        }
        for i in 0..segments {
            if i > 0 {
                out.push_str(NEWLINE);
                out.push(' ');
            }
            let (a, b) = (s.nodes[i], s.nodes[(i + 1) % n]);
            out.push_str(&format!(" {} {} {}", p(a.handle_out), p(b.handle_in), p(b.pos)));
        }
        if closed && segments > 0 {
            out.push_str(" Z");
        }
    }
    out
}

pub fn export(size: Size, resolution: Resolution, unit: Unit, paths: &[PathInfo]) -> String {
    let (abbrev, per_inch) = match unit {
        Unit::Inch => ("in", 1.0),
        Unit::Millimeter => ("mm", 25.4),
        Unit::Point => ("pt", 72.0),
        Unit::Pica => ("pc", 6.0),
        _ => ("cm", 2.54),
    };
    let (w, h) = (size.w as f64 / resolution.x as f64 * per_inch, size.h as f64 / resolution.y as f64 * per_inch);
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"\n     xmlns:svg=\"http://www.w3.org/2000/svg\"\n     version=\"1.1\"\n     width=\"{}{abbrev}\" height=\"{}{abbrev}\"\n     viewBox=\"0 0 {} {}\">\n",
        g(w),
        g(h),
        size.w,
        size.h
    );
    for (i, path) in paths.iter().enumerate() {
        out.push_str(&format!(
            "  <path id=\"path{}\"\n        fill=\"none\" stroke=\"black\" stroke-width=\"1\"\n        d=\"{}\">\n        <title>{}</title>\n  </path>\n",
            i + 1,
            path_data(&path.strokes),
            escape(&path.name)
        ));
    }
    out.push_str("</svg>\n");
    out
}

/// `parse_svg_length`:沒有單位或 px 就是像素,百分比相對於 `reference`,其餘依解析度換算。
fn length(value: &str, reference: f64, resolution: f64) -> Option<f64> {
    let value = value.trim();
    let end = value.find(|c: char| c.is_ascii_alphabetic() || c == '%').filter(|&i| {
        // 指數的 e 屬於數字。
        !value[i..].starts_with(['e', 'E']) || !value[i + 1..].starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+')
    });
    let (number, unit) = value.split_at(end.unwrap_or(value.len()));
    let n: f64 = number.trim().parse().ok()?;
    Some(match unit.trim() {
        "" | "px" => n,
        "%" => n * reference / 100.0,
        "pt" => n * resolution / 72.0,
        "pc" => n * resolution / 6.0,
        "cm" => n * 10.0 * resolution / 25.4,
        "mm" => n * resolution / 25.4,
        "in" => n * resolution,
        _ => return None,
    })
}

struct Frame {
    matrix: Transform,
    width: f64,
    height: f64,
}

/// `a` 之後套 `b`(子元素的座標先經自己的矩陣,再經父層的)。
fn then(parent: Transform, child: Transform) -> Transform {
    let (p, c) = (parent, child);
    Transform {
        a: p.a * c.a + p.c * c.b,
        b: p.b * c.a + p.d * c.b,
        c: p.a * c.c + p.c * c.d,
        d: p.b * c.c + p.d * c.d,
        e: p.a * c.e + p.c * c.f + p.e,
        f: p.b * c.e + p.d * c.f + p.f,
    }
}

fn strokes(d: &str, m: Transform) -> Vec<PathStroke> {
    let at = |x: f64, y: f64| ((m.a * x + m.c * y + m.e) as f32, (m.b * x + m.d * y + m.f) as f32);
    let mut out: Vec<PathStroke> = Vec::new();
    let mut open: Option<PathStroke> = None;
    let mut last = (0.0, 0.0);
    let mut start = (0.0, 0.0);
    let flush = |open: &mut Option<PathStroke>, out: &mut Vec<PathStroke>| {
        if let Some(s) = open.take().filter(|s| !s.nodes.is_empty()) {
            out.push(s);
        }
    };
    // 解析到壞掉的地方就停,前面的保留。
    for seg in SimplifyingPathParser::from(d).map_while(std::result::Result::ok) {
        match seg {
            SimplePathSegment::MoveTo { x, y } => {
                flush(&mut open, &mut out);
                open = Some(PathStroke { nodes: vec![PathNode::corner(at(x, y))], closed: false });
                (last, start) = ((x, y), (x, y));
            }
            SimplePathSegment::ClosePath => {
                if let Some(s) = &mut open {
                    s.closed = true;
                    let n = s.nodes.len();
                    if n > 1 && s.nodes[n - 1].pos == s.nodes[0].pos {
                        let end = s.nodes.pop().expect("n > 1");
                        s.nodes[0].handle_in = end.handle_in;
                    }
                }
                flush(&mut open, &mut out);
                last = start;
            }
            _ => {
                // `Z` 之後直接畫線:從上一個子路徑的起點開新筆劃。
                let s = open.get_or_insert_with(|| PathStroke { nodes: vec![PathNode::corner(at(last.0, last.1))], closed: false });
                let (c1, c2, end) = match seg {
                    SimplePathSegment::LineTo { x, y } => (None, None, (x, y)),
                    SimplePathSegment::CurveTo { x1, y1, x2, y2, x, y } => (Some((x1, y1)), Some((x2, y2)), (x, y)),
                    SimplePathSegment::Quadratic { x1, y1, x, y } => {
                        let lift = |from: (f64, f64)| (from.0 + 2.0 / 3.0 * (x1 - from.0), from.1 + 2.0 / 3.0 * (y1 - from.1));
                        (Some(lift(last)), Some(lift((x, y))), (x, y))
                    }
                    SimplePathSegment::MoveTo { .. } | SimplePathSegment::ClosePath => unreachable!("handled above"),
                };
                if let (Some(c), Some(prev)) = (c1, s.nodes.last_mut()) {
                    prev.handle_out = at(c.0, c.1);
                }
                let pos = at(end.0, end.1);
                s.nodes.push(PathNode { pos, handle_in: c2.map_or(pos, |c| at(c.0, c.1)), handle_out: pos });
                last = end;
            }
        }
    }
    flush(&mut open, &mut out);
    out
}

/// 圖形元素寫成 path 資料;不畫的(尺寸不是正的)回 `None`。
fn shape(node: roxmltree::Node, f: &Frame, res: Resolution) -> Option<String> {
    let x = |name: &str| node.attribute(name).and_then(|v| length(v, f.width, res.x as f64));
    let y = |name: &str| node.attribute(name).and_then(|v| length(v, f.height, res.y as f64));
    let ellipse = |cx: f64, cy: f64, rx: f64, ry: f64| {
        (rx > 0.0 && ry > 0.0).then(|| format!("M {} {cy} A {rx} {ry} 0 0 1 {cx} {} A {rx} {ry} 0 0 1 {} {cy} A {rx} {ry} 0 0 1 {cx} {} A {rx} {ry} 0 0 1 {} {cy} Z", cx + rx, cy + ry, cx - rx, cy - ry, cx + rx))
    };
    match node.tag_name().name() {
        "path" => node.attribute("d").map(str::to_owned),
        "rect" => {
            let (px, py) = (x("x").unwrap_or(0.0), y("y").unwrap_or(0.0));
            let (w, h) = (x("width")?, y("height")?);
            let (mut rx, mut ry) = (x("rx").unwrap_or(0.0), y("ry").unwrap_or(0.0));
            if !(w > 0.0 && h > 0.0 && rx >= 0.0 && ry >= 0.0) {
                return None;
            }
            if rx == 0.0 {
                rx = ry;
            }
            if ry == 0.0 {
                ry = rx;
            }
            (rx, ry) = (rx.min(w / 2.0), ry.min(h / 2.0));
            if rx == 0.0 {
                return Some(format!("M {px} {py} H {} V {} H {px} Z", px + w, py + h));
            }
            let (r, b) = (px + w, py + h);
            Some(format!(
                "M {} {py} A {rx} {ry} 0 0 1 {r} {} L {r} {} A {rx} {ry} 0 0 1 {} {b} L {} {b} A {rx} {ry} 0 0 1 {px} {} L {px} {} A {rx} {ry} 0 0 1 {} {py} Z",
                r - rx,
                py + ry,
                b - ry,
                r - rx,
                px + rx,
                b - ry,
                py + ry,
                px + rx
            ))
        }
        "circle" => {
            let r = x("r")?;
            ellipse(x("cx").unwrap_or(0.0), y("cy").unwrap_or(0.0), r, r)
        }
        "ellipse" => ellipse(x("cx").unwrap_or(0.0), y("cy").unwrap_or(0.0), x("rx")?, y("ry")?),
        "line" => Some(format!("M {} {} L {} {}", x("x1").unwrap_or(0.0), y("y1").unwrap_or(0.0), x("x2").unwrap_or(0.0), y("y2").unwrap_or(0.0))),
        kind @ ("polyline" | "polygon") => {
            let points = node.attribute("points")?.trim();
            (!points.is_empty()).then(|| format!("M {points}{}", if kind == "polygon" { " Z" } else { "" }))
        }
        _ => None,
    }
}

fn walk(node: roxmltree::Node, frame: &Frame, depth: u32, image: Size, res: Resolution, scale: bool, out: &mut Vec<(String, Vec<PathStroke>)>) {
    if !node.is_element() || !(frame.width > 0.0 && frame.height > 0.0) {
        return;
    }
    let tag = node.tag_name().name();
    let mut own = Frame { matrix: frame.matrix, width: frame.width, height: frame.height };
    if let Some(t) = node.attribute("transform").and_then(|t| t.parse::<Transform>().ok()) {
        own.matrix = then(own.matrix, t);
    }
    if tag == "svg" {
        let x = node.attribute("x").and_then(|v| length(v, frame.width, res.x as f64)).unwrap_or(0.0);
        let y = node.attribute("y").and_then(|v| length(v, frame.height, res.y as f64)).unwrap_or(0.0);
        let mut w = node.attribute("width").and_then(|v| length(v, frame.width, res.x as f64)).unwrap_or(frame.width);
        let mut h = node.attribute("height").and_then(|v| length(v, frame.height, res.y as f64)).unwrap_or(frame.height);
        // 規格:最外層的 svg 位移沒有意義。
        let mut m = Transform::new(1.0, 0.0, 0.0, 1.0, if depth > 0 { x } else { 0.0 }, if depth > 0 { y } else { 0.0 });
        if let Some(b) = node.attribute("viewBox").and_then(|v| v.parse::<ViewBox>().ok()) {
            // `parse_svg_viewbox`:只在縮放時把 viewBox 拉到 width × height,否則只平移。
            let mut bx = Transform::new(1.0, 0.0, 0.0, 1.0, -b.x, -b.y);
            if scale {
                bx = then(Transform::new(w / b.w, 0.0, 0.0, h / b.h, 0.0, 0.0), bx);
            }
            m = then(bx, m);
        }
        if scale && depth == 0 && w > 0.0 && h > 0.0 {
            m = then(m, Transform::new(image.w as f64 / w, 0.0, 0.0, image.h as f64 / h, 0.0, 0.0));
        }
        (w, h) = (w.max(0.0), h.max(0.0));
        own = Frame { matrix: then(own.matrix, m), width: w, height: h };
    }
    if let Some(d) = shape(node, &own, res) {
        let s = strokes(&d, own.matrix);
        if !s.is_empty() {
            // 名稱:`<title>` 優先,其次 id(`svg_parser_text`)。
            let title = node.children().find(|c| c.tag_name().name() == "title").and_then(|c| c.text()).map(str::trim).filter(|t| !t.is_empty());
            out.push((title.or(node.attribute("id")).unwrap_or("Imported Path").to_owned(), s));
        }
    }
    let depth = depth + (tag == "svg") as u32;
    if tag != "defs" {
        for c in node.children() {
            walk(c, &own, depth, image, res, scale, out);
        }
    }
}

/// 檔案裡的每一條路徑(名稱與筆劃)。`merge` 把它們併成一條「Imported Path」(`gimp_path_import`)。
pub fn import(svg: &str, image: Size, res: Resolution, merge: bool, scale: bool) -> Result<Vec<(String, Vec<PathStroke>)>> {
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(svg, options).map_err(|e| EngineError::NotAllowed(format!("cannot read the SVG file: {e}")))?;
    let mut out = Vec::new();
    let root = Frame { matrix: Transform::default(), width: image.w as f64, height: image.h as f64 };
    walk(doc.root_element(), &root, 0, image, res, scale, &mut out);
    if out.is_empty() {
        return Err(EngineError::NotAllowed("no paths found in the SVG file".into()));
    }
    if merge && out.len() > 1 {
        out = vec![("Imported Path".to_owned(), out.into_iter().flat_map(|(_, s)| s).collect())];
    }
    Ok(out)
}
