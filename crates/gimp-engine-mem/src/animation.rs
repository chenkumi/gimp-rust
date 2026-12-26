//! 動畫圖層的最佳化、還原與背景抽取(移植自 `plug-ins/common/animation-optimize.c`
//! `do_optimizations`,GPL-3.0-or-later)。結果是一張新影像,原影像不動。
//!
//! 一個頂層圖層是一格(最下面是第一格);名稱裡的 `(100ms)` 是延遲(沒寫或 0 當 100),
//! `(replace)` 表示先清掉前一格。像素以 8-bit 處理,alpha 以 128 為界。
//! 差異:背景色的判定看整個 RGB(灰階的三色版相同,結果一樣)。

use gimp_engine::command::AnimationOp;
use gimp_engine::extension::{LoadedImage, LoadedLayer};
use gimp_engine::{EngineError, Point, Result, Size};

use crate::raster_formats::single_layer;

pub(crate) struct Frame {
    pub name: String,
    pub offset: Point,
    pub size: Size,
    pub rgba: Vec<u8>,
}

/// `is_ms_tag`:`at` 開頭的 `( 123 ms )`,回傳數值與標籤長度。
fn ms_tag(at: &[u8]) -> Option<(u32, usize)> {
    let mut i = 0;
    let spaces = |i: &mut usize| while at.get(*i) == Some(&b' ') { *i += 1 };
    (at.first() == Some(&b'(')).then_some(())?;
    i += 1;
    spaces(&mut i);
    let start = i;
    let mut sum = 0u32;
    while let Some(d) = at.get(i).filter(|c| c.is_ascii_digit()) {
        sum = sum.saturating_mul(10).saturating_add(u32::from(d - b'0'));
        i += 1;
    }
    (i > start).then_some(())?;
    spaces(&mut i);
    at.get(i..i + 2).filter(|u| u.eq_ignore_ascii_case(b"ms"))?;
    i += 2;
    spaces(&mut i);
    (at.get(i) == Some(&b')')).then_some((sum, i + 1))
}

fn disposal_tag(at: &str) -> Option<(bool, usize)> {
    [("(combine)", false), ("(replace)", true)].into_iter().find(|(t, _)| at.get(..t.len()).is_some_and(|s| s.eq_ignore_ascii_case(t))).map(|(t, r)| (r, t.len()))
}

/// 圖層名稱上的影格時間(`(100ms)`;沒寫就是 100)。
pub fn duration(name: &str) -> u32 {
    name.char_indices().find_map(|(i, _)| ms_tag(&name.as_bytes()[i..])).map(|t| t.0).filter(|&ms| ms > 0).unwrap_or(100)
}

fn replaces(name: &str) -> bool {
    name.char_indices().find_map(|(i, _)| disposal_tag(&name[i..])).is_some_and(|t| t.0)
}

fn strip(name: &str, tag: impl Fn(&str) -> Option<usize>) -> String {
    let mut out = String::new();
    let mut i = 0;
    while let Some(c) = name[i..].chars().next() {
        match tag(&name[i..]) {
            Some(n) => i += n,
            None => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

fn timed(name: &str, ms: u32, frame: usize, combine: bool) -> String {
    let base = strip(&strip(name, |s| disposal_tag(s).map(|t| t.1)), |s| ms_tag(s.as_bytes()).map(|t| t.1));
    let mode = if frame == 0 { "" } else if combine { "(combine)" } else { "(replace)" };
    format!("{base}({ms}ms){mode}")
}

/// `compose_row` 對整張畫布:不透明(alpha ≥ 128)的像素蓋上去。
fn compose(canvas: &mut [[u8; 4]], w: usize, h: usize, frame: &Frame, replace: bool) {
    if replace {
        canvas.fill([0; 4]);
    }
    for y in 0..frame.size.h as usize {
        for x in 0..frame.size.w as usize {
            let (cx, cy) = (x as i64 + i64::from(frame.offset.x), y as i64 + i64::from(frame.offset.y));
            let at = (y * frame.size.w as usize + x) * 4;
            let p = &frame.rgba[at..at + 4];
            if p[3] & 128 != 0 && (0..w as i64).contains(&cx) && (0..h as i64).contains(&cy) {
                canvas[cy as usize * w + cx as usize] = [p[0], p[1], p[2], 255];
            }
        }
    }
}

fn layer(name: String, offset: Point, size: Size, rgba: Vec<u8>) -> LoadedLayer {
    let mut layer = single_layer(size, rgba, true, None, None).layers.remove(0);
    layer.name = name;
    layer.offset = offset;
    layer
}

/// `frames` 由下(第一格)到上。
pub(crate) fn run(frames: &[Frame], canvas: Size, op: AnimationOp) -> Result<LoadedImage> {
    let (w, h) = (canvas.w as usize, canvas.h as usize);
    if frames.is_empty() {
        return Err(EngineError::NotAllowed("the image has no layers".into()));
    }
    if (w * h).saturating_mul(frames.len()) > 1 << 28 {
        return Err(EngineError::NotAllowed("the animation is too large".into()));
    }
    let origin = Point { x: 0, y: 0 };

    // 背景是每個位置最常見的不透明顏色(同票取先出現的)。
    let backdrop = matches!(op, AnimationOp::FindBackdrop | AnimationOp::RemoveBackdrop).then(|| {
        let mut built = vec![[0u8; 4]; w * h];
        let composed: Vec<Vec<[u8; 4]>> = frames.iter().map(|f| {
            // 每一列各自合成,與逐格累積相同。
            compose(&mut built, w, h, f, replaces(&f.name));
            built.clone()
        }).collect();
        (0..w * h).map(|i| {
            let mut seen: Vec<([u8; 3], u32)> = Vec::new();
            for p in composed.iter().map(|f| f[i]).filter(|p| p[3] >= 128) {
                let color = [p[0], p[1], p[2]];
                match seen.iter_mut().find(|s| s.0 == color) {
                    Some(s) => s.1 += 1,
                    None => seen.push((color, 1)),
                }
            }
            seen.iter().fold(None::<([u8; 3], u32)>, |best, &s| if best.is_none_or(|b| s.1 > b.1) { Some(s) } else { best })
                .map_or([255, 0, 255, 0], |(c, _)| [c[0], c[1], c[2], 255])
        }).collect::<Vec<[u8; 4]>>()
    });

    let mut layers = Vec::new();
    if op == AnimationOp::FindBackdrop {
        layers.push(layer("Backgroundx".into(), origin, canvas, backdrop.iter().flatten().flatten().copied().collect()));
    } else {
        let mut this = vec![[0u8; 4]; w * h];
        let mut last = vec![[0u8; 4]; w * h];
        let mut cumulated = 0;
        for (n, frame) in frames.iter().enumerate() {
            let delay = duration(&frame.name);
            compose(&mut this, w, h, frame, replaces(&frame.name));
            if let (AnimationOp::RemoveBackdrop, Some(back)) = (op, &backdrop) {
                for (p, b) in this.iter_mut().zip(back) {
                    if p[..3] == b[..3] {
                        p[3] = 0;
                    }
                }
            }
            let mut out = this.clone();
            let mut bounds = (0, 0, w, h);
            let mut combine = false;
            if n > 0 && matches!(op, AnimationOp::Optimize | AnimationOp::OptimizeDifference) {
                combine = true;
                let empty = (w, h, 0, 0);
                let (mut keep_box, mut opaque_box) = (empty, empty);
                let grow = |b: &mut (usize, usize, usize, usize), x: usize, y: usize| *b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
                for y in 0..h {
                    for x in 0..w {
                        let i = y * w + x;
                        let (now, was) = (this[i][3] & 128 != 0, last[i][3] & 128 != 0);
                        let (keep, opaque) = match (now, was) {
                            (false, false) => (false, false),
                            (false, true) => {
                                combine = false;
                                (true, false)
                            }
                            (true, false) => (true, true),
                            (true, true) => (this[i][..3] != last[i][..3], true),
                        };
                        if opaque {
                            grow(&mut opaque_box, x, y);
                        }
                        if keep {
                            grow(&mut keep_box, x, y);
                        } else {
                            out[i][3] = 0;
                        }
                    }
                }
                bounds = if combine { keep_box } else { opaque_box };
                if combine && op == AnimationOp::Optimize {
                    // 把與左右鄰居同色的透明像素填回去,讓逐列壓縮更好(bug 66367)。
                    for y in bounds.1..bounds.3 {
                        let pad = |out: &mut Vec<[u8; 4]>, x: usize, from: usize| {
                            let (i, j) = (y * w + x, y * w + from);
                            if out[i][3] & 128 == 0 && out[j][3] & 128 != 0 && last[i][3] & 128 != 0 && out[j][..3] == last[i][..3] {
                                out[i] = last[i];
                            }
                        };
                        for x in bounds.0 + 1..bounds.2 {
                            pad(&mut out, x, x - 1);
                        }
                        for x in (bounds.0..bounds.2.saturating_sub(1)).rev() {
                            pad(&mut out, x, x + 1);
                        }
                    }
                }
                if !combine {
                    out = this.clone();
                }
            }
            last.copy_from_slice(&this);
            if bounds.2 <= bounds.0 || bounds.3 <= bounds.1 {
                // 沒有變化的格併進前一格的延遲。
                cumulated += delay;
                if let Some(l) = layers.last_mut() {
                    let l: &mut LoadedLayer = l;
                    l.name = timed(&l.name, cumulated, n, combine);
                }
                continue;
            }
            cumulated = delay;
            let size = Size { w: (bounds.2 - bounds.0) as u32, h: (bounds.3 - bounds.1) as u32 };
            let pixels = (bounds.1..bounds.3).flat_map(|y| out[y * w + bounds.0..y * w + bounds.2].iter().flatten().copied()).collect();
            layers.push(layer(timed(&frame.name, delay, n, combine), Point { x: bounds.0 as i32, y: bounds.1 as i32 }, size, pixels));
        }
    }
    // 圖層清單由上到下。
    layers.reverse();
    let mut image = single_layer(canvas, vec![], true, None, None);
    image.layers = layers;
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optimize_keeps_only_the_changed_box_and_folds_equal_frames() {
        let size = Size { w: 3, h: 1 };
        let frame = |name: &str, colors: [u8; 3]| Frame { name: name.into(), offset: Point { x: 0, y: 0 }, size, rgba: colors.iter().flat_map(|&v| [v, v, v, 255]).collect() };
        let frames = [frame("a (40ms)", [1, 1, 1]), frame("b", [1, 1, 1]), frame("c (20ms)", [1, 9, 1])];
        let image = run(&frames, size, AnimationOp::OptimizeDifference).unwrap();
        let got: Vec<_> = image.layers.iter().map(|l| (l.name.as_str(), l.offset.x)).collect();
        // 第二格沒變化:時間併進第一格(標成 combine,同原版);第三格只剩改變的那個像素。
        assert_eq!(got, [("c (20ms)(combine)", 1), ("a (140ms)(combine)", 0)]);
        assert_eq!(run(&frames, size, AnimationOp::FindBackdrop).unwrap().layers.len(), 1);
    }
}
