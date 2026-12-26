// SPDX-License-Identifier: GPL-3.0-or-later
//! PSD 的圖樣資料(全域區塊 `Patt` / `Pat2` / `Pat3`),給圖樣覆蓋用。`gimp-master` 只認得區塊名稱、不讀內容,格式依
//! Adobe 的檔案格式規格(Patterns、Virtual Memory Array List);索引色的色表位置對照 psd-tools。只支援 8 位元的
//! RGB、灰階與索引色圖樣。

use std::collections::HashMap;
use std::io::Read as _;

/// 一個圖樣:直通 alpha 的 RGBA8。
pub struct Pattern {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// 圖樣邊長上限(Photoshop 的圖樣遠小於此),擋掉壞檔案的超大配置。
const MAX_SIDE: usize = 8192;

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
}

/// 解一個圖樣區塊,讀得懂的圖樣以 ID 放進 `into`。
pub fn parse(block: &[u8], into: &mut HashMap<String, Pattern>) {
    let mut all = Bytes(block);
    while let Some(len) = all.u32() {
        let Some(body) = all.take(len as usize) else { return };
        // 每個圖樣補齊到 4 位元組。
        all.take((4 - len as usize % 4) % 4);
        if let Some((id, pattern)) = one(Bytes(body)) {
            into.insert(id, pattern);
        }
    }
}

fn one(mut b: Bytes) -> Option<(String, Pattern)> {
    if b.u32()? != 1 {
        return None;
    }
    let mode = b.u32()?;
    let (h, w) = (b.u16()? as usize, b.u16()? as usize);
    let name = b.u32()? as usize;
    b.take(name.checked_mul(2)?)?;
    let id = b.u8()? as usize;
    let id = String::from_utf8_lossy(b.take(id)?).into_owned();
    // 索引色:ID 後面是 256 色的色表與 4 個位元組。
    let table = if mode == 2 {
        let table = b.take(768)?;
        b.take(4)?;
        Some(table)
    } else {
        None
    };
    let colors = match mode {
        1 | 2 => 1,
        3 => 3,
        _ => return None,
    };
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    // Virtual Memory Array List:版本、長度、矩形、色版數,接著「色版數 + 2」個陣列(多的兩個是遮罩與透明)。
    if b.u32()? != 3 {
        return None;
    }
    b.u32()?;
    b.take(16)?;
    let count = (b.u32()? as usize).min(56) + 2;
    let mut planes = Vec::new();
    for index in 0..count {
        if b.u32()? == 0 {
            continue;
        }
        let len = b.u32()? as usize;
        if len == 0 {
            continue;
        }
        let mut a = Bytes(b.take(len)?);
        let depth = a.u32()?;
        a.take(16 + 2)?;
        let compression = a.u8()?;
        if depth != 8 {
            return None;
        }
        planes.push((index, plane(a.0, compression, w, h)?));
    }
    if planes.len() < colors {
        return None;
    }
    let alpha = planes.get(colors).map(|p| &p.1);
    let rgba = (0..w * h)
        .flat_map(|i| {
            let c = |k: usize| {
                let v = planes[if colors == 1 { 0 } else { k }].1[i];
                table.map_or(v, |t| t[v as usize * 3 + k])
            };
            [c(0), c(1), c(2), alpha.map_or(255, |a| a[i])]
        })
        .collect();
    Some((id, Pattern { w, h, rgba }))
}

/// 一個色版:0 不壓縮,1 是每列長度(u16)加 PackBits。
fn plane(data: &[u8], compression: u8, w: usize, h: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(w * h);
    match compression {
        0 => out.extend_from_slice(data.get(..w * h)?),
        1 => {
            let mut b = Bytes(data);
            let counts: Vec<usize> = (0..h).map(|_| b.u16().map(usize::from)).collect::<Option<_>>()?;
            for n in counts {
                let end = out.len() + w;
                let mut row = Bytes(b.take(n)?);
                while out.len() < end {
                    let Some(head) = row.u8() else { break };
                    if head < 128 {
                        out.extend_from_slice(row.take(head as usize + 1)?);
                    } else if head > 128 {
                        let value = row.u8()?;
                        out.extend(std::iter::repeat_n(value, 257 - head as usize));
                    }
                }
                out.resize(end, 0);
            }
        }
        _ => {
            flate2::read::ZlibDecoder::new(data).take((w * h) as u64).read_to_end(&mut out).ok()?;
            out.resize(w * h, 0);
        }
    }
    Some(out)
}

/// 在圖樣座標 `(u, v)`(像素中心)做平鋪的雙線性取樣;透明度加權。
pub fn sample(p: &Pattern, u: f32, v: f32) -> [f32; 4] {
    let (u, v) = (u - 0.5, v - 0.5);
    let (x0, y0) = (u.floor(), v.floor());
    let (fx, fy) = (u - x0, v - y0);
    let mut sum = [0.0f32; 4];
    for (dx, dy, weight) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
        let x = (x0 as i64 + dx).rem_euclid(p.w as i64) as usize;
        let y = (y0 as i64 + dy).rem_euclid(p.h as i64) as usize;
        let px = &p.rgba[(y * p.w + x) * 4..][..4];
        let a = px[3] as f32 / 255.0 * weight;
        for k in 0..3 {
            sum[k] += px[k] as f32 * a;
        }
        sum[3] += a;
    }
    if sum[3] > 0.0 {
        for k in 0..3 {
            sum[k] /= sum[3] * 255.0;
        }
    }
    sum
}
