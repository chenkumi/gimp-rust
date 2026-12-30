//! 前景選取的預設引擎:closed-form matting(Levin 2006)。
//!
//! 移植自 GEGL `operations/external/matting-levin.c`(LGPL-3.0-or-later,Danny Robson;依 Anat Levin 的方法):
//! `matting_solve_level`、`matting_get_laplacian`、`matting_get_linear_coefficients`、`matting_downsample` /
//! `_upsample` / `_convolve5` / `_fill_borders` / `_erode_range`。參數是 GIMP 傳的 levels = active-levels = 2,
//! 其餘用 GEGL 預設(epsilon 1e-6、radius 1、threshold 0.02、lambda 100)。
//! 三分圖的值照 GIMP 實際送進去的:GIMP 以線性 `Y u8` 畫三分圖(`gimpforegroundselecttool.c`,未知 = 128),
//! GEGL 讀成 `Y'A`,未知因此是 0.7366 而不是 0.502。輸出的 `Y'` 寫進選取遮罩時 GIMP 不做轉換
//! (`gimp_gegl_mask_combine_buffer`),這裡也直接用。
//! 照原樣保留:`matting_convolve5` 寫回時整體往上偏兩列。
//! 未對齊:GEGL 用 UMFPACK 直接解,這裡用 Jacobi 預條件的共軛梯度(殘差 1e-6 或 `CG_LIMIT` 次,起點由較小的影像解出,見 `initial_guess`);
//! 只解未知區外框(加邊界)內的像素,框外全是已知像素。

use gimp_engine::{EngineError, Result};
use rayon::prelude::*;

const EPSILON: f64 = 1e-6;
const RADIUS: usize = 1;
const THRESHOLD: f64 = 0.02;
const LAMBDA: f64 = 100.0;
const MIN_LEVEL_DIAMETER: usize = 30;
const TRIMAP_ALPHA_THRESHOLD: f64 = 0.01;
const CG_LIMIT: usize = 3000;
/// 外框往外多取的像素。
const MARGIN: usize = 16;

/// 一個層級的影像:`w * h` 個像素、每個像素 `n` 個分量。
struct Plane {
    w: usize,
    h: usize,
    n: usize,
    data: Vec<f64>,
}

impl Plane {
    fn new(w: usize, h: usize, n: usize) -> Self {
        Self { w, h, n, data: vec![0.0; w * h * n] }
    }

    fn at(&self, x: usize, y: usize) -> usize {
        (y * self.w + x) * self.n
    }

    fn copy_px(&mut self, from: (usize, usize), to: (usize, usize)) {
        let (a, b) = (self.at(from.0, from.1), self.at(to.0, to.1));
        self.data.copy_within(a..a + self.n, b);
    }

    /// `matting_fill_borders`。
    fn fill_borders(&mut self, radius: usize) {
        let (w, h) = (self.w, self.h);
        if radius >= w / 2 || radius >= h / 2 {
            return;
        }
        for y in 0..=radius {
            for x in 0..w {
                self.copy_px((x, radius + 1), (x, y));
                self.copy_px((x, h - radius - 2), (x, h - y - 1));
            }
        }
        for y in radius..h - radius {
            for x in 0..=radius {
                self.copy_px((radius + 1, y), (x, y));
                self.copy_px((w - radius - 2, y), (w - x - 1, y));
            }
        }
    }

    /// `matting_convolve5`(可分離的 5 點核)。
    fn convolve5(&mut self, kernel: [f64; 5]) {
        let (w, h, n) = (self.w, self.h, self.n);
        if w == 0 || h == 0 {
            return;
        }
        // 兩趟都依列平行;每個像素的加法順序固定,結果與執行緒數無關。
        let mut temp = vec![0.0; w * h * n];
        temp.par_chunks_mut(w * n).zip(self.data.par_chunks(w * n)).for_each(|(out, row)| {
            for x in 2..w.saturating_sub(2) {
                for (i, k) in kernel.iter().enumerate() {
                    for c in 0..n {
                        out[x * n + c] += row[(x + i - 2) * n + c] * k;
                    }
                }
            }
        });
        // 寫回時整體往上偏兩列:第 r 列取自 temp 的第 r … r+4 列。
        self.data.fill(0.0);
        self.data.par_chunks_mut(w * n).take(h.saturating_sub(4)).enumerate().for_each(|(r, out)| {
            for x in 0..w {
                for (i, k) in kernel.iter().enumerate() {
                    for c in 0..n {
                        out[x * n + c] += temp[((r + i) * w + x) * n + c] * k;
                    }
                }
            }
        });
        self.fill_borders(3);
    }

    fn downsample(&self) -> Plane {
        let mut copy = Plane { w: self.w, h: self.h, n: self.n, data: self.data.clone() };
        copy.convolve5([0.0625, 0.25, 0.375, 0.25, 0.0625]);
        let mut out = Plane::new(self.w.div_ceil(2), self.h.div_ceil(2), self.n);
        for y in (0..self.h).step_by(2) {
            for x in (0..self.w).step_by(2) {
                let (to, from) = (out.at(x / 2, y / 2), copy.at(x, y));
                out.data[to..to + self.n].copy_from_slice(&copy.data[from..from + self.n]);
            }
        }
        out
    }

    fn upsample(&self, w: usize, h: usize) -> Plane {
        let mut out = Plane::new(w, h, self.n);
        for y in (1..h).step_by(2) {
            for x in (1..w).step_by(2) {
                let (to, from) = (out.at(x, y), self.at(x / 2, y / 2));
                out.data[to..to + self.n].copy_from_slice(&self.data[from..from + self.n]);
            }
        }
        out.convolve5([0.125, 0.5, 0.75, 0.5, 0.125]);
        out
    }
}

/// 高斯消去(部分樞軸)解 `m x = v`;奇異時那一項取 0。
fn solve<const N: usize>(mut m: [[f64; N]; N], mut v: [f64; N]) -> [f64; N] {
    for col in 0..N {
        let pivot = (col..N).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs())).unwrap_or(col);
        m.swap(col, pivot);
        v.swap(col, pivot);
        if m[col][col].abs() < 1e-300 {
            continue;
        }
        for row in col + 1..N {
            let f = m[row][col] / m[col][col];
            for k in col..N {
                m[row][k] -= f * m[col][k];
            }
            v[row] -= f * v[col];
        }
    }
    let mut x = [0.0; N];
    for row in (0..N).rev() {
        let rest: f64 = (row + 1..N).map(|k| m[row][k] * x[k]).sum();
        x[row] = if m[row][row].abs() < 1e-300 { 0.0 } else { (v[row] - rest) / m[row][row] };
    }
    x
}

/// `matting_get_linear_coefficients`:每個視窗把 alpha 擬合成 `r*c0 + g*c1 + b*c2 + c3`(嶺迴歸)。
fn linear_coefficients(image: &Plane, alpha: &[f64]) -> Plane {
    let (w, h) = (image.w, image.h);
    let mut out = Plane::new(w, h, 4);
    out.data.par_chunks_mut(w * 4).enumerate().take(h - RADIUS).skip(RADIUS).for_each(|(y, out)| {
        for x in RADIUS..w - RADIUS {
            let mut m = [[0.0; 4]; 4];
            let mut v = [0.0; 4];
            for j in y - RADIUS..=y + RADIUS {
                for i in x - RADIUS..=x + RADIUS {
                    let p = image.at(i, j);
                    let row = [image.data[p], image.data[p + 1], image.data[p + 2], 1.0];
                    for a in 0..4 {
                        for b in 0..4 {
                            m[a][b] += row[a] * row[b];
                        }
                        v[a] += row[a] * alpha[j * w + i];
                    }
                }
            }
            for (a, row) in m.iter_mut().enumerate().take(3) {
                row[a] += EPSILON;
            }
            out[x * 4..x * 4 + 4].copy_from_slice(&solve(m, v));
        }
    });
    out.fill_borders(RADIUS);
    out
}

/// 拉普拉斯矩陣:每列是以像素為中心的 5×5 模板。
struct Banded {
    w: usize,
    h: usize,
    rows: Vec<[f64; 25]>,
}

impl Banded {
    /// `matting_get_laplacian`:只有以未知像素為中心的視窗有貢獻,已知像素的對角線加 lambda。
    fn laplacian(image: &Plane, known: &[bool]) -> Self {
        let (w, h) = (image.w, image.h);
        let mut rows = vec![[0.0; 25]; w * h];
        const N: usize = 9;
        // 每塊只寫自己的列,但要走訪會寫到這些列的視窗中心(上下各多一列);累加順序與逐列走訪相同。
        const BLOCK: usize = 32;
        rows.par_chunks_mut(w * BLOCK).enumerate().for_each(|(block, rows)| {
        let first = block * BLOCK;
        let end = first + rows.len() / w;
        for y in first.saturating_sub(1).max(RADIUS)..(end + 1).min(h - RADIUS) {
            for x in RADIUS..w - RADIUS {
                if known[y * w + x] {
                    continue;
                }
                let mut colors = [[0.0; 3]; N];
                let mut mean = [0.0; 3];
                for (k, c) in colors.iter_mut().enumerate() {
                    let p = image.at(x + k % 3 - 1, y + k / 3 - 1);
                    c.copy_from_slice(&image.data[p..p + 3]);
                    for i in 0..3 {
                        mean[i] += c[i] / N as f64;
                    }
                }
                let mut cov = [[0.0; 3]; 3];
                for c in &mut colors {
                    for i in 0..3 {
                        c[i] -= mean[i];
                    }
                    for a in 0..3 {
                        for b in 0..3 {
                            cov[a][b] += c[a] * c[b] / N as f64;
                        }
                    }
                }
                for (a, row) in cov.iter_mut().enumerate() {
                    row[a] += EPSILON / N as f64;
                }
                let inverse_times: [[f64; 3]; N] = colors.map(|c| solve(cov, c));
                for a in 0..N {
                    let line = y + a / 3 - 1;
                    if line < first || line >= end {
                        continue;
                    }
                    let row = (line - first) * w + (x + a % 3 - 1);
                    for b in 0..N {
                        let value = (1.0 + (0..3).map(|i| colors[a][i] * inverse_times[b][i]).sum::<f64>()) / N as f64;
                        let (dx, dy) = ((b % 3) + 2 - (a % 3), (b / 3) + 2 - (a / 3));
                        // L = 各列總和放在對角線,再扣掉每一項。
                        rows[row][dy * 5 + dx] -= value;
                        rows[row][12] += value;
                    }
                }
            }
        }
        });
        for (row, &k) in rows.iter_mut().zip(known) {
            if k {
                row[12] += LAMBDA;
            }
        }
        Self { w, h, rows }
    }

    fn multiply(&self, x: &[f64], out: &mut [f64]) {
        let w = self.w as isize;
        out.par_iter_mut().zip(&self.rows).enumerate().with_min_len(4096).for_each(|(i, (o, row))| {
            let (px, py) = (i % self.w, i / self.w);
            let mut sum = 0.0;
            for dy in 0..5 {
                if py + dy < 2 || py + dy - 2 >= self.h {
                    continue;
                }
                for dx in 0..5 {
                    if px + dx < 2 || px + dx - 2 >= self.w {
                        continue;
                    }
                    sum += row[dy * 5 + dx] * x[(i as isize + (dy as isize - 2) * w + dx as isize - 2) as usize];
                }
            }
            *o = sum;
        });
    }

    /// 預條件共軛梯度,從 `x` 開始。沒有任何項的列(未知又不在任何視窗裡)維持原值。
    fn solve(&self, b: &[f64], x: &mut [f64], is_cancelled: &dyn Fn() -> bool) -> Result<()> {
        let n = b.len();
        let precondition: Vec<f64> = self.rows.iter().map(|r| if r[12].abs() > 1e-12 { 1.0 / r[12] } else { 0.0 }).collect();
        let mut q = vec![0.0; n];
        self.multiply(x, &mut q);
        let mut r: Vec<f64> = b.iter().zip(&q).map(|(b, q)| b - q).collect();
        let mut z: Vec<f64> = r.iter().zip(&precondition).map(|(r, m)| r * m).collect();
        let mut p = z.clone();
        let mut rz: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
        let target = 1e-12 * b.iter().map(|v| v * v).sum::<f64>().max(1.0);
        for i in 0..CG_LIMIT {
            if r.iter().map(|v| v * v).sum::<f64>() <= target {
                break;
            }
            if i % 32 == 0 && is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            self.multiply(&p, &mut q);
            let pq: f64 = p.iter().zip(&q).map(|(a, b)| a * b).sum();
            if pq <= 0.0 {
                break;
            }
            let step = rz / pq;
            for k in 0..n {
                x[k] += step * p[k];
                r[k] -= step * q[k];
                z[k] = r[k] * precondition[k];
            }
            let next: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
            let beta = next / rz;
            rz = next;
            for k in 0..n {
                p[k] = z[k] + beta * p[k];
            }
        }
        Ok(())
    }
}

/// 沒有上一層結果時的起點:縮小一半先解一次(遞迴到太小為止,那時未知像素從 0.5 開始)再放大。
/// 只影響共軛梯度從哪裡出發,不改方程式;GEGL 是直接解,沒有對應的步驟。
fn initial_guess(image: &Plane, trimap: &Plane, is_cancelled: &dyn Fn() -> bool) -> Result<Vec<f64>> {
    let (w, h) = (image.w, image.h);
    if w < 2 * MIN_LEVEL_DIAMETER || h < 2 * MIN_LEVEL_DIAMETER {
        return Ok(trimap.data.chunks_exact(2).map(|t| if t[0] > 0.1 && t[0] < 0.9 { 0.5 } else { t[0] }).collect());
    }
    let small = image.downsample();
    let mut small_trimap = trimap.downsample();
    for v in &mut small_trimap.data {
        *v = v.round();
    }
    let guess = initial_guess(&small, &small_trimap, is_cancelled)?;
    let guess = solve_alpha(&small, &small_trimap, guess, is_cancelled)?;
    let coefficients = linear_coefficients(&small, &guess).upsample(w, h);
    // 放大後邊界一圈沒有值(`upsample` 只填奇數座標再卷積),已知像素直接用三分圖。
    Ok(trimap
        .data
        .chunks_exact(2)
        .enumerate()
        .map(|(i, t)| {
            if t[1] >= TRIMAP_ALPHA_THRESHOLD && !(t[0] > 0.1 && t[0] < 0.9) {
                t[0]
            } else {
                coefficients.data[i * 4 + 3] + (0..3).map(|c| coefficients.data[i * 4 + c] * image.data[i * 3 + c]).sum::<f64>()
            }
        })
        .collect())
}

/// 依三分圖建立拉普拉斯系統,從 `x` 開始解;輸入與輸出都夾到 0..1。
fn solve_alpha(image: &Plane, trimap: &Plane, mut x: Vec<f64>, is_cancelled: &dyn Fn() -> bool) -> Result<Vec<f64>> {
    let known: Vec<bool> = trimap.data.chunks_exact(2).map(|t| t[1] >= TRIMAP_ALPHA_THRESHOLD).collect();
    let b: Vec<f64> = trimap.data.chunks_exact(2).zip(&known).map(|(t, &k)| if k { LAMBDA * t[0] } else { 0.0 }).collect();
    for v in &mut x {
        *v = v.clamp(0.0, 1.0);
    }
    if is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    Banded::laplacian(image, &known).solve(&b, &mut x, is_cancelled)?;
    for v in &mut x {
        *v = v.clamp(0.0, 1.0);
    }
    Ok(x)
}

/// `matting_solve_level`。`trimap` 每像素兩個分量:值與「已知」(alpha)。
fn solve_level(image: &Plane, trimap: &mut Plane, active: u32, mut levels: u32, is_cancelled: &dyn Fn() -> bool) -> Result<Vec<f64>> {
    let (w, h) = (image.w, image.h);
    for t in trimap.data.chunks_exact_mut(2) {
        if t[0] > 0.1 && t[0] < 0.9 {
            t[1] = 0.0;
        }
    }
    if w < MIN_LEVEL_DIAMETER || h < MIN_LEVEL_DIAMETER {
        levels = 0;
    }
    if is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    let mut alpha = None;
    if levels > 0 {
        let small = image.downsample();
        let mut small_trimap = trimap.downsample();
        for v in &mut small_trimap.data {
            *v = v.round();
        }
        let small_alpha = solve_level(&small, &mut small_trimap, active, levels - 1, is_cancelled)?;
        // `matting_upsample_alpha`
        let coefficients = linear_coefficients(&small, &small_alpha).upsample(w, h);
        let up: Vec<f64> = (0..w * h)
            .map(|i| coefficients.data[i * 4 + 3] + (0..3).map(|c| coefficients.data[i * 4 + c] * image.data[i * 3 + c]).sum::<f64>())
            .collect();
        // `matting_erode_range`:`NAN` 表示這個像素已經確定。
        let mut eroded = vec![0.0; w * h];
        let out_of_range = |v: f64| v < THRESHOLD || v > 1.0 - THRESHOLD;
        for y in RADIUS..h - RADIUS {
            for x in RADIUS..w - RADIUS {
                let home = up[y * w + x];
                if home == 0.0 {
                    continue;
                }
                let near = (y - RADIUS..=y + RADIUS).any(|j| (x - RADIUS..=x + RADIUS).any(|i| out_of_range(up[j * w + i])));
                eroded[y * w + x] = if out_of_range(home) || near { f64::NAN } else { home };
            }
        }
        for (i, t) in trimap.data.chunks_exact_mut(2).enumerate() {
            if t[1] < TRIMAP_ALPHA_THRESHOLD {
                t[0] = up[i];
            }
            if eroded[i].is_nan() {
                t[1] = 1.0;
            }
            t[0] *= t[0].round() * t[1];
        }
        alpha = Some(up);
    }
    if active >= levels || levels == 0 {
        // 上一層的結果當起點,讓共軛梯度快很多。
        // 注意:起點在條件很差的方向上仍看得出來(例如一個視窗只有兩種顏色時,像素值只由 epsilon 項決定),
        // 直接解沒有這個問題。
        let x = match alpha {
            Some(alpha) => alpha,
            None => initial_guess(image, trimap, is_cancelled)?,
        };
        return solve_alpha(image, trimap, x, is_cancelled);
    }
    Ok(alpha.expect("levels > 0"))
}

/// 線性的 8 位元值在 sRGB 曲線下的數值(babl 的 `Y u8` → `Y'`)。
fn encoded(v: u8) -> f64 {
    let v = v as f64 / 255.0;
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// `colors` 是感知空間的 RGB,`trimap` 是 0 / 128 / 255(背景 / 未知 / 前景)。回傳每個像素的 alpha。
/// `(levels, active)` 是 GIMP 的 `levels` / `active-levels`(預設都是 2)。
pub(crate) fn matte(w: usize, h: usize, colors: &[[f32; 3]], trimap: &[u8], (levels, active): (u32, u32), is_cancelled: &dyn Fn() -> bool) -> Result<Vec<f32>> {
    let mut out: Vec<f32> = trimap.iter().map(|&t| if t == 255 { 1.0 } else { 0.0 }).collect();
    let unknown = trimap.iter().enumerate().filter(|&(_, &t)| t != 0 && t != 255);
    let Some((mut x0, mut y0, mut x1, mut y1)) = unknown.fold(None, |b: Option<(usize, usize, usize, usize)>, (i, _)| {
        let (x, y) = (i % w, i / w);
        Some(b.map_or((x, y, x, y), |b| (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y))))
    }) else {
        return Ok(out);
    };
    // 起點對齊 2^層數,降採樣取到的像素才和整張一樣。
    let align = !((1usize << levels.min(10)) - 1);
    (x0, y0) = (x0.saturating_sub(MARGIN) & align, y0.saturating_sub(MARGIN) & align);
    (x1, y1) = ((x1 + 1 + MARGIN).min(w), (y1 + 1 + MARGIN).min(h));
    let (cw, ch) = (x1 - x0, y1 - y0);
    if cw < 3 || ch < 3 {
        return Ok(out);
    }
    let mut image = Plane::new(cw, ch, 3);
    let mut map = Plane::new(cw, ch, 2);
    for y in 0..ch {
        for x in 0..cw {
            let from = (y + y0) * w + x + x0;
            let to = y * cw + x;
            for c in 0..3 {
                image.data[to * 3 + c] = colors[from][c] as f64;
            }
            map.data[to * 2] = encoded(trimap[from]);
            map.data[to * 2 + 1] = 1.0;
        }
    }
    let alpha = solve_level(&image, &mut map, active, levels, is_cancelled)?;
    for y in 0..ch {
        for x in 0..cw {
            out[(y + y0) * w + x + x0] = alpha[y * cw + x] as f32;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 兩色影像、中間一段是兩色各半的混合:closed-form matting 解出 0、0.5、1。
    /// GIMP 3.2.8 實測:`Y u8` 128 轉 `Y'A` 是 0.7366,0 與 255 不變。
    #[test]
    fn the_trimap_values_are_what_gimp_hands_to_gegl() {
        assert!((super::encoded(128) - 0.7366).abs() < 1e-4);
        assert_eq!(super::encoded(0), 0.0);
        assert!((super::encoded(255) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn a_blend_of_the_two_sides_gets_the_matching_alpha() {
        let (w, h) = (24, 12);
        let tone = |x: usize| if x < 11 { 0.2 } else if x > 12 { 0.8 } else { 0.5 };
        let colors: Vec<[f32; 3]> = (0..w * h).map(|i| [tone(i % w); 3]).collect();
        let trimap: Vec<u8> = (0..w * h).map(|i| match i % w { 0..=5 => 0, 18.. => 255, _ => 128 }).collect();
        let out = matte(w, h, &colors, &trimap, (2, 2), &|| false).unwrap();
        for (x, want) in [(2, 0.0), (8, 0.0), (11, 0.5), (12, 0.5), (15, 1.0), (21, 1.0)] {
            let got = out[5 * w + x];
            assert!((got - want).abs() < 0.02, "x={x}: {got}");
        }
    }
}
