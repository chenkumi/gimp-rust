//! 圖層的色階分佈圖(Windows > Dockable Dialogs > Histogram)。
//!
//! 移植自 GIMP(GPL-3.0-or-later)`app/core/gimphistogram.c`(`gimp_histogram_calculate_area`、
//! `gimp_histogram_get_count / mean / median / std_dev / maximum / value`)與 `gimpdrawable-histogram.c`:
//! 算的是圖層自己的像素(不含圖層遮罩、不含效果堆疊),範圍受選取範圍限制,選取值當權重;
//! 色版 Value / Red / Green / Blue / Luminance 以 Alpha 加權,Alpha 色版本身不加權。
//! 8 位元 256 格,其他精度 1024 格,依圖層自己的儲存值分格(線性精度分線性值)。
//!
//! 未對齊:
//! - Luminance 以 sRGB 解碼後的 Rec.709 係數算(babl 的 `Y`),假設色彩空間是 sRGB。
//! - 灰階影像當成 R = G = B 的 RGB 處理(GIMP 只有 Value 與 Alpha 兩個色版)。
//! - 沒有拖曳選取分佈圖範圍(`view->start / end`):統計一律算整個範圍。

use gimp_engine::{DocId, EngineError, LayerId, Rect, Result};

use crate::{MemEngine, STORE_TILE};
use gimp_engine::TileCoord;

pub const BINS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistogramChannel {
    Value,
    Red,
    Green,
    Blue,
    Alpha,
    Luminance,
    /// 三色版疊在一起(`GIMP_HISTOGRAM_RGB`)。
    Rgb,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Histogram {
    /// 依 Value、Red、Green、Blue、Alpha、Luminance 順序,各 [`Histogram::len`] 格。
    bins: [Vec<f64>; 6],
}

impl Default for Histogram {
    fn default() -> Self {
        Self::new(BINS)
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

impl Histogram {
    fn new(bins: usize) -> Self {
        Histogram { bins: std::array::from_fn(|_| vec![0.0; bins]) }
    }

    /// 格數。
    pub fn len(&self) -> usize {
        self.bins[0].len()
    }

    pub fn is_empty(&self) -> bool {
        self.bins[0].is_empty()
    }

    /// 一個像素(非預乘的儲存值),權重 `mask`(0..1);`linear` = 儲存值是線性光。
    fn add(&mut self, p: [f64; 4], linear: bool, mask: f64) {
        let last = (self.len() - 1) as f64;
        let bin = |v: f64| (v.clamp(0.0, 1.0) * last + 0.5) as usize;
        let w = p[3].clamp(0.0, 1.0) * mask;
        self.bins[0][bin(p[0].max(p[1]).max(p[2]))] += w;
        self.bins[1][bin(p[0])] += w;
        self.bins[2][bin(p[1])] += w;
        self.bins[3][bin(p[2])] += w;
        self.bins[4][bin(p[3])] += mask;
        let [r, g, b] = [p[0], p[1], p[2]].map(|v| if linear { v } else { srgb_to_linear(v as f32) as f64 });
        self.bins[5][bin(0.2126 * r + 0.7152 * g + 0.0722 * b)] += w;
    }

    fn rgb_sum(&self, bin: usize) -> f64 {
        self.bins[1][bin] + self.bins[2][bin] + self.bins[3][bin]
    }

    fn slot(ch: HistogramChannel) -> usize {
        match ch {
            HistogramChannel::Value | HistogramChannel::Rgb => 0,
            HistogramChannel::Red => 1,
            HistogramChannel::Green => 2,
            HistogramChannel::Blue => 3,
            HistogramChannel::Alpha => 4,
            HistogramChannel::Luminance => 5,
        }
    }

    /// `gimp_histogram_get_value`:Rgb 取三色版在該格的最小值。
    pub fn value(&self, ch: HistogramChannel, bin: usize) -> f64 {
        if bin >= self.len() {
            return 0.0;
        }
        match ch {
            HistogramChannel::Rgb => self.bins[1][bin].min(self.bins[2][bin]).min(self.bins[3][bin]),
            _ => self.bins[Self::slot(ch)][bin],
        }
    }

    /// 該格在「統計」裡的量(Rgb 是三色版相加)。
    fn weight(&self, ch: HistogramChannel, bin: usize) -> f64 {
        if ch == HistogramChannel::Rgb { self.rgb_sum(bin) } else { self.bins[Self::slot(ch)][bin] }
    }

    /// `gimp_histogram_get_maximum`:圖形縱軸的上限。
    pub fn maximum(&self, ch: HistogramChannel) -> f64 {
        if ch == HistogramChannel::Rgb {
            return (0..self.len()).flat_map(|i| [self.bins[1][i], self.bins[2][i], self.bins[3][i]]).fold(0.0, f64::max);
        }
        self.bins[Self::slot(ch)].iter().copied().fold(0.0, f64::max)
    }

    /// `gimp_histogram_get_count`(Rgb 是三個色版的總和)。
    pub fn count(&self, ch: HistogramChannel, start: usize, end: usize) -> f64 {
        let end = end.min(self.len() - 1);
        (start..=end).map(|i| self.weight(ch, i)).sum()
    }

    /// `gimp_levels_config_stretch_channel`(Levels 的 Auto):輸入下限是「累積比例最接近 0.6%」的格的下一格,輸入上限是從高端數
    /// 同樣比例的格的前一格,各以 0..1 表示(格 / 255)。沒有像素(總量 0)時兩者都是 0。
    pub fn stretch_range(&self, ch: HistogramChannel) -> (f64, f64) {
        const BIAS: f64 = 0.006;
        let n = self.len();
        let count = self.count(ch, 0, n - 1);
        if count == 0.0 {
            return (0.0, 0.0);
        }
        let last = (n - 1) as f64;
        let (mut low, mut high) = (0.0, 0.0);
        let mut acc = 0.0;
        for i in 0..n - 1 {
            acc += self.weight(ch, i);
            if (acc / count - BIAS).abs() < ((acc + self.weight(ch, i + 1)) / count - BIAS).abs() {
                low = (i + 1) as f64 / last;
                break;
            }
        }
        acc = 0.0;
        for i in (1..n).rev() {
            acc += self.weight(ch, i);
            if (acc / count - BIAS).abs() < ((acc + self.weight(ch, i - 1)) / count - BIAS).abs() {
                high = (i - 1) as f64 / last;
                break;
            }
        }
        (low, high)
    }

    /// `gimp_histogram_get_threshold`(Otsu,全範圍;臨界值的 Auto):回傳 0..=255 的臨界值,取「組間變異最大」的第一格;
    /// 只有一種值(分不出兩組)時是 127。Rgb 用三色版相加。
    pub fn threshold(&self, ch: HistogramChannel) -> usize {
        let n = self.len();
        let hist: Vec<f64> = (0..n).map(|i| self.weight(ch, i)).collect();
        let count: f64 = hist.iter().sum();
        let moment: f64 = hist.iter().enumerate().map(|(i, w)| i as f64 * w).sum();
        let (mut below, mut below_moment, mut best, mut threshold) = (0.0, 0.0, 0.0, (n - 1) / 2);
        for (i, w) in hist.iter().enumerate().take(n - 1) {
            below += w;
            below_moment += i as f64 * w;
            if below > 0.0 && below < count {
                let diff = below_moment / below - (moment - below_moment) / (count - below);
                let variance = diff * diff * below * (count - below);
                if variance > best {
                    (best, threshold) = (variance, i);
                }
            }
        }
        (threshold * 255 + (n - 1) / 2) / (n - 1)
    }

    /// `gimp_histogram_get_mean`:0..1。
    pub fn mean(&self, ch: HistogramChannel, start: usize, end: usize) -> f64 {
        let end = end.min(self.len() - 1);
        let sum: f64 = (start..=end).map(|i| i as f64 / (self.len() - 1) as f64 * self.weight(ch, i)).sum();
        let count = self.count(ch, start, end);
        if count > 0.0 { sum / count } else { sum }
    }

    /// `gimp_histogram_get_median`:0..1;沒有像素時 -1(GIMP 的回傳值)。
    pub fn median(&self, ch: HistogramChannel, start: usize, end: usize) -> f64 {
        let end = end.min(self.len() - 1);
        let count = self.count(ch, start, end);
        let mut sum = 0.0;
        for i in start..=end {
            sum += self.weight(ch, i);
            if sum * 2.0 > count {
                return i as f64 / (self.len() - 1) as f64;
            }
        }
        -1.0
    }

    /// `gimp_histogram_get_std_dev`:0..1。
    pub fn std_dev(&self, ch: HistogramChannel, start: usize, end: usize) -> f64 {
        let end = end.min(self.len() - 1);
        let mean = self.mean(ch, start, end);
        let count = self.count(ch, start, end);
        let count = if count == 0.0 { 1.0 } else { count };
        let dev: f64 = (start..=end).map(|i| self.weight(ch, i) * ((i as f64 / (self.len() - 1) as f64) - mean).powi(2)).sum();
        (dev / count).sqrt()
    }
}

impl MemEngine {
    /// 圖層的色階分佈圖;有選取範圍時只算選取內,選取值當權重。讀的是已提交的內容。
    pub fn histogram(&self, doc: DocId, layer: LayerId) -> Result<Histogram> {
        self.histogram_trc(doc, layer, None)
    }

    /// `histogram`,但紅綠藍先換成線性光(`Some(true)`)或非線性值(`Some(false)`;直方圖面板的 Linear / Perceptual)。
    pub fn histogram_trc(&self, doc: DocId, layer: LayerId, trc: Option<bool>) -> Result<Histogram> {
        let st = self.inner.slot(doc)?.core.lock().unwrap().state().clone();
        let l = st.layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
        let mut h = Histogram::new(if l.bpp == 4 { BINS } else { 1024 });
        let bounds = Rect::new(l.offset.x, l.offset.y, l.size.w, l.size.h);
        let area = match &st.selection {
            Some(s) => {
                let b = s.bounds();
                let (x0, y0) = (bounds.x.max(b.x), bounds.y.max(b.y));
                let (x1, y1) = ((bounds.x + bounds.w as i32).min(b.x + b.w as i32), (bounds.y + bounds.h as i32).min(b.y + b.h as i32));
                if x1 <= x0 || y1 <= y0 {
                    return Ok(h);
                }
                Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
            }
            None => bounds,
        };
        // 浮點在記憶體裡是線性值;非線性浮點文件要看編碼值。
        let encode = st.float_storage_is_encoded();
        let linear = l.raw && !encode;
        let s = STORE_TILE as i32;
        for y in area.y..area.y + area.h as i32 {
            for x in area.x..area.x + area.w as i32 {
                let mask = st.selection.as_ref().map_or(1.0, |sel| sel.get(x, y) as f64 / 255.0);
                if mask <= 0.0 {
                    continue;
                }
                let (lx, ly) = (x - l.offset.x, y - l.offset.y);
                let mut p = [0.0f64; 4];
                if let Some(tile) = l.tiles.get(&TileCoord { tx: (lx / s) as _, ty: (ly / s) as _ }) {
                    let t = &tile[((ly % s) * s + lx % s) as usize * l.bpp..][..l.bpp];
                    p = std::array::from_fn(|c| match l.bpp {
                        4 => t[c] as f64 / 255.0,
                        8 => u16::from_le_bytes([t[c * 2], t[c * 2 + 1]]) as f64 / 65535.0,
                        _ => f32::from_le_bytes([t[c * 4], t[c * 4 + 1], t[c * 4 + 2], t[c * 4 + 3]]) as f64,
                    });
                    if encode {
                        let e = |v: f64| crate::fcomp::encode(v as f32) as f64;
                        p = [e(p[0]), e(p[1]), e(p[2]), p[3]];
                    }
                }
                let stored = match trc {
                    Some(want) if want != linear => {
                        let f = |v: f64| if want { srgb_to_linear(v as f32) as f64 } else { crate::fcomp::encode(v as f32) as f64 };
                        p = [f(p[0]), f(p[1]), f(p[2]), p[3]];
                        want
                    }
                    _ => linear,
                };
                h.add(p, stored, mask);
            }
        }
        Ok(h)
    }

    /// `gimp_histogram_unique_colors`:圖層(有選取時取選取外框內)裡不同像素值的個數。
    pub fn unique_colors(&self, doc: DocId, layer: LayerId) -> Result<u64> {
        let st = self.inner.slot(doc)?.core.lock().unwrap().state().clone();
        let l = st.layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
        let (mut x0, mut y0, mut x1, mut y1) = (0i32, 0i32, l.size.w as i32, l.size.h as i32);
        if let Some(s) = &st.selection {
            let b = s.bounds();
            (x0, y0) = (x0.max(b.x - l.offset.x), y0.max(b.y - l.offset.y));
            (x1, y1) = (x1.min(b.x + b.w as i32 - l.offset.x), y1.min(b.y + b.h as i32 - l.offset.y));
        }
        let s = STORE_TILE as i32;
        let empty = vec![0u8; l.bpp];
        let mut seen = std::collections::HashSet::<&[u8]>::new();
        for ly in y0..y1 {
            for lx in x0..x1 {
                let px = match l.tiles.get(&TileCoord { tx: (lx / s) as _, ty: (ly / s) as _ }) {
                    Some(tile) => &tile[((ly % s) * s + lx % s) as usize * l.bpp..][..l.bpp],
                    None => &empty[..],
                };
                seen.insert(px);
            }
        }
        Ok(seen.len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `gimp_histogram_get_threshold`:兩群值之間分開,取第一個讓組間變異最大的格。
    #[test]
    fn the_auto_threshold_is_otsus_first_best_bin() {
        let mut h = Histogram::default();
        assert_eq!(h.threshold(HistogramChannel::Value), 127, "no pixels");
        h.bins[0][40] = 10.0;
        h.bins[0][200] = 10.0;
        assert_eq!(h.threshold(HistogramChannel::Value), 40, "every bin in 40..200 ties: the first one");
    }

    /// `gimp_levels_config_stretch_channel`:累積比例最接近 0.6% 的格,下限取它的下一格、上限取前一格。
    #[test]
    fn stretch_range_follows_the_closest_to_point_six_percent_rule() {
        let mut h = Histogram::default();
        for (bin, w) in [(5, 5.0), (6, 5.0), (100, 980.0), (250, 5.0), (251, 5.0)] {
            h.bins[1][bin] = w;
        }
        let (low, high) = h.stretch_range(HistogramChannel::Red);
        assert_eq!((low * 255.0).round(), 6.0, "5/1000 is nearer 0.6% than 10/1000, so bin 5 → the next bin");
        assert_eq!((high * 255.0).round(), 250.0);
        assert_eq!(h.stretch_range(HistogramChannel::Green), (0.0, 0.0), "no pixels in the channel");
    }
}
