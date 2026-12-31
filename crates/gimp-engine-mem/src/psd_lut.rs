// SPDX-License-Identifier: GPL-3.0-or-later
//! Photoshop 的「顏色查詢」調整圖層(`clrL`)。GIMP 不支援。
//!
//! Photoshop 依區塊裡附的 device link 描述檔算畫面;這裡照 psd-tools(MIT)`composite/adjustments.py` 的
//! `_parse_device_link` 與 `_tetrahedral`:只認 RGB → RGB、`A2B0` 是 `mAB ` 的描述檔。濾鏡參數 `block` 是整個
//! `clrL` 區塊的十六進位,寫回 PSD 時原樣寫出。

/// ICC 的 `curv` / `para` 元素。
enum Curve {
    Identity,
    Gamma(f32),
    Table(Vec<f32>),
    Parametric(u16, [f32; 7]),
}

impl Curve {
    fn apply(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        match self {
            Curve::Identity => x,
            Curve::Gamma(g) => x.powf(*g),
            Curve::Table(t) => {
                let at = x * (t.len() - 1) as f32;
                let i = (at as usize).min(t.len() - 2);
                t[i] + (t[i + 1] - t[i]) * (at - i as f32)
            }
            Curve::Parametric(function, [g, a, b, c, d, e, f]) => {
                let power = || (a * x + b).max(0.0).powf(*g);
                let y = match function {
                    0 => x.powf(*g),
                    1 => if x >= -b / a { power() } else { 0.0 },
                    2 => if x >= -b / a { power() + c } else { *c },
                    3 => if x >= *d { power() } else { c * x },
                    _ => if x >= *d { power() + e } else { c * x + f },
                };
                if y.is_nan() { 0.0 } else { y.clamp(0.0, 1.0) }
            }
        }
    }
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// s15.16 定點數。
fn fixed(d: &[u8], at: usize) -> Option<f32> {
    Some(be32(d, at)? as i32 as f32 / 65536.0)
}

/// 從 `at` 起的三條曲線,每條補齊到 4 的倍數。
fn curves(tag: &[u8], mut at: usize) -> Option<[Curve; 3]> {
    let mut one = || {
        let (curve, size) = match tag.get(at..at + 4)? {
            b"curv" => {
                let n = be32(tag, at + 8)? as usize;
                let values = tag.get(at + 12..at.checked_add(12)?.checked_add(n.checked_mul(2)?)?)?;
                let table: Vec<f32> = values.chunks_exact(2).map(|v| f32::from(u16::from_be_bytes([v[0], v[1]]))).collect();
                let curve = match table.as_slice() {
                    [] => Curve::Identity,
                    [gamma] => Curve::Gamma(gamma / 256.0),
                    _ => Curve::Table(table.into_iter().map(|v| v / 65535.0).collect()),
                };
                (curve, (12 + 2 * n + 3) & !3)
            }
            b"para" => {
                let function = be16(tag, at + 8)?;
                let n = *[1, 3, 4, 5, 7].get(function as usize)?;
                let mut values = [0.0; 7];
                for (i, v) in values.iter_mut().take(n).enumerate() {
                    *v = fixed(tag, at + 12 + 4 * i)?;
                }
                (Curve::Parametric(function, values), 12 + 4 * n)
            }
            _ => return None,
        };
        at += size;
        Some(curve)
    };
    Some([one()?, one()?, one()?])
}

struct Clut {
    grid: [usize; 3],
    table: Vec<f32>,
}

impl Clut {
    /// 四面體內插。
    fn apply(&self, x: [f32; 3]) -> [f32; 3] {
        let top = self.grid.map(|n| n - 1);
        let pos: [f32; 3] = std::array::from_fn(|i| x[i].clamp(0.0, 1.0) * top[i] as f32);
        let base: [usize; 3] = std::array::from_fn(|i| (pos[i] as usize).min(top[i].saturating_sub(1)));
        let frac: [f32; 3] = std::array::from_fn(|i| pos[i] - base[i] as f32);
        let mut order = [0, 1, 2];
        order.sort_by(|a, b| frac[*b].total_cmp(&frac[*a]));
        let vertex = |c: [usize; 3]| {
            let c: [usize; 3] = std::array::from_fn(|i| c[i].min(top[i]));
            let at = ((c[0] * self.grid[1] + c[1]) * self.grid[2] + c[2]) * 3;
            [self.table[at], self.table[at + 1], self.table[at + 2]]
        };
        let mut corner = base;
        let first = vertex(corner);
        let mut out = first.map(|v| v * (1.0 - frac[order[0]]));
        for step in 0..3 {
            corner[order[step]] += 1;
            let next = if step < 2 { frac[order[step + 1]] } else { 0.0 };
            let (weight, value) = (frac[order[step]] - next, vertex(corner));
            out = std::array::from_fn(|i| out[i] + weight * value[i]);
        }
        out
    }
}

/// device link 描述檔的 `mAB ` 元素:A 曲線 → 查表 → M 曲線 → 矩陣 → B 曲線。
pub(crate) struct DeviceLink {
    a: Option<[Curve; 3]>,
    clut: Option<Clut>,
    m: Option<[Curve; 3]>,
    matrix: Option<[f32; 12]>,
    b: Option<[Curve; 3]>,
}

impl DeviceLink {
    fn parse(profile: &[u8]) -> Option<DeviceLink> {
        if profile.get(12..24)? != b"linkRGB RGB " {
            return None;
        }
        let count = be32(profile, 128)? as usize;
        let entry = profile.get(132..)?.chunks_exact(12).take(count).find(|e| &e[..4] == b"A2B0")?;
        let (offset, size) = (be32(entry, 4)? as usize, be32(entry, 8)? as usize);
        let tag = profile.get(offset..offset.checked_add(size)?)?;
        if tag.get(..4)? != b"mAB " || tag.get(8..10)? != [3, 3] {
            return None;
        }
        // B、矩陣、M、查表、A 的位移;0 是沒有。
        let at: [usize; 5] = [be32(tag, 12)?, be32(tag, 16)?, be32(tag, 20)?, be32(tag, 24)?, be32(tag, 28)?].map(|v| v as usize);
        let set = |o: usize| (o != 0).then_some(o);
        let stage = |o: usize| match set(o) {
            Some(o) => curves(tag, o).map(Some),
            None => Some(None),
        };
        let matrix = match set(at[1]) {
            Some(o) => {
                let mut m = [0.0; 12];
                for (i, v) in m.iter_mut().enumerate() {
                    *v = fixed(tag, o + 4 * i)?;
                }
                Some(m)
            }
            None => None,
        };
        let clut = match set(at[3]) {
            Some(o) => {
                let head = tag.get(o..o + 20)?;
                let grid = [0, 1, 2].map(|i| usize::from(head[i]));
                let width = usize::from(head[16]);
                if grid.contains(&0) || !matches!(width, 1 | 2) {
                    return None;
                }
                let values = tag.get(o + 20..o + 20 + grid.iter().product::<usize>() * 3 * width)?;
                let table = if width == 2 {
                    values.chunks_exact(2).map(|v| f32::from(u16::from_be_bytes([v[0], v[1]])) / 65535.0).collect()
                } else {
                    values.iter().map(|&v| f32::from(v) / 255.0).collect()
                };
                Some(Clut { grid, table })
            }
            None => None,
        };
        Some(DeviceLink { b: stage(at[0])?, matrix, m: stage(at[2])?, clut, a: stage(at[4])? })
    }

    /// `clrL` 區塊:版本、descriptor 版本、descriptor,描述檔在 `profile`。
    pub(crate) fn from_block(block: &[u8]) -> Option<DeviceLink> {
        let d = crate::psd_layerdata::versioned(block.get(2..)?)?;
        match d.get("profile")? {
            crate::psd_layerdata::Data::Raw(profile) => DeviceLink::parse(profile),
            _ => None,
        }
    }

    pub(crate) fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let stage = |x: [f32; 3], c: &Option<[Curve; 3]>| match c {
            Some(c) => std::array::from_fn(|i| c[i].apply(x[i])),
            None => x,
        };
        let mut x = stage(rgb, &self.a);
        if let Some(clut) = &self.clut {
            x = clut.apply(x);
        }
        x = stage(x, &self.m);
        if let Some(m) = &self.matrix {
            x = std::array::from_fn(|j| m[j * 3] * x[0] + m[j * 3 + 1] * x[1] + m[j * 3 + 2] * x[2] + m[9 + j]);
        }
        stage(x, &self.b).map(|v| v.clamp(0.0, 1.0))
    }
}

pub(crate) fn to_hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |c: u8| (c as char).to_digit(16).map(|v| v as u8);
    text.len().is_multiple_of(2).then(|| text.as_bytes().chunks_exact(2).map(|p| Some(digit(p[0])? * 16 + digit(p[1])?)).collect())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_interpolated_between_its_grid_points() {
        // 2×2×2 的表:紅、藍對調。
        let table = (0..8).flat_map(|i| [(i & 1) as f32, ((i >> 1) & 1) as f32, (i >> 2) as f32]).collect();
        let link = DeviceLink { a: None, clut: Some(Clut { grid: [2; 3], table }), m: None, matrix: None, b: None };
        let out = link.apply([0.8, 0.5, 0.2]);
        assert!(out.iter().zip([0.2, 0.5, 0.8]).all(|(a, b)| (a - b).abs() < 1e-6), "{out:?}");
    }
}
