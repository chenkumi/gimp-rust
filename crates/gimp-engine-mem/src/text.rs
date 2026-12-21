//! 文字圖層的排版與點陣化。
//!
//! 對應 GIMP(GPL-3.0-or-later):`app/text/gimptext.c`(屬性與預設值)、`gimptextlayout.c`(行高 = 字型的上緣 + 下緣 + 行距,
//! 圖層取邏輯範圍)、`gimptextlayout-render.c`(以 cairo 畫字)。GIMP 用 Pango 排版;這裡用 skrifa 取字型輪廓與字寬,自己做
//! 面積累積的點陣化(反鋸齒)。
//!
//! 未對齊:沒有字距調整(kerning,GIMP 預設也是關)、連字與複雜文字的塑形、雙向文字、標記(粗體、斜體、各段不同顏色)、
//! Fill 對齊(當作靠左)、固定框、描邊、微調(hinting);縮排(`indent`)每行都加;字型找不到時換成系統的 sans-serif,再不行就報錯。
//! 改了文字圖層的像素(畫筆、濾鏡等)之後,圖層仍標著文字;下一次 `SetText` 會把像素重畫掉。
//! XCF:文字參數存成 GIMP 的 `gimp-text-layer` parasite(格式與未保留的部分見 `gimptext.rs`),GIMP 開啟後仍可編輯;
//! GIMP 存的文字圖層在這裡也是文字圖層(Pango 標記只取純文字)。舊版自己的 `gimp-rust-text-layer` 仍讀得進來。

use std::sync::OnceLock;

use gimp_engine::{EngineError, Result, Rgba, Size, TextJustify, TextParams};
use skrifa::instance::{LocationRef, Size as FontSize};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};

/// 排好、畫好的文字:`coverage` 是每像素 0–255 的覆蓋率(`w` × `h`)。
pub struct Rendered {
    pub size: Size,
    pub coverage: Vec<u8>,
}

fn database() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db
    })
}

fn find_face(font: &str) -> Option<fontdb::ID> {
    let db = database();
    let generic = |name: &str| match name.to_ascii_lowercase().as_str() {
        "sans-serif" | "sans" => Some(fontdb::Family::SansSerif),
        "serif" => Some(fontdb::Family::Serif),
        "monospace" | "mono" => Some(fontdb::Family::Monospace),
        _ => None,
    };
    let families = [generic(font).unwrap_or(fontdb::Family::Name(font)), fontdb::Family::SansSerif];
    db.query(&fontdb::Query { families: &families, ..Default::default() })
}

/// 面積累積的點陣化(font-rs 的做法):每條邊把它掃過的面積加進累積表,最後逐列加總就是覆蓋率。
struct Accum {
    w: usize,
    h: usize,
    a: Vec<f32>,
}

impl Accum {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, a: vec![0.0; w * h + 2] }
    }

    fn line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        if p0.1 == p1.1 {
            return;
        }
        let (dir, p0, p1) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
        let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
        let mut x = p0.0;
        if p0.1 < 0.0 {
            x -= p0.1 * dxdy;
        }
        let y0 = p0.1.max(0.0) as usize;
        let wmax = self.w as f32 - 1.0;
        for y in y0..self.h.min(p1.1.ceil().max(0.0) as usize) {
            let start = y * self.w;
            let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (a, b) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let (a, b) = (a.clamp(0.0, wmax), b.clamp(0.0, wmax));
            let a_floor = a.floor();
            let ai = a_floor as usize;
            let b_ceil = b.ceil();
            let bi = b_ceil as usize;
            if bi <= ai + 1 {
                let xmf = 0.5 * (a + b) - a_floor;
                self.a[start + ai] += d - d * xmf;
                self.a[start + ai + 1] += d * xmf;
            } else {
                let s = 1.0 / (b - a);
                let af = a - a_floor;
                let a0 = 0.5 * s * (1.0 - af) * (1.0 - af);
                let bf = b - b_ceil + 1.0;
                let am = 0.5 * s * bf * bf;
                self.a[start + ai] += d * a0;
                if bi == ai + 2 {
                    self.a[start + ai + 1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = s * (1.5 - af);
                    self.a[start + ai + 1] += d * (a1 - a0);
                    for xi in ai + 2..bi - 1 {
                        self.a[start + xi] += d * s;
                    }
                    let a2 = a1 + (bi - ai - 3) as f32 * s;
                    self.a[start + bi - 1] += d * (1.0 - a2 - am);
                }
                self.a[start + bi] += d * am;
            }
            x = xnext;
        }
    }

    fn coverage(&self, antialias: bool) -> Vec<u8> {
        let mut acc = 0.0f32;
        self.a[..self.w * self.h]
            .iter()
            .map(|v| {
                acc += v;
                let c = acc.abs().min(1.0);
                if antialias { (c * 255.0 + 0.5) as u8 } else if c >= 0.5 { 255 } else { 0 }
            })
            .collect()
    }
}

/// 把字型輪廓(y 向上)變成累積表的邊(y 向下),平移 `(ox, oy)`。
struct Pen<'a> {
    acc: &'a mut Accum,
    origin: (f32, f32),
    start: (f32, f32),
    at: (f32, f32),
}

impl Pen<'_> {
    fn map(&self, x: f32, y: f32) -> (f32, f32) {
        (self.origin.0 + x, self.origin.1 - y)
    }
    fn to(&mut self, p: (f32, f32)) {
        self.acc.line(self.at, p);
        self.at = p;
    }
}

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.map(x, y);
        self.at = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        self.to(p);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (p0, c, p1) = (self.at, self.map(cx0, cy0), self.map(x, y));
        let n = flatten_steps(p0, c, c, p1);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            self.to((u * u * p0.0 + 2.0 * u * t * c.0 + t * t * p1.0, u * u * p0.1 + 2.0 * u * t * c.1 + t * t * p1.1));
        }
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (p0, c0, c1, p1) = (self.at, self.map(cx0, cy0), self.map(cx1, cy1), self.map(x, y));
        let n = flatten_steps(p0, c0, c1, p1);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.to((a * p0.0 + b * c0.0 + c * c1.0 + d * p1.0, a * p0.1 + b * c0.1 + c * c1.1 + d * p1.1));
        }
    }
    fn close(&mut self) {
        let s = self.start;
        self.to(s);
    }
}

/// 曲線切成幾段:控制多邊形越長越多,至少 4 段。
fn flatten_steps(p0: (f32, f32), c0: (f32, f32), c1: (f32, f32), p1: (f32, f32)) -> usize {
    let d = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let len = d(p0, c0) + d(c0, c1) + d(c1, p1);
    ((len / 2.0).ceil() as usize).clamp(4, 64)
}

/// 排版並畫出 `params.text`。文字是空的、字型讀不到或大小為 0 時是錯誤。
pub fn render(params: &TextParams) -> Result<Rendered> {
    let bad = |reason: &str| EngineError::InvalidArgument { name: "text".into(), reason: reason.into() };
    if params.text.trim().is_empty() {
        return Err(bad("the text is empty"));
    }
    if !(params.size > 0.0 && params.size <= 8192.0) {
        return Err(bad("the font size is out of range"));
    }
    let id = find_face(&params.font).ok_or_else(|| bad("no font is available"))?;
    database()
        .with_face_data(id, |data, index| -> Result<Rendered> {
            let font = FontRef::from_index(data, index).map_err(|_| bad("the font cannot be read"))?;
            let size = FontSize::new(params.size);
            let metrics = font.metrics(size, LocationRef::default());
            let glyphs = font.glyph_metrics(size, LocationRef::default());
            let charmap = font.charmap();
            let outlines = font.outline_glyphs();
            let line_h = metrics.ascent - metrics.descent + metrics.leading + params.line_spacing;

            // 排版:每行逐字前進,記下每個字的位置。
            let mut lines: Vec<(f32, Vec<(GlyphId, f32)>)> = Vec::new();
            for line in params.text.split('\n') {
                let mut x = params.indent;
                let mut placed = Vec::new();
                for ch in line.chars().filter(|c| *c != '\r') {
                    let gid = charmap.map(ch).unwrap_or_default();
                    placed.push((gid, x));
                    x += glyphs.advance_width(gid).unwrap_or(0.0) + params.letter_spacing;
                }
                lines.push((x, placed));
            }
            let width = lines.iter().map(|l| l.0).fold(0.0, f32::max).ceil().max(1.0);
            let height = (lines.len() as f32 * line_h).ceil().max(1.0);
            if width * height > 64_000_000.0 {
                return Err(bad("the text is too large"));
            }
            let (w, h) = (width as usize, height as usize);
            let mut acc = Accum::new(w, h);
            for (i, (line_w, placed)) in lines.iter().enumerate() {
                let dx = match params.justify {
                    TextJustify::Right => width - line_w,
                    TextJustify::Center => (width - line_w) / 2.0,
                    TextJustify::Left | TextJustify::Fill => 0.0,
                };
                let baseline = i as f32 * line_h + metrics.ascent;
                for &(gid, x) in placed {
                    let Some(outline) = outlines.get(gid) else { continue };
                    let mut pen = Pen { acc: &mut acc, origin: (dx + x, baseline), start: (0.0, 0.0), at: (0.0, 0.0) };
                    // 輪廓以像素大小取得(skrifa 已縮放)。
                    let _ = outline.draw(DrawSettings::unhinted(size, LocationRef::default()), &mut pen);
                }
            }
            Ok(Rendered { size: Size { w: w as u32, h: h as u32 }, coverage: acc.coverage(params.antialias) })
        })
        .ok_or_else(|| bad("the font cannot be read"))?
}

/// 第 `index` 個字元(從 0 算,換行也算一個字元)前面的插入點:`(x, y, 高)`,圖層座標。`index` 超過字數時在最後。
/// 排版規則與 `render` 相同;讀不到字型時是 `None`。
pub fn caret_position(params: &TextParams, index: usize) -> Option<(f32, f32, f32)> {
    let id = find_face(&params.font)?;
    database().with_face_data(id, |data, i| -> Option<(f32, f32, f32)> {
        let font = FontRef::from_index(data, i).ok()?;
        let size = FontSize::new(params.size);
        let metrics = font.metrics(size, LocationRef::default());
        let glyphs = font.glyph_metrics(size, LocationRef::default());
        let charmap = font.charmap();
        let line_h = metrics.ascent - metrics.descent + metrics.leading + params.line_spacing;
        let advance = |ch: char| glyphs.advance_width(charmap.map(ch).unwrap_or_default()).unwrap_or(0.0) + params.letter_spacing;
        let line_w = |l: &str| params.indent + l.chars().filter(|c| *c != '\r').map(advance).sum::<f32>();
        let width = params.text.split('\n').map(line_w).fold(0.0, f32::max).ceil().max(1.0);
        let (mut row, mut left) = (0usize, index);
        let lines: Vec<&str> = params.text.split('\n').collect();
        while row + 1 < lines.len() && left > lines[row].chars().count() {
            left -= lines[row].chars().count() + 1;
            row += 1;
        }
        let line = lines[row];
        let x: f32 = params.indent + line.chars().take(left).filter(|c| *c != '\r').map(advance).sum::<f32>();
        let dx = match params.justify {
            TextJustify::Right => width - line_w(line),
            TextJustify::Center => (width - line_w(line)) / 2.0,
            TextJustify::Left | TextJustify::Fill => 0.0,
        };
        Some((dx + x, row as f32 * line_h, line_h))
    })?
}

/// `caret_position` 的反函數:圖層座標 `(x, y)` 最近的插入點是第幾個字元之前。`y` 取所在的行(超出就取最前或最後一行),
/// 行內取離 `x` 最近的字元邊界。讀不到字型時是 `None`。
pub fn caret_index_at(params: &TextParams, x: f32, y: f32) -> Option<usize> {
    let id = find_face(&params.font)?;
    database().with_face_data(id, |data, i| -> Option<usize> {
        let font = FontRef::from_index(data, i).ok()?;
        let size = FontSize::new(params.size);
        let metrics = font.metrics(size, LocationRef::default());
        let glyphs = font.glyph_metrics(size, LocationRef::default());
        let charmap = font.charmap();
        let line_h = metrics.ascent - metrics.descent + metrics.leading + params.line_spacing;
        let advance = |ch: char| glyphs.advance_width(charmap.map(ch).unwrap_or_default()).unwrap_or(0.0) + params.letter_spacing;
        let line_w = |l: &str| params.indent + l.chars().filter(|c| *c != '\r').map(advance).sum::<f32>();
        let width = params.text.split('\n').map(line_w).fold(0.0, f32::max).ceil().max(1.0);
        let lines: Vec<&str> = params.text.split('\n').collect();
        let row = ((y / line_h).floor().max(0.0) as usize).min(lines.len() - 1);
        let line = lines[row];
        let dx = match params.justify {
            TextJustify::Right => width - line_w(line),
            TextJustify::Center => (width - line_w(line)) / 2.0,
            TextJustify::Left | TextJustify::Fill => 0.0,
        };
        let (mut best, mut best_d, mut edge) = (0usize, f32::MAX, dx + params.indent);
        for (col, ch) in std::iter::once(None).chain(line.chars().map(Some)).enumerate() {
            if let Some(ch) = ch.filter(|c| *c != '\r') {
                edge += advance(ch);
            }
            let d = (x - edge).abs();
            if d < best_d {
                (best, best_d) = (col, d);
            }
        }
        let before: usize = lines[..row].iter().map(|l| l.chars().count() + 1).sum();
        Some(before + best)
    })?
}

/// 把排好的文字畫進圖層(圖層先清空、改成排版後的大小):每個像素是文字顏色,alpha 乘上覆蓋率。
pub fn paint(layer: &mut crate::state::Layer, r: &Rendered, color: Rgba, format: gimp_engine::PixelFormat, light: crate::linear::Light) {
    use crate::state::STORE_TILE;
    layer.size = r.size;
    layer.tiles.clear();
    // 覆蓋率 0..255 對應的儲存位元組,只算一次。
    let table: Vec<Vec<u8>> = (0..=255u32).map(|c| crate::apply::color_px(format, light, Rgba { a: color.a * c as f32 / 255.0, ..color })).collect();
    let bpp = layer.bpp;
    for y in 0..r.size.h as i32 {
        for x in 0..r.size.w as i32 {
            let c = r.coverage[(y as u32 * r.size.w + x as u32) as usize];
            if c == 0 {
                continue;
            }
            let coord = gimp_engine::TileCoord { tx: x / STORE_TILE as i32, ty: y / STORE_TILE as i32 };
            let at = ((y % STORE_TILE as i32) * STORE_TILE as i32 + x % STORE_TILE as i32) as usize * bpp;
            layer.tile_for_write(coord)[at..at + bpp].copy_from_slice(&table[c as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(text: &str) -> TextParams {
        TextParams { text: text.into(), ..Default::default() }
    }

    #[test]
    fn indent_pushes_every_line_right_and_widens_the_layer() {
        let Ok(plain) = render(&params("I\nI")) else { return };
        let indented = render(&TextParams { indent: 10.0, ..params("I\nI") }).unwrap();
        assert_eq!(indented.size.w, plain.size.w + 10);
        let w = indented.size.w as usize;
        // Nothing is drawn in the indent, on either line.
        for row in 0..indented.size.h as usize {
            assert!(indented.coverage[row * w..row * w + 10].iter().all(|&c| c == 0), "row {row}");
        }
        // The caret follows: the position after the first character moved by the same amount.
        let a = caret_position(&params("I\nI"), 1).unwrap().0;
        let b = caret_position(&TextParams { indent: 10.0, ..params("I\nI") }, 1).unwrap().0;
        assert!((b - a - 10.0).abs() < 1e-3);
    }

    #[test]
    fn a_horizontal_edge_covers_a_pixel_fully_inside_and_partly_on_the_border() {
        // 一個 4 × 2.5 的方塊:上面兩列全滿,第三列半滿。
        let mut a = Accum::new(6, 4);
        let (x0, x1, y0, y1) = (1.0, 5.0, 0.0, 2.5);
        for (p, q) in [((x0, y0), (x1, y0)), ((x1, y0), (x1, y1)), ((x1, y1), (x0, y1)), ((x0, y1), (x0, y0))] {
            a.line(p, q);
        }
        let c = a.coverage(true);
        assert_eq!(&c[0..6], [0, 255, 255, 255, 255, 0]);
        assert_eq!(&c[12..18], [0, 128, 128, 128, 128, 0]);
        assert!(c[18..].iter().all(|&v| v == 0));
        // 反鋸齒關:半滿的列取成滿。
        assert_eq!(&a.coverage(false)[12..18], [0, 255, 255, 255, 255, 0]);
    }

    #[test]
    fn empty_text_and_bad_sizes_are_refused() {
        assert!(render(&params("  \n")).is_err());
        assert!(render(&TextParams { size: 0.0, ..params("a") }).is_err());
    }

    #[test]
    fn text_is_laid_out_in_lines_and_drawn_dark_on_nothing() {
        // 需要系統字型(Windows 一定有)。
        let one = render(&TextParams { size: 40.0, ..params("Hi") }).expect("a system font is needed");
        let two = render(&TextParams { size: 40.0, ..params("Hi\nHi") }).unwrap();
        assert_eq!(two.size.w, one.size.w);
        assert!(two.size.h >= 2 * one.size.h - 1 && two.size.h <= 2 * one.size.h + 1, "{:?} {:?}", one.size, two.size);
        assert!(one.coverage.iter().any(|&c| c > 200) && one.coverage.iter().any(|&c| c == 0));
        let wide = render(&TextParams { size: 40.0, letter_spacing: 10.0, ..params("Hi") }).unwrap();
        assert!(wide.size.w >= one.size.w + 19);
    }

    #[test]
    fn justification_moves_short_lines_within_the_widest_one() {
        let left = render(&TextParams { size: 30.0, justify: TextJustify::Left, ..params("WWWWWW\ni") }).expect("a system font is needed");
        let right = render(&TextParams { size: 30.0, justify: TextJustify::Right, ..params("WWWWWW\ni") }).unwrap();
        let ink_x = |r: &Rendered| {
            let row = r.size.h as usize * 3 / 4; // 第二行中間
            (0..r.size.w as usize).find(|&x| r.coverage[row * r.size.w as usize + x] > 128)
        };
        assert!(ink_x(&right).unwrap() > ink_x(&left).unwrap() + 20, "{:?} {:?}", ink_x(&left), ink_x(&right));
    }
}
