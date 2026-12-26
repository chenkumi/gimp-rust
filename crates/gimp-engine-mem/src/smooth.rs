//! Colors > Info > Smooth Palette(移植自 `plug-ins/common/smooth-palette.c`,GPL-3.0-or-later)。
//!
//! 與原版的差異:亂數不是 GLib 的 Mersenne Twister(原版本來就每次不同);結果是 8-bit 影像。

use crate::fcomp::{decode, encode};

const TRY_SIZE: usize = 10_000;

struct Rand(u64);

impl Rand {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

fn diff(a: [f32; 4], b: [f32; 4]) -> f32 {
    (0..4).map(|k| (a[k] - b[k]) * (a[k] - b[k])).sum()
}

/// `pixels` 是 RGBA8 的取樣範圍;回傳一列 `width` 個顏色(RGBA8)。
pub(crate) fn palette(pixels: &[u8], width: usize, tries: u32, seed: u64) -> Vec<u8> {
    let mut rand = Rand(seed | 1);
    let count = pixels.len() / 4;
    let original: Vec<[f32; 4]> = (0..width)
        .map(|_| {
            let p = &pixels[rand.below(count) * 4..][..4];
            [decode(f32::from(p[0]) / 255.0), decode(f32::from(p[1]) / 255.0), decode(f32::from(p[2]) / 255.0), f32::from(p[3]) / 255.0]
        })
        .collect();
    let mut best: (f32, Vec<[f32; 4]>) = (f32::INFINITY, original.clone());
    for _ in 0..tries {
        let mut pal = original.clone();
        for i in 1..width {
            pal.swap(i, rand.below(width));
        }
        let mut len: f32 = (1..width).map(|i| diff(pal[i], pal[i - 1])).sum();
        // 端點不動;至少要有 3 色才有可交換的位置。
        for _ in 0..if width > 3 { TRY_SIZE } else { 0 } {
            let (i0, i1) = (1 + rand.below(width - 2), 1 + rand.below(width - 2));
            let d = |a: usize, b: usize| diff(pal[a], pal[b]);
            let (as_is, swapped) = if i0 == i1 + 1 {
                (d(i1 - 1, i1) + d(i0, i0 + 1), d(i1 - 1, i0) + d(i1, i0 + 1))
            } else if i1 == i0 + 1 {
                (d(i0 - 1, i0) + d(i1, i1 + 1), d(i0 - 1, i1) + d(i0, i1 + 1))
            } else {
                (d(i0, i0 + 1) + d(i0, i0 - 1) + d(i1, i1 + 1) + d(i1, i1 - 1), d(i1, i0 + 1) + d(i1, i0 - 1) + d(i0, i1 + 1) + d(i0, i1 - 1))
            };
            if swapped < as_is {
                pal.swap(i0, i1);
                len += swapped - as_is;
            }
        }
        if len < best.0 {
            best = (len, pal);
        }
    }
    let mut pal = best.1;
    if width > 3 {
        for _ in 1..4 * width {
            let i0 = 1 + rand.below(width - 3);
            let i1 = i0 + 1;
            if diff(pal[i0 - 1], pal[i1]) + diff(pal[i0], pal[i1 + 1]) < diff(pal[i0 - 1], pal[i0]) + diff(pal[i1], pal[i1 + 1]) {
                pal.swap(i0, i1);
            }
        }
    }
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    pal.iter().flat_map(|p| [to8(encode(p[0])), to8(encode(p[1])), to8(encode(p[2])), to8(p[3])]).collect()
}
