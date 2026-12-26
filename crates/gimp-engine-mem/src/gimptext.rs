//! `gimp-text-layer` parasite:GIMP 文字圖層的文字參數(`GimpText` 的 GimpConfig 序列化)。
//!
//! 對照 GIMP(GPL-3.0-or-later):`app/text/gimptext-parasite.c`(`gimp_text_to_parasite` / `gimp_text_from_parasite`)、
//! `app/text/gimptext.c`(屬性與預設值)、`app/text/gimpfont.c`、`libgimpconfig/gimpconfig-serialize.c` / `gimpscanner.c`
//! (字串轉義、顏色格式)。格式是一串 `(屬性 值…)`,屬性缺漏時 GIMP 用預設值,所以寫出時只寫這裡有的欄位。
//!
//! 寫出(GIMP 讀得進來的最小集合):`text`、`font`(`(font "GimpFont" "名稱")`,GIMP 讀到字串就當舊式的字型名稱去比對)、
//! `font-size`(像素)、`font-size-unit pixels`、`antialias`、`color`(用 `gimp_scanner_parse_color` 仍接受的 `color-rgba` 舊格式)、
//! `justify`、`line-spacing`、`letter-spacing`。
//!
//! 讀入(GIMP 寫的檔):上列欄位與 `indent`、`hint-style`、`language`;`markup`(Pango 標記)畫的是純文字,但標記原樣存在 `markup`,
//! 存檔時文字沒變就寫回(粗體、斜體、字級等**不會畫出來**);`font` 是物件格式時取
//! `family`(沒有就取 `fullname`);`font-size-unit` 不是像素時依影像解析度換成像素;`color` 認得新格式
//! (`(color "R'G'B'A float" 16 "…" 0)` 與 u8、u16、double 變體、線性的 `RGBA`)與舊的 `color-rgb(a)`。
//! 未對齊:字距調整(`kerning`)、文字方向、文字框(`box-*`)、外框(`outline*`)、變形矩陣與偏移不影響排版;
//! 它們原樣存在 `extra`,存檔時寫回,所以經過這裡不會遺失。GIMP 開檔後文字圖層的像素沿用檔案裡的,改文字時才用這裡的字型重排。

use gimp_engine::{Rgba, TextCap, TextDash, TextJoin, TextJustify, TextOutlineDirection, TextOutlineMode, TextParams};

#[derive(Debug, PartialEq)]
enum Node {
    List(Vec<Node>),
    /// 帶引號的字串(位元組:顏色資料可能不是 UTF-8)。
    Str(Vec<u8>),
    /// 不帶引號的記號(數字、`yes`、`pixels`、屬性名稱)。
    Atom(String),
}

fn parse(data: &[u8]) -> Vec<Node> {
    fn nodes(d: &[u8], i: &mut usize, nested: bool) -> Vec<Node> {
        let mut out = Vec::new();
        while *i < d.len() {
            match d[*i] {
                b'(' => {
                    *i += 1;
                    out.push(Node::List(nodes(d, i, true)));
                }
                b')' => {
                    *i += 1;
                    if nested {
                        return out;
                    }
                }
                b'"' => {
                    *i += 1;
                    let mut s = Vec::new();
                    while *i < d.len() && d[*i] != b'"' {
                        if d[*i] == b'\\' && *i + 1 < d.len() {
                            *i += 1;
                            match d[*i] {
                                b'n' => s.push(b'\n'),
                                b't' => s.push(b'\t'),
                                b'r' => s.push(b'\r'),
                                b'b' => s.push(8),
                                b'f' => s.push(12),
                                // 八進位(`gimp_config_writer_data`):最多三位。
                                b'0'..=b'7' => {
                                    let mut v = 0u32;
                                    let mut n = 0;
                                    while n < 3 && *i < d.len() && (b'0'..=b'7').contains(&d[*i]) {
                                        v = v * 8 + (d[*i] - b'0') as u32;
                                        *i += 1;
                                        n += 1;
                                    }
                                    s.push(v as u8);
                                    continue;
                                }
                                c => s.push(c),
                            }
                        } else {
                            s.push(d[*i]);
                        }
                        *i += 1;
                    }
                    *i += 1;
                    out.push(Node::Str(s));
                }
                c if c.is_ascii_whitespace() => *i += 1,
                _ => {
                    let start = *i;
                    while *i < d.len() && !d[*i].is_ascii_whitespace() && !matches!(d[*i], b'(' | b')' | b'"') {
                        *i += 1;
                    }
                    out.push(Node::Atom(String::from_utf8_lossy(&d[start..*i]).into_owned()));
                }
            }
        }
        out
    }
    nodes(data, &mut 0, false)
}

fn escape(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\{:o}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `gimp_text_to_parasite` 的內容(不含結尾的 NUL)。
pub(crate) fn to_config(t: &TextParams) -> String {
    let justify = match t.justify {
        TextJustify::Left => "left",
        TextJustify::Right => "right",
        TextJustify::Center => "center",
        TextJustify::Fill => "fill",
    };
    let mut s = format!(
        "(text {})\n(font \"GimpFont\" {})\n(font-size {})\n(font-size-unit pixels)\n(antialias {})\n(color (color-rgba {} {} {} {}))\n(justify {})\n",
        escape(&t.text),
        escape(&t.font),
        t.size as f64,
        if t.antialias { "yes" } else { "no" },
        t.color.r as f64,
        t.color.g as f64,
        t.color.b as f64,
        t.color.a as f64,
        justify
    );
    if let Some((_, nick)) = gimp_engine::TextDirection::VERTICAL.iter().find(|d| d.0 == t.direction) {
        s.push_str(&format!("(base-direction {nick})\n"));
    }
    if t.line_spacing != 0.0 {
        s.push_str(&format!("(line-spacing {})\n", t.line_spacing as f64));
    }
    if t.letter_spacing != 0.0 {
        s.push_str(&format!("(letter-spacing {})\n", t.letter_spacing as f64));
    }
    if t.indent != 0.0 {
        s.push_str(&format!("(indent {})\n", t.indent as f64));
    }
    if let Some(h) = gimp_engine::TextHinting::ALL.iter().find(|h| h.0 == t.hinting && h.0 != Default::default()) {
        s.push_str(&format!("(hint-style {})\n", h.1));
    }
    if !t.language.is_empty() {
        s.push_str(&format!("(language {})\n", escape(&t.language)));
    }
    if let Some((w, h)) = t.box_size {
        s.push_str(&format!("(box-mode fixed)\n(box-width {})\n(box-height {})\n", w as f64, h as f64));
    }
    let (o, d) = (&t.outline, gimp_engine::TextOutline::default());
    if o.mode != d.mode {
        s.push_str(&format!("(outline {})\n", if o.mode == TextOutlineMode::StrokeOnly { "stroke-only" } else { "stroke-fill" }));
    }
    if o.width != d.width {
        s.push_str(&format!("(outline-width {})\n", o.width as f64));
    }
    if o.direction != d.direction {
        s.push_str(&format!("(outline-direction {})\n", if o.direction == TextOutlineDirection::Inner { "inner" } else { "centered" }));
    }
    if o.join != d.join {
        s.push_str(&format!("(outline-join-style {})\n", if o.join == TextJoin::Round { "round" } else { "bevel" }));
    }
    if o.miter_limit != d.miter_limit {
        s.push_str(&format!("(outline-miter-limit {})\n", o.miter_limit as f64));
    }
    if o.antialias != d.antialias {
        s.push_str(&format!("(outline-antialias {})\n", if o.antialias { "yes" } else { "no" }));
    }
    if o.cap != d.cap {
        s.push_str(&format!("(outline-cap-style {})\n", if o.cap == TextCap::Round { "round" } else { "square" }));
    }
    if o.dash != d.dash {
        let p = o.dash_pattern();
        s.push_str(&format!("(outline-dash-info {}{})\n", p.len(), p.iter().map(|v| format!(" {}", *v as f64)).collect::<String>()));
    }
    if o.dash_offset != d.dash_offset {
        s.push_str(&format!("(outline-dash-offset {})\n", o.dash_offset as f64));
    }
    if o.color != d.color {
        s.push_str(&format!("(outline-foreground (color-rgba {} {} {} {}))\n", o.color.r as f64, o.color.g as f64, o.color.b as f64, o.color.a as f64));
    }
    // 標記只在文字沒被改過時有效。
    if let Some(m) = t.markup.as_deref().filter(|m| strip_markup(m) == t.text) {
        s.push_str(&format!("(markup {})\n", escape(m)));
    }
    s.push_str(&t.extra);
    s
}

/// 把節點寫回 GimpConfig 文字(帶引號的字串:UTF-8 照寫,其餘位元組用 `\八進位`)。
fn write_node(n: &Node, out: &mut String) {
    match n {
        Node::Atom(a) => out.push_str(a),
        Node::Str(s) => match std::str::from_utf8(s) {
            Ok(u) => out.push_str(&escape(u)),
            Err(_) => {
                out.push('"');
                for &b in s {
                    if b.is_ascii_alphabetic() {
                        out.push(b as char);
                    } else {
                        out.push_str(&format!("\\{b:o}"));
                    }
                }
                out.push('"');
            }
        },
        Node::List(items) => {
            out.push('(');
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                write_node(it, out);
            }
            out.push(')');
        }
    }
}

fn atom(n: &Node) -> Option<&str> {
    match n {
        Node::Atom(a) => Some(a),
        _ => None,
    }
}

fn string(n: &Node) -> Option<String> {
    match n {
        Node::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
        _ => None,
    }
}

fn number(n: &Node) -> Option<f64> {
    atom(n)?.parse().ok()
}

/// Pango 標記 → 純文字:去掉標籤,還原五個實體。
pub(crate) fn strip_markup(m: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in m.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn font_name(items: &[Node]) -> Option<String> {
    let mut rest = items.iter().skip(1).peekable();
    // `"GimpFont"` 是型別名稱。
    if matches!(rest.peek(), Some(Node::Str(s)) if s == b"GimpFont") {
        rest.next();
    }
    if let Some(n) = rest.peek().and_then(|n| string(n)) {
        return Some(n);
    }
    let sub = |key: &str| {
        items.iter().find_map(|n| match n {
            Node::List(l) if l.first().and_then(atom) == Some(key) => l.get(1).and_then(string),
            _ => None,
        })
    };
    sub("family").or_else(|| sub("fullname"))
}

fn color(items: &[Node]) -> Option<Rgba> {
    let Some(Node::List(c)) = items.get(1) else { return None };
    match c.first().and_then(atom)? {
        "color-rgb" | "color-rgba" => {
            let v: Vec<f32> = c[1..].iter().filter_map(number).map(|v| v as f32).collect();
            (v.len() >= 3).then(|| Rgba { r: v[0], g: v[1], b: v[2], a: v.get(3).copied().unwrap_or(1.0) })
        }
        "color" => {
            // (color "編碼" 位元組數 "資料" 描述檔長度 ["描述檔"])
            let encoding = string(c.get(1)?)?;
            let Node::Str(data) = c.get(3)? else { return None };
            let (model, ty) = encoding.split_once(' ')?;
            let (linear, alpha) = match model {
                "R'G'B'A" | "R~G~B~A" => (false, true),
                "R'G'B'" | "R~G~B~" => (false, false),
                "RGBA" => (true, true),
                "RGB" => (true, false),
                _ => return None,
            };
            let n = if alpha { 4 } else { 3 };
            let size = match ty {
                "u8" => 1,
                "u16" => 2,
                "float" => 4,
                "double" => 8,
                _ => return None,
            };
            if data.len() < n * size {
                return None;
            }
            let comp = |i: usize| -> f32 {
                let b = &data[i * size..(i + 1) * size];
                match ty {
                    "u8" => b[0] as f32 / 255.0,
                    "u16" => u16::from_le_bytes([b[0], b[1]]) as f32 / 65535.0,
                    "float" => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                    _ => f64::from_le_bytes(b.try_into().unwrap()) as f32,
                }
            };
            let enc = |v: f32| if linear { crate::colorprocs::oetf(v) } else { v };
            Some(Rgba { r: enc(comp(0)), g: enc(comp(1)), b: enc(comp(2)), a: if alpha { comp(3) } else { 1.0 } })
        }
        _ => None,
    }
}

/// 引擎不認得的屬性原樣留著。
fn keep(extra: &mut String, items: Vec<Node>) {
    write_node(&Node::List(items), extra);
    extra.push('\n');
}

/// `gimp_text_from_parasite`。`dpi_y` 用來把非像素的字級單位換成像素。沒有 `text` 也沒有 `markup` 時是 `None`。
pub(crate) fn from_config(data: &[u8], dpi_y: f32) -> Option<TextParams> {
    let mut t = TextParams::default();
    let (mut text, mut markup) = (None, None);
    let mut unit_scale = 1.0f32;
    // 文字框與外框的單位另外換算;文字框要寬高都有才算固定框,否則原樣留在 `extra`。
    let (mut box_unit, mut outline_unit) = (1.0f32, 1.0f32);
    let (mut box_fixed, mut box_w, mut box_h) = (false, 0.0f32, 0.0f32);
    let mut box_nodes: Vec<Node> = Vec::new();
    let to_pixels = |unit: Option<&str>| match unit {
        Some("points") => dpi_y / 72.0,
        Some("inches") => dpi_y,
        Some("millimeters") => dpi_y / 25.4,
        Some("picas") => dpi_y / 6.0,
        _ => 1.0,
    };
    for node in parse(data) {
        let Node::List(items) = node else { continue };
        let Some(name) = items.first().and_then(atom) else { continue };
        let value = items.get(1);
        match name {
            "text" => text = value.and_then(string),
            "markup" => markup = value.and_then(string),
            "font" => {
                if let Some(f) = font_name(&items) {
                    t.font = f;
                }
            }
            "font-size" => {
                if let Some(v) = value.and_then(number) {
                    t.size = v as f32;
                }
            }
            "font-size-unit" => unit_scale = to_pixels(value.and_then(atom)),
            "box-mode" | "box-width" | "box-height" | "box-unit" => {
                match name {
                    "box-mode" => box_fixed = value.and_then(atom) == Some("fixed"),
                    "box-width" => box_w = value.and_then(number).unwrap_or(0.0) as f32,
                    "box-height" => box_h = value.and_then(number).unwrap_or(0.0) as f32,
                    _ => box_unit = to_pixels(value.and_then(atom)),
                }
                box_nodes.push(Node::List(items));
            }
            "outline" => match value.and_then(atom) {
                Some("none") => {}
                Some("stroke-only") => t.outline.mode = TextOutlineMode::StrokeOnly,
                Some("stroke-fill") => t.outline.mode = TextOutlineMode::StrokeFill,
                _ => keep(&mut t.extra, items),
            },
            "outline-width" => t.outline.width = value.and_then(number).unwrap_or(4.0) as f32,
            "outline-unit" => outline_unit = to_pixels(value.and_then(atom)),
            "outline-direction" => match value.and_then(atom) {
                Some("outer") => {}
                Some("inner") => t.outline.direction = TextOutlineDirection::Inner,
                Some("centered") => t.outline.direction = TextOutlineDirection::Centered,
                _ => keep(&mut t.extra, items),
            },
            "outline-join-style" => match value.and_then(atom) {
                Some("miter") => {}
                Some("round") => t.outline.join = TextJoin::Round,
                Some("bevel") => t.outline.join = TextJoin::Bevel,
                _ => keep(&mut t.extra, items),
            },
            "outline-cap-style" => match value.and_then(atom) {
                Some("butt") => {}
                Some("round") => t.outline.cap = TextCap::Round,
                Some("square") => t.outline.cap = TextCap::Square,
                _ => keep(&mut t.extra, items),
            },
            // `(outline-dash-info 個數 長度…)`:是預設樣式之一才認得,自訂樣式原樣留著。
            "outline-dash-info" => {
                let v: Vec<f32> = items[1..].iter().filter_map(number).map(|v| v as f32).collect();
                let all = [TextDash::LongDash, TextDash::MediumDash, TextDash::ShortDash, TextDash::SparseDots, TextDash::NormalDots, TextDash::DenseDots, TextDash::Stipples, TextDash::DashDot, TextDash::DashDotDot];
                match v.split_first() {
                    Some((_, p)) if p.is_empty() => {}
                    Some((_, p)) => match all.into_iter().find(|d| d.pattern() == p) {
                        Some(d) => t.outline.dash = d,
                        // 不是預設樣式:最多 8 個長度的當自訂樣式,多的原樣留著。
                        None if p.len() <= gimp_engine::MAX_CUSTOM_DASH => {
                            t.outline.dash = TextDash::Custom;
                            t.outline.custom_dash[..p.len()].copy_from_slice(p);
                            t.outline.custom_dash_len = p.len() as u8;
                        }
                        None => keep(&mut t.extra, items),
                    },
                    None => {}
                }
            }
            "outline-dash-offset" => t.outline.dash_offset = value.and_then(number).unwrap_or(0.0) as f32,
            "outline-antialias" => t.outline.antialias = value.and_then(atom) != Some("no"),
            "outline-miter-limit" => t.outline.miter_limit = value.and_then(number).unwrap_or(2.0) as f32,
            "outline-foreground" => match color(&items) {
                Some(c) => t.outline.color = c,
                None => keep(&mut t.extra, items),
            },
            "antialias" => t.antialias = value.and_then(atom) == Some("yes"),
            "justify" => {
                t.justify = match value.and_then(atom) {
                    Some("right") => TextJustify::Right,
                    Some("center") => TextJustify::Center,
                    Some("fill") => TextJustify::Fill,
                    _ => TextJustify::Left,
                }
            }
            "base-direction" => match gimp_engine::TextDirection::VERTICAL.iter().find(|d| value.and_then(atom) == Some(d.1)) {
                Some(d) => t.direction = d.0,
                None => keep(&mut t.extra, items),
            },
            "line-spacing" => t.line_spacing = value.and_then(number).unwrap_or(0.0) as f32,
            "letter-spacing" => t.letter_spacing = value.and_then(number).unwrap_or(0.0) as f32,
            "indent" => t.indent = value.and_then(number).unwrap_or(0.0) as f32,
            "hint-style" => match gimp_engine::TextHinting::ALL.iter().find(|h| value.and_then(atom) == Some(h.1)) {
                Some(h) => t.hinting = h.0,
                None => keep(&mut t.extra, items),
            },
            "language" => t.language = value.and_then(string).unwrap_or_default(),
            "color" => {
                if let Some(c) = color(&items) {
                    t.color = c;
                }
            }
            _ => keep(&mut t.extra, items),
        }
    }
    t.size *= unit_scale;
    t.outline.width *= outline_unit;
    t.dpi = dpi_y;
    if box_fixed && box_w * box_unit >= 1.0 && box_h * box_unit >= 1.0 {
        t.box_size = Some((box_w * box_unit, box_h * box_unit));
    } else {
        for n in box_nodes {
            if let Node::List(items) = n {
                keep(&mut t.extra, items);
            }
        }
    }
    t.text = text.or_else(|| markup.as_deref().map(strip_markup))?;
    t.markup = markup;
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> TextParams {
        TextParams {
            direction: gimp_engine::TextDirection::TtbRtlUpright,
            text: "Hello \"quoted\"\nsecond \\ line 中文".into(),
            font: "Sans-serif".into(),
            size: 31.5,
            color: Rgba { r: 0.25, g: 0.5, b: 0.75, a: 0.5 },
            antialias: false,
            justify: TextJustify::Center,
            line_spacing: 2.5,
            letter_spacing: -1.0,
            indent: 12.0,
            padding: 0.0,
            box_size: Some((200.0, 80.0)),
            outline: gimp_engine::TextOutline { mode: TextOutlineMode::StrokeFill, direction: TextOutlineDirection::Centered, width: 2.5, join: TextJoin::Round, ..Default::default() },
            dpi: 96.0,
            markup: None,
            extra: "(outline-style hard)\n".into(),
            hinting: gimp_engine::TextHinting::Slight,
            language: "zh-tw".into(),
        }
    }

    #[test]
    fn what_we_write_is_what_we_read_and_has_gimps_property_names() {
        let t = sample();
        let s = to_config(&t);
        assert!(s.starts_with("(text \"Hello \\\"quoted\\\"\\nsecond \\\\ line 中文\")\n(font \"GimpFont\" \"Sans-serif\")\n(font-size 31.5)\n(font-size-unit pixels)\n(antialias no)\n"), "{s}");
        assert_eq!(from_config(s.as_bytes(), 96.0), Some(t));
        // 預設值的間距不寫。
        assert!(!to_config(&TextParams { text: "a".into(), ..TextParams::default() }).contains("spacing"));
    }

    #[test]
    fn a_file_written_by_gimp_with_markup_object_font_points_and_a_binary_color_is_understood() {
        // 紅色 R'G'B'A float(1, 0, 0, 1)的資料:`gimp_config_writer_data` 把非英文字母的位元組寫成 `\八進位`。
        let red: Vec<u8> = [1.0f32, 0.0, 0.0, 1.0].iter().flat_map(|v| v.to_le_bytes()).collect();
        let data: String = red.iter().map(|&b| if b.is_ascii_alphabetic() { (b as char).to_string() } else { format!("\\{b:o}") }).collect();
        let src = format!(
            "(markup \"<markup>Hi <b>there</b> &amp; &lt;you&gt;</markup>\")\n(font \"GimpFont\" (fonthash \"abc\") (fullname \"DejaVu Sans Bold\") (family \"DejaVu Sans\") (style \"Bold\"))\n(font-size 12.0)\n(font-size-unit points)\n(antialias yes)\n(color (color \"R'G'B'A float\" 16 \"{data}\" 0))\n(justify right)\n(box-mode dynamic)\n(unknown-thing (nested 1 2))\n"
        );
        let t = from_config(src.as_bytes(), 144.0).unwrap();
        assert_eq!(t.text, "Hi there & <you>");
        assert_eq!(t.font, "DejaVu Sans");
        assert!((t.size - 24.0).abs() < 1e-4, "12 pt at 144 dpi is 24 px: {}", t.size);
        assert_eq!((t.color.r, t.color.g, t.color.b, t.color.a), (1.0, 0.0, 0.0, 1.0));
        assert_eq!(t.justify, TextJustify::Right);
        assert!(t.antialias);
    }

    #[test]
    fn what_the_engine_does_not_draw_survives_a_load_and_save() {
        let src = "(markup \"<markup>a<b>b</b></markup>\")\n(font-size 20.0)\n(indent 6.5)\n(box-mode fixed)\n(box-width 300.0)\n(transformation (matrix 1 0 0 1))\n(outline-style hard)\n";
        let t = from_config(src.as_bytes(), 72.0).unwrap();
        assert_eq!((t.text.as_str(), t.indent), ("ab", 6.5));
        let back = to_config(&t);
        for kept in ["(markup \"<markup>a<b>b</b></markup>\")", "(indent 6.5)", "(box-mode fixed)", "(box-width 300.0)", "(transformation (matrix 1 0 0 1))", "(outline-style hard)"] {
            assert!(back.contains(kept), "{kept} lost: {back}");
        }
        // The text was edited: the old markup would describe other characters, so it is dropped.
        let edited = TextParams { text: "changed".into(), ..t };
        assert!(!to_config(&edited).contains("markup"));
    }

    #[test]
    fn legacy_colors_linear_colors_and_u8_colors() {
        let legacy = from_config(b"(text \"a\")\n(color (color-rgb 0.1 0.2 0.3))\n", 72.0).unwrap();
        assert_eq!((legacy.color.r, legacy.color.g, legacy.color.b, legacy.color.a), (0.1, 0.2, 0.3, 1.0));
        let u8c = from_config(b"(text \"a\")\n(color (color \"R'G'B'A u8\" 4 \"\\377\\0\\0\\377\" 0))\n", 72.0).unwrap();
        assert_eq!((u8c.color.r, u8c.color.g, u8c.color.a), (1.0, 0.0, 1.0));
        // 線性 0.5 → sRGB 編碼約 0.735。
        let half: Vec<u8> = [0.5f32, 0.5, 0.5, 1.0].iter().flat_map(|v| v.to_le_bytes()).collect();
        let lin: String = half.iter().map(|&b| if b.is_ascii_alphabetic() { (b as char).to_string() } else { format!("\\{b:o}") }).collect();
        let l = from_config(format!("(text \"a\")\n(color (color \"RGBA float\" 16 \"{lin}\" 0))\n").as_bytes(), 72.0).unwrap();
        assert!((l.color.r - 0.735).abs() < 0.001, "{}", l.color.r);
    }

    #[test]
    fn the_outline_cap_dash_preset_and_offset_survive_a_round_trip_and_a_custom_pattern_is_kept() {
        let mut t = TextParams { text: "a".into(), ..Default::default() };
        t.outline.mode = TextOutlineMode::StrokeOnly;
        t.outline.cap = TextCap::Round;
        t.outline.dash = TextDash::DashDot;
        t.outline.dash_offset = 1.5;
        let s = to_config(&t);
        assert!(s.contains("(outline-dash-info 4 7 2 1 2)"), "{s}");
        let back = from_config(s.as_bytes(), 72.0).unwrap();
        assert_eq!((back.outline.cap, back.outline.dash, back.outline.dash_offset), (TextCap::Round, TextDash::DashDot, 1.5));
        // 自訂樣式(最多 8 個長度)讀得進來也寫得回去;更長的原樣留在 `extra`。
        let custom = from_config(b"(text \"a\")\n(outline-dash-info 3 5.0 2.5 1.0)\n", 72.0).unwrap();
        assert_eq!((custom.outline.dash, custom.outline.dash_pattern()), (TextDash::Custom, vec![5.0, 2.5, 1.0]));
        assert!(to_config(&custom).contains("(outline-dash-info 3 5 2.5 1)"));
        let long = from_config(b"(text \"a\")\n(outline-dash-info 10 1 1 1 1 1 1 1 1 1 2)\n", 72.0).unwrap();
        assert_eq!(long.outline.dash, TextDash::Line);
        assert!(long.extra.contains("outline-dash-info"));
    }

    #[test]
    fn a_parasite_without_text_is_not_a_text_layer_and_an_old_style_font_string_works() {
        assert_eq!(from_config(b"(font-size 10.0)\n", 72.0), None);
        let t = from_config(b"(text \"x\")\n(font \"Arial Bold\")\n", 72.0).unwrap();
        assert_eq!(t.font, "Arial Bold");
    }
}
