//! 智慧型物件:內嵌來源的連結圖層。來源檔的位元組帶在圖層上,變形與重新載入都從來源重算(不累積取樣損失);
//! PSD 與 XCF 都以圖層的私有區塊 [`PARASITE`] 把來源帶進引擎。GIMP 只認外部檔,讀這種 XCF 看到的是一般點陣。

use std::sync::Arc;

use gimp_engine::extension::{ExtraBlock, PixelBuffer};
use gimp_engine::{Interpolation, Point, Rect, Result, Size};

use crate::linear::Light;
use crate::state::Layer;
use crate::transform::Matrix;

pub(crate) const PARASITE: &str = "gimp-rust-smart-object";
/// PSD 讀入、還沒依來源擺放。
const PLACE: u8 = 0;
/// XCF 存下的連結狀態。
const SAVED: u8 = 1;

pub struct Embedded {
    pub data: Arc<Vec<u8>>,
    /// 來源四周補的透明像素(來源座標),讓濾鏡與樣式畫得到內容外。
    pub pad: u32,
    /// 解碼、轉成文件格式、補邊後的來源;格式不支援時沒有(圖層停在存下的點陣)。
    pub image: Option<Layer>,
    /// PSD 讀入後要做的擺放。
    pub pending: Option<Pending>,
}

/// PSD 的擺放資訊。
#[derive(Clone, Copy, Debug)]
pub struct Pending {
    /// 內容座標(`0..size`)→ 文件座標。
    pub matrix: Matrix,
    pub size: Size,
    /// 樣式與濾鏡畫到內容外的距離(文件像素)。
    pub margin: u32,
    /// 效果堆疊最前面幾個是智慧型濾鏡;大於 0 時圖層的點陣是套完濾鏡的結果,要從來源重畫。
    pub filters: u32,
}

impl PartialEq for Embedded {
    fn eq(&self, other: &Self) -> bool {
        self.pad == other.pad && Arc::ptr_eq(&self.data, &other.data)
    }
}

pub(crate) fn hash(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// parasite 旗標(PERSISTENT)與區塊種類。
fn header(kind: u8) -> Vec<u8> {
    let mut out = 1u32.to_be_bytes().to_vec();
    out.push(kind);
    out
}

fn text(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u32).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn matrix(out: &mut Vec<u8>, m: &Matrix) {
    out.extend(m.iter().flat_map(|v| v.to_be_bytes()));
}

/// PSD 匯入器交給引擎的區塊。
pub(crate) fn place_block(name: &str, p: &Pending, data: &[u8]) -> ExtraBlock {
    let mut out = header(PLACE);
    text(&mut out, name);
    for v in [p.size.w, p.size.h, p.margin, p.filters] {
        out.extend(v.to_be_bytes());
    }
    matrix(&mut out, &p.matrix);
    out.extend_from_slice(data);
    ExtraBlock { key: PARASITE.into(), data: out }
}

/// XCF 存檔用:來源、補邊、變換,以及當時點陣的雜湊(別的軟體改過像素就當作改過)。
pub(crate) fn save_block(link: &crate::state::Link, modified: bool, pixels: &[u8]) -> Option<ExtraBlock> {
    let e = link.embedded.as_ref()?;
    let mut out = header(SAVED);
    text(&mut out, &link.path.to_string_lossy());
    for v in [link.source.w, link.source.h, e.pad] {
        out.extend(v.to_be_bytes());
    }
    out.push(modified as u8);
    out.extend(hash(pixels).to_be_bytes());
    out.push(link.transform.map_or(255, |(_, i)| i as u8));
    matrix(&mut out, &link.transform.map_or([0.0; 9], |(m, _)| m));
    out.extend_from_slice(&e.data);
    Some(ExtraBlock { key: PARASITE.into(), data: out })
}

struct Take<'a>(&'a [u8]);

impl<'a> Take<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = tail;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)?.try_into().ok().map(u32::from_be_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)?.try_into().ok().map(u64::from_be_bytes)
    }
    fn matrix(&mut self) -> Option<Matrix> {
        let mut m = [0.0; 9];
        for v in &mut m {
            *v = f64::from_bits(self.u64()?);
        }
        Some(m)
    }
    fn text(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        Some(String::from_utf8_lossy(self.bytes(n)?).into_owned())
    }
}

/// 區塊 → 圖層的連結;`layer` 的像素已經寫好。
pub(crate) fn link(block: &[u8], layer: &Layer) -> Option<crate::state::Link> {
    let mut t = Take(block);
    t.u32()?;
    let kind = t.u8()?;
    let path = t.text()?.into();
    let (source, transform, pad, pending, pristine);
    if kind == PLACE {
        let size = Size { w: t.u32()?, h: t.u32()? };
        let (margin, filters) = (t.u32()?, t.u32()?);
        pending = Some(Pending { matrix: t.matrix()?, size, margin, filters });
        (source, transform, pad, pristine) = (size, None, 0, true);
    } else {
        source = Size { w: t.u32()?, h: t.u32()? };
        pad = t.u32()?;
        let modified = t.u8()? != 0;
        let saved = t.u64()?;
        let interpolation = t.u8()?;
        let m = t.matrix()?;
        use Interpolation as I;
        transform = [I::None, I::Linear, I::Cubic, I::NoHalo, I::LoHalo].into_iter().find(|&i| i as u8 == interpolation).map(|i| (m, i));
        pristine = !modified && saved == hash(&crate::layer_pixels(layer).data);
        pending = None;
    }
    let rendered = if pristine { layer.tiles.clone() } else { Default::default() };
    let embedded = Some(Arc::new(Embedded { data: Arc::new(t.0.to_vec()), pad, image: None, pending }));
    Some(crate::state::Link { path, rendered, source, transform, embedded })
}

/// 來源四周補 `pad` 個透明像素。
pub(crate) fn pad_layer(image: &Layer, pad: u32) -> Layer {
    if pad == 0 {
        return image.clone();
    }
    let padded = pad_pixels(&crate::layer_pixels(image), pad, 0);
    let mut out = image.clone();
    (out.size, out.has_alpha) = (padded.size, true);
    out.tiles.clear();
    // 格式和 `image` 相同,大小也由 `padded` 決定,不會失敗。
    let _ = crate::write_pixels(&mut out, &padded);
    out
}

/// PSD 讀入的智慧型物件依來源擺放:圖層範圍換成來源(含補邊)變換後的範圍。沒有濾鏡時保留 PSD 的像素,
/// 有濾鏡時像素是套完濾鏡的結果,改用來源重畫。
pub(crate) fn place_layer(st: &mut crate::state::State, at: usize, image: Layer, p: Pending) -> Result<()> {
    let light = st.light();
    let l = &mut st.layers[at];
    let scale = [p.size.w as f64 / f64::from(image.size.w.max(1)), p.size.h as f64 / f64::from(image.size.h.max(1))];
    let m = crate::linked::multiply(&p.matrix, &[scale[0], 0.0, 0.0, scale[1], 0.0, 0.0, 0.0, 0.0, 1.0]);
    // 一個來源像素在文件上最短的長度,把文件距離換回來源距離。
    let (cx, cy) = (f64::from(image.size.w) / 2.0, f64::from(image.size.h) / 2.0);
    let length = |dx: f64, dy: f64| {
        let (a, b) = (map(&m, cx, cy), map(&m, cx + dx, cy + dy));
        (a.0 - b.0).hypot(a.1 - b.1)
    };
    let shortest = length(1.0, 0.0).min(length(0.0, 1.0)).max(1e-3);
    let pad = (f64::from(p.margin) / shortest).ceil().min(2048.0) as u32;
    let image = pad_layer(&image, pad);
    let m = crate::linked::multiply(&m, &[1.0, 0.0, 0.0, 1.0, -f64::from(pad), -f64::from(pad), 0.0, 0.0, 1.0]);
    let transform = (m, Interpolation::Cubic);
    let rendered = render(&image, Some(transform), light)?;
    let delta = Point { x: l.offset.x - rendered.offset.x, y: l.offset.y - rendered.offset.y };
    if let Some(mask) = crate::layermask::pixels(l) {
        let flags = l.mask.as_ref().map_or((false, false, true), |m| (m.show, m.edit, m.apply));
        let moved = place(&mask, delta, rendered.size, mask.data.first().copied().unwrap_or(255));
        l.mask = Some(crate::layermask::from_pixels(&moved, flags, crate::layermask::bytes(l)));
    }
    let tiles = if p.filters == 0 { Some(place(&crate::layer_pixels(l), delta, rendered.size, 0)) } else { None };
    (l.size, l.offset, l.has_alpha) = (rendered.size, rendered.offset, true);
    match tiles {
        Some(buf) => {
            l.tiles.clear();
            crate::write_pixels(l, &buf)?;
        }
        None => l.tiles = rendered.tiles,
    }
    // 漸層樣式的框是圖層座標,圖層左上角移了多少就跟著移。
    for e in &mut l.effects {
        for (key, value) in &mut e.args {
            let by = match key.as_str() {
                "frame-x" => delta.x,
                "frame-y" => delta.y,
                _ => continue,
            };
            if let gimp_engine::Value::Float(v) = value {
                *v += f64::from(by);
            }
        }
    }
    let link = l.link.as_ref().expect("a smart object is a link layer");
    let embedded = Embedded { data: link.embedded.as_ref().expect("embedded").data.clone(), pad, image: Some(image.clone()), pending: None };
    l.link = Some(Arc::new(crate::state::Link { path: link.path.clone(), rendered: l.tiles.clone(), source: image.size, transform: Some(transform), embedded: Some(Arc::new(embedded)) }));
    Ok(())
}

/// 擺不了的智慧型物件:留著 PSD 的點陣(已含濾鏡結果),拿掉智慧型濾鏡。
pub(crate) fn unlink(layer: &mut Layer, filters: u32) {
    layer.effects.drain(..(filters as usize).min(layer.effects.len()));
    layer.link = None;
}

/// 依來源重算的圖層內容:`(分塊, 大小, 左上角)`。
pub(crate) fn render(image: &Layer, transform: Option<(Matrix, Interpolation)>, light: Light) -> Result<Layer> {
    let mut out = image.clone();
    if let Some((m, mut interpolation)) = transform {
        // 只是整數平移時不取樣:cubic 在原尺寸下也會柔化。
        let near = |v: f64, to: f64| (v - to).abs() < 1e-6;
        let shift = [(m[0], 1.0), (m[3], 1.0), (m[1], 0.0), (m[2], 0.0), (m[6], 0.0), (m[7], 0.0), (m[4], m[4].round()), (m[5], m[5].round())];
        if shift.iter().all(|&(v, to)| near(v, to)) {
            interpolation = Interpolation::None;
        }
        crate::transform::transform_layer(&mut out, None, &m, interpolation, light, None, Default::default())?;
    }
    Ok(out)
}

/// 四個角(左上、右上、右下、左下)→ 把 `0..w × 0..h` 對到這個四邊形的矩陣(Heckbert 的正方形對四邊形)。
pub(crate) fn quad_matrix(c: &[f64; 8], w: f64, h: f64) -> Matrix {
    let [x0, y0, x1, y1, x2, y2, x3, y3] = *c;
    let (dx1, dy1, dx2, dy2, sx, sy) = (x1 - x2, y1 - y2, x3 - x2, y3 - y2, x0 - x1 + x2 - x3, y0 - y1 + y2 - y3);
    let den = dx1 * dy2 - dx2 * dy1;
    let (g, k) = if (sx.abs() < 1e-9 && sy.abs() < 1e-9) || den == 0.0 { (0.0, 0.0) } else { ((sx * dy2 - dx2 * sy) / den, (dx1 * sy - sx * dy1) / den) };
    [(x1 - x0 + g * x1) / w, (y1 - y0 + g * y1) / w, (x3 - x0 + k * x3) / h, (y3 - y0 + k * y3) / h, x0, y0, g / w, k / h, 1.0]
}

/// 矩陣把點對到哪裡。
pub(crate) fn map(m: &Matrix, x: f64, y: f64) -> (f64, f64) {
    let w = m[6] * x + m[7] * y + m[8];
    ((m[0] * x + m[2] * y + m[4]) / w, (m[1] * x + m[3] * y + m[5]) / w)
}

/// 透明的邊。
pub(crate) fn pad_pixels(buf: &PixelBuffer, pad: u32, fill: u8) -> PixelBuffer {
    let size = Size { w: buf.size.w + 2 * pad, h: buf.size.h + 2 * pad };
    place(buf, Point { x: pad as i32, y: pad as i32 }, size, fill)
}

/// 把 `buf` 放到大小 `size` 的畫面裡,左上角在 `at`;超出的裁掉,其餘填 `fill`。
pub(crate) fn place(buf: &PixelBuffer, at: Point, size: Size, fill: u8) -> PixelBuffer {
    let bpp = if buf.size.w == 0 || buf.size.h == 0 { 0 } else { buf.data.len() / (buf.size.w as usize * buf.size.h as usize) };
    let mut data = vec![fill; size.w as usize * size.h as usize * bpp];
    let area = Rect::new(at.x, at.y, buf.size.w, buf.size.h);
    let (x0, x1) = (area.x.max(0), (area.x + area.w as i32).min(size.w as i32));
    for y in area.y.max(0)..(area.y + area.h as i32).min(size.h as i32) {
        if x1 <= x0 || bpp == 0 {
            break;
        }
        let from = ((y - area.y) as usize * buf.size.w as usize + (x0 - area.x) as usize) * bpp;
        let to = (y as usize * size.w as usize + x0 as usize) * bpp;
        let n = (x1 - x0) as usize * bpp;
        data[to..to + n].copy_from_slice(&buf.data[from..from + n]);
    }
    PixelBuffer { size, format: buf.format, data }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quad_matrix_maps_the_corners() {
        // 一般四邊形(透視):四個角都要落在原位。
        let c = [10.0, 20.0, 110.0, 25.0, 90.0, 80.0, 15.0, 70.0];
        let m = quad_matrix(&c, 40.0, 30.0);
        for (i, (x, y)) in [(0.0, 0.0), (40.0, 0.0), (40.0, 30.0), (0.0, 30.0)].into_iter().enumerate() {
            let p = map(&m, x, y);
            assert!((p.0 - c[i * 2]).abs() < 1e-9 && (p.1 - c[i * 2 + 1]).abs() < 1e-9, "{p:?}");
        }
    }
}
