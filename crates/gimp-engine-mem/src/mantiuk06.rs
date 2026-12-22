//! Colors > Tone Mapping > Mantiuk 2006(`gegl:mantiuk06`)。
//!
//! 移植自 GEGL(LGPL-3.0-or-later)`operations/common/mantiuk06.c`(pfstmo 的 Mantiuk 等人 2006 對比域色調映射):
//! 亮度取 log10,建梯度金字塔(每層是亮度縮小後的前向差分),梯度轉成對比反應 R(`W_table` / `R_table` 查表),
//! 乘上 `contrast`(`contrast = 0` 走對比等化),轉回梯度,再用共軛梯度法(`lincg`,最多 200 次、容差 1e-3,以 log 亮度當初值)
//! 解出亮度;去掉兩端 0.1% 後正規化成 2.3 個 log 單位的顯示範圍,最後 `原色比例 ^ saturation × 新亮度`。
//! 算術用 32 位元浮點,與 C 的 `gfloat` 一致。
//!
//! 照 C 原樣保留的怪異處:`detail` 屬性沒有任何作用(GEGL 也沒用);`matrix_upsample` 的最後一項用 `dx` 而非 `dy`;
//! 所有 RGBA 值(含 Alpha)都被夾到至少 `1e-7 × Ymax`,所以全透明的像素輸出的 Alpha 是這個值而不是 0。
//!
//! 未對齊:亮度係數依圖層的色域(`tonemap.rs`;ICC 描述檔的色域照 sRGB 算);對比等化(`contrast = 0`)的排序用穩定排序,
//! C 的 `qsort` 不穩定,梯度大小相同的像素在兩者之間可能分到不同的累積分佈值;梯度、縮放與散度的逐列迴圈用 rayon 平行(內積維持循序,
//! 與沒有 OpenMP 的 GEGL 一致);沒有進度回報(只在迭代間檢查取消);不收斂時 GEGL 只印警告,這裡也不處理。

use gimp_engine::extension::{Args, ParamSpec, ParamType, ProcedureContext, ProcedureVersion, ResourceLimits};
use gimp_engine::{Procedure, ProcedureInfo, Result, Value};

use rayon::prelude::*;

use crate::tonemap::run_whole;

const PYRAMID_MIN_PIXELS: usize = 3;
const LOOKUP_W_TO_R: usize = 107;

#[rustfmt::skip]
const W_TABLE: [f32; 107] = [
     0.000000,     0.010000,    0.021180,    0.031830,    0.042628,
     0.053819,     0.065556,    0.077960,    0.091140,    0.105203,
     0.120255,     0.136410,    0.153788,    0.172518,    0.192739,
     0.214605,     0.238282,    0.263952,    0.291817,    0.322099,
     0.355040,     0.390911,    0.430009,    0.472663,    0.519238,
     0.570138,     0.625811,    0.686754,    0.753519,    0.826720,
     0.907041,     0.995242,    1.092169,    1.198767,    1.316090,
     1.445315,     1.587756,    1.744884,    1.918345,    2.109983,
     2.321863,     2.556306,    2.815914,    3.103613,    3.422694,
     3.776862,     4.170291,    4.607686,    5.094361,    5.636316,
     6.240338,     6.914106,    7.666321,    8.506849,    9.446889,
    10.499164,    11.678143,   13.000302,   14.484414,   16.151900,
    18.027221,    20.138345,   22.517282,   25.200713,   28.230715,
    31.655611,    35.530967,   39.920749,   44.898685,   50.549857,
    56.972578,    64.280589,   72.605654,   82.100619,   92.943020,
   105.339358,   119.530154,  135.795960,  154.464484,  175.919088,
   200.608905,   229.060934,  261.894494,  299.838552,  343.752526,
   394.651294,   453.735325,  522.427053,  602.414859,  695.706358,
   804.693100,   932.229271, 1081.727632, 1257.276717, 1463.784297,
  1707.153398,  1994.498731, 2334.413424, 2737.298517, 3215.770944,
  3785.169959,  4464.187290, 5275.653272, 6247.520102, 7414.094945,
  8817.590551, 10510.080619,
];

#[rustfmt::skip]
const R_TABLE: [f32; 107] = [
  0.000000, 0.009434, 0.018868, 0.028302, 0.037736,
  0.047170, 0.056604, 0.066038, 0.075472, 0.084906,
  0.094340, 0.103774, 0.113208, 0.122642, 0.132075,
  0.141509, 0.150943, 0.160377, 0.169811, 0.179245,
  0.188679, 0.198113, 0.207547, 0.216981, 0.226415,
  0.235849, 0.245283, 0.254717, 0.264151, 0.273585,
  0.283019, 0.292453, 0.301887, 0.311321, 0.320755,
  0.330189, 0.339623, 0.349057, 0.358491, 0.367925,
  0.377358, 0.386792, 0.396226, 0.405660, 0.415094,
  0.424528, 0.433962, 0.443396, 0.452830, 0.462264,
  0.471698, 0.481132, 0.490566, 0.500000, 0.509434,
  0.518868, 0.528302, 0.537736, 0.547170, 0.556604,
  0.566038, 0.575472, 0.584906, 0.594340, 0.603774,
  0.613208, 0.622642, 0.632075, 0.641509, 0.650943,
  0.660377, 0.669811, 0.679245, 0.688679, 0.698113,
  0.707547, 0.716981, 0.726415, 0.735849, 0.745283,
  0.754717, 0.764151, 0.773585, 0.783019, 0.792453,
  0.801887, 0.811321, 0.820755, 0.830189, 0.839623,
  0.849057, 0.858491, 0.867925, 0.877358, 0.886792,
  0.896226, 0.905660, 0.915094, 0.924528, 0.933962,
  0.943396, 0.952830, 0.962264, 0.971698, 0.981132,
  0.990566, 1.000000,
];

/// 金字塔的一層:兩個方向的梯度。
struct Level {
    rows: usize,
    cols: usize,
    gx: Vec<f32>,
    gy: Vec<f32>,
}

fn pyramid_allocate(mut cols: usize, mut rows: usize) -> Vec<Level> {
    let mut levels = Vec::new();
    while rows >= PYRAMID_MIN_PIXELS && cols >= PYRAMID_MIN_PIXELS {
        levels.push(Level { rows, cols, gx: vec![0.0; rows * cols], gy: vec![0.0; rows * cols] });
        rows /= 2;
        cols /= 2;
    }
    levels
}

/// 放大一倍(輸出 `out_cols × out_rows`,輸入是各半)。
fn matrix_upsample(out_cols: usize, out_rows: usize, input: &[f32]) -> Vec<f32> {
    let (in_rows, in_cols) = (out_rows / 2, out_cols / 2);
    let dx = in_cols as f32 / out_cols as f32;
    let dy = in_rows as f32 / out_rows as f32;
    let factor = 1.0f32 / (dx * dy);
    let mut out = vec![0.0f32; out_cols * out_rows];
    out.par_chunks_mut(out_cols).enumerate().for_each(|(y, row)| {
        let sy = y as f32 * dy;
        let iy1 = (y * in_rows) / out_rows;
        let iy2 = (((y + 1) * in_rows) / out_rows).min(in_rows - 1);
        for x in 0..out_cols {
            let sx = x as f32 * dx;
            let ix1 = (x * in_cols) / out_cols;
            let ix2 = (((x + 1) * in_cols) / out_cols).min(in_cols - 1);
            let (a, b) = ((ix1 + 1) as f32 - sx, sx + dx - (ix1 + 1) as f32);
            let (c, d) = ((iy1 + 1) as f32 - sy, sy + dy - (iy1 + 1) as f32);
            // 最後一項的 `dx` 是 C 原碼的樣子。
            let e = sy + dx - (iy1 + 1) as f32;
            row[x] = (a * c * input[ix1 + iy1 * in_cols] + a * d * input[ix1 + iy2 * in_cols] + b * c * input[ix2 + iy1 * in_cols] + b * e * input[ix2 + iy2 * in_cols]) * factor;
        }
    });
    out
}

/// 縮小一半:對每個新像素積分底下的像素(依覆蓋比例)。
fn matrix_downsample(in_cols: usize, in_rows: usize, data: &[f32]) -> Vec<f32> {
    let (out_rows, out_cols) = (in_rows / 2, in_cols / 2);
    let dx = in_cols as f32 / out_cols as f32;
    let dy = in_rows as f32 / out_rows as f32;
    let normalize = 1.0f32 / (dx * dy);
    let mut res = vec![0.0f32; out_cols * out_rows];
    res.par_chunks_mut(out_cols).enumerate().for_each(|(y, row)| {
        let iy1 = (y * in_rows) / out_rows;
        let iy2 = ((y + 1) * in_rows) / out_rows;
        let fy1 = (iy1 + 1) as f32 - y as f32 * dy;
        let fy2 = (y + 1) as f32 * dy - iy2 as f32;
        for x in 0..out_cols {
            let ix1 = (x * in_cols) / out_cols;
            let ix2 = ((x + 1) * in_cols) / out_cols;
            let fx1 = (ix1 + 1) as f32 - x as f32 * dx;
            let fx2 = (x + 1) as f32 * dx - ix2 as f32;
            let mut pix = 0.0f32;
            let mut i = iy1;
            while i <= iy2 && i < in_rows {
                let factory = if i == iy1 { fy1 } else if i == iy2 { fy2 } else { 1.0 };
                let mut j = ix1;
                while j <= ix2 && j < in_cols {
                    let factorx = if j == ix1 { fx1 } else if j == ix2 { fx2 } else { 1.0 };
                    pix += data[j + i * in_cols] * factorx * factory;
                    j += 1;
                }
                i += 1;
            }
            row[x] = pix * normalize;
        }
    });
    res
}

/// 前向差分,最後一欄 / 列是 0。
fn calculate_gradient(cols: usize, rows: usize, lum: &[f32], gx: &mut [f32], gy: &mut [f32]) {
    gx.par_chunks_mut(cols).zip(gy.par_chunks_mut(cols)).enumerate().for_each(|(ky, (gx, gy))| {
        for kx in 0..cols {
            let idx = kx + ky * cols;
            gx[kx] = if kx == cols - 1 { 0.0 } else { lum[idx + 1] - lum[idx] };
            gy[kx] = if ky == rows - 1 { 0.0 } else { lum[idx + cols] - lum[idx] };
        }
    });
}

fn pyramid_calculate_gradient(pyramid: &mut [Level], lum: &[f32]) {
    let first = &mut pyramid[0];
    calculate_gradient(first.cols, first.rows, lum, &mut first.gx, &mut first.gy);
    let mut cur: Vec<f32> = lum.to_vec();
    for i in 1..pyramid.len() {
        let next = matrix_downsample(pyramid[i - 1].cols, pyramid[i - 1].rows, &cur);
        let l = &mut pyramid[i];
        calculate_gradient(l.cols, l.rows, &next, &mut l.gx, &mut l.gy);
        cur = next;
    }
}

fn add_divergence(cols: usize, rows: usize, gx: &[f32], gy: &[f32], div: &mut [f32]) {
    div.par_chunks_mut(cols).enumerate().take(rows).for_each(|(ky, row)| {
        for kx in 0..cols {
            let idx = kx + ky * cols;
            let div_x = if kx == 0 { gx[idx] } else { gx[idx] - gx[idx - 1] };
            let div_y = if ky == 0 { gy[idx] } else { gy[idx] - gy[idx - cols] };
            row[kx] += div_x + div_y;
        }
    });
}

/// 各層的散度:由最粗層開始,放大後加進下一層。
fn pyramid_divergence_sum(pyramid: &[Level]) -> Vec<f32> {
    let mut acc: Vec<f32> = Vec::new();
    for (i, l) in pyramid.iter().enumerate().rev() {
        let mut temp = if i + 1 < pyramid.len() { matrix_upsample(l.cols, l.rows, &acc) } else { vec![0.0; l.rows * l.cols] };
        add_divergence(l.cols, l.rows, &l.gx, &l.gy, &mut temp);
        acc = temp;
    }
    acc
}

fn scale_factor(g: &[f32], c: &mut [f32]) {
    let detect_t = 0.001f32;
    let a = 0.038737f64 as f32;
    let b = 0.537756f64 as f32;
    c.par_iter_mut().zip(g).for_each(|(c, g)| {
        let g = detect_t.max(g.abs());
        *c = 1.0 / (a * g.powf(b));
    });
}

fn scale_gradient(pyramid: &mut [Level], pc: &[Level]) {
    for (l, c) in pyramid.iter_mut().zip(pc) {
        l.gx.par_iter_mut().zip(&c.gx).for_each(|(g, c)| *g *= c);
        l.gy.par_iter_mut().zip(&c.gy).for_each(|(g, c)| *g *= c);
    }
}

/// `A x`:`x` 的梯度金字塔(寫進暫存的 `px`)乘上 `pC` 後的散度和。
fn multiply_a(px: &mut [Level], pc: &[Level], x: &[f32]) -> Vec<f32> {
    pyramid_calculate_gradient(px, x);
    scale_gradient(px, pc);
    pyramid_divergence_sum(px)
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut v = 0.0f32;
    for (a, b) in a.iter().zip(b) {
        v += a * b;
    }
    v
}

/// 共軛梯度法(`mantiuk06_lincg`);回傳 false = 被取消。
fn lincg(pyramid: &mut [Level], pc: &[Level], b: &[f32], x: &mut [f32], itmax: usize, tol: f32, cancelled: &(dyn Fn() -> bool + Sync)) -> bool {
    let n = pyramid[0].rows * pyramid[0].cols;
    let tol2 = tol * tol;
    let bnrm2 = dot(b, b);
    let mut r = multiply_a(pyramid, pc, x);
    for (r, b) in r.iter_mut().zip(b) {
        *r = b - *r;
    }
    let mut rdotr = dot(&r, &r);
    let mut p = r.clone();
    let mut saved_rdotr = rdotr;
    let mut x_save = x.to_vec();
    let (mut num_backwards, num_backwards_ceiling) = (0, 3);
    let mut iter = 0;
    while iter < itmax {
        if cancelled() {
            return false;
        }
        let ap = multiply_a(pyramid, pc, &p);
        let alpha = rdotr / dot(&p, &ap);
        for i in 0..n {
            r[i] -= alpha * ap[i];
        }
        let old_rdotr = rdotr;
        rdotr = dot(&r, &r);
        if rdotr > old_rdotr {
            if num_backwards == 0 && old_rdotr < saved_rdotr {
                saved_rdotr = old_rdotr;
                x_save.copy_from_slice(x);
            }
            num_backwards += 1;
        } else {
            num_backwards = 0;
        }
        for i in 0..n {
            x[i] += alpha * p[i];
        }
        if rdotr / bnrm2 < tol2 {
            break;
        }
        if num_backwards > num_backwards_ceiling {
            num_backwards = 0;
            x.copy_from_slice(&x_save);
            r = multiply_a(pyramid, pc, x);
            for (r, b) in r.iter_mut().zip(b) {
                *r = b - *r;
            }
            rdotr = dot(&r, &r);
            saved_rdotr = rdotr;
            p.copy_from_slice(&r);
        } else {
            let beta = rdotr / old_rdotr;
            for i in 0..n {
                p[i] = r[i] + beta * p[i];
            }
        }
        iter += 1;
    }
    if rdotr > saved_rdotr {
        x.copy_from_slice(&x_save);
    }
    true
}

fn lookup_table(n: usize, in_tab: &[f32], out_tab: &[f32], val: f32) -> f32 {
    if val < in_tab[0] {
        return out_tab[0];
    }
    for j in 1..n {
        if val < in_tab[j] {
            let dd = (val - in_tab[j - 1]) / (in_tab[j] - in_tab[j - 1]);
            return out_tab[j - 1] + (out_tab[j] - out_tab[j - 1]) * dd;
        }
    }
    out_tab[n - 1]
}

fn transform_to_r(g: &mut [f32]) {
    for v in g.iter_mut() {
        // G → W
        let abs_g = v.abs();
        let sign = if *v < 0.0 { -1.0f32 } else { 1.0 };
        *v = (10.0f32.powf(abs_g) - 1.0) * sign;
        // W → 反應
        let sign = if *v < 0.0 { -1.0f32 } else { 1.0 };
        *v = sign * lookup_table(LOOKUP_W_TO_R, &W_TABLE, &R_TABLE, v.abs());
    }
}

fn transform_to_g(r: &mut [f32]) {
    for v in r.iter_mut() {
        let sign = if *v < 0.0 { -1.0f32 } else { 1.0 };
        *v = sign * lookup_table(LOOKUP_W_TO_R, &R_TABLE, &W_TABLE, v.abs());
        let sign = if *v < 0.0 { -1.0f32 } else { 1.0 };
        *v = (v.abs() + 1.0).log10() * sign;
    }
}

struct Hist {
    size: f32,
    cdf: f32,
    index: usize,
}

/// 對比等化(`contrast ≤ 0`):依梯度大小的累積分佈重新設定每個像素的梯度大小。
fn contrast_equalization(pp: &mut [Level], contrast_factor: f32) {
    let total: usize = pp.iter().map(|l| l.rows * l.cols).sum();
    let mut hist: Vec<Hist> = Vec::with_capacity(total);
    for l in pp.iter() {
        for c in 0..l.rows * l.cols {
            hist.push(Hist { size: (l.gx[c] * l.gx[c] + l.gy[c] * l.gy[c]).sqrt(), cdf: 0.0, index: hist.len() });
        }
    }
    hist.sort_by(|a, b| a.size.partial_cmp(&b.size).unwrap_or(std::cmp::Ordering::Equal));
    let norm = 1.0f32 / total as f32;
    for (i, h) in hist.iter_mut().enumerate() {
        h.cdf = i as f32 * norm;
    }
    hist.sort_by_key(|h| h.index);
    let mut idx = 0;
    for l in pp.iter_mut() {
        for c in 0..l.rows * l.cols {
            let scale = contrast_factor * hist[c + idx].cdf / hist[c + idx].size;
            l.gx[c] *= scale;
            l.gy[c] *= scale;
        }
        idx += l.rows * l.cols;
    }
}

/// `mantiuk06_contmap`:`rgb` 是線性 RGBA,`y` 是亮度;`None` = 被取消。
fn contmap(c: usize, r: usize, rgb: &mut [[f32; 4]], y: &mut [f32], contrast_factor: f32, saturation_factor: f32, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<()> {
    let n = c * r;
    let mut ymax = y[0];
    for v in &y[1..] {
        ymax = ymax.max(*v);
    }
    let clip_min = 1e-7f32 * ymax;
    for p in rgb.iter_mut() {
        for v in p.iter_mut() {
            if *v < clip_min {
                *v = clip_min;
            }
        }
    }
    for v in y.iter_mut() {
        if *v < clip_min {
            *v = clip_min;
        }
    }
    for j in 0..n {
        rgb[j][0] /= y[j];
        rgb[j][1] /= y[j];
        rgb[j][2] /= y[j];
        y[j] = y[j].log10();
    }
    {
        let mut pp = pyramid_allocate(c, r);
        pyramid_calculate_gradient(&mut pp, y);
        for l in pp.iter_mut() {
            transform_to_r(&mut l.gx);
            transform_to_r(&mut l.gy);
        }
        if contrast_factor > 0.0 {
            for l in pp.iter_mut() {
                for v in l.gx.iter_mut().chain(l.gy.iter_mut()) {
                    *v *= contrast_factor;
                }
            }
        } else {
            contrast_equalization(&mut pp, -contrast_factor);
        }
        for l in pp.iter_mut() {
            transform_to_g(&mut l.gx);
            transform_to_g(&mut l.gy);
        }
        // `mantiuk06_transform_to_luminance`
        let mut pc = pyramid_allocate(c, r);
        for (l, cl) in pp.iter().zip(pc.iter_mut()) {
            scale_factor(&l.gx, &mut cl.gx);
            scale_factor(&l.gy, &mut cl.gy);
        }
        scale_gradient(&mut pp, &pc);
        let b = pyramid_divergence_sum(&pp);
        if !lincg(&mut pp, &pc, &b, y, 200, 1e-3, cancelled) {
            return None;
        }
    }
    // 重新正規化亮度。
    const CUT_MARGIN: f64 = 0.1;
    let mut temp = y.to_vec();
    temp.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pick = |percent: f64| {
        let trim = (n - 1) as f64 * percent * 0.01;
        let delta = trim - trim.floor();
        temp[trim.floor() as usize] as f64 * delta + temp[trim.ceil() as usize] as f64 * (1.0 - delta)
    };
    let l_min = pick(CUT_MARGIN);
    let l_max = pick(100.0 - CUT_MARGIN);
    let disp_dyn_range = 2.3f64;
    for j in 0..n {
        y[j] = ((y[j] as f64 - l_min) / (l_max - l_min) * disp_dyn_range - disp_dyn_range) as f32;
        y[j] = 10.0f32.powf(y[j]);
        for k in 0..3 {
            rgb[j][k] = rgb[j][k].powf(saturation_factor) * y[j];
        }
    }
    Some(())
}

pub(crate) struct Mantiuk06 {
    info: ProcedureInfo,
}

pub(crate) fn mantiuk06() -> Mantiuk06 {
    let float = |name: &str, label: &str, default: f64, range: (f64, f64)| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Float, default: Some(Value::Float(default)), range: Some(range) };
    Mantiuk06 {
        info: ProcedureInfo {
            name: "gegl:mantiuk06".into(),
            version: ProcedureVersion { major: 1, minor: 0 },
            label: "Mantiuk 2006".into(),
            menu_path: vec!["Colors".into(), "Tone Mapping".into(), "Mantiuk 2006".into()],
            params: vec![float("contrast", "Contrast", 0.1, (0.0, 1.0)), float("saturation", "Saturation", 0.8, (0.0, 2.0)), float("detail", "Detail", 1.0, (1.0, 99.0))],
            needs_layer: true,
            effect_capable: false,
            limits: ResourceLimits::default(),
        },
    }
}

fn float_arg(args: &Args, name: &str, default: f64) -> f64 {
    match args.get(name) {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        _ => default,
    }
}

impl Procedure for Mantiuk06 {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let contrast = float_arg(args, "contrast", 0.1).clamp(0.0, 1.0) as f32;
        let saturation = float_arg(args, "saturation", 0.8).clamp(0.0, 2.0) as f32;
        run_whole(cx, "Mantiuk 2006", |px, (w, h), weights, cancelled| {
            // 太小的圖原樣不動(`mantiuk06_operation_process`)。
            if w < PYRAMID_MIN_PIXELS || h < PYRAMID_MIN_PIXELS {
                return Some(px.to_vec());
            }
            let mut rgb = px.to_vec();
            let mut y: Vec<f32> = px.iter().map(|p| weights[0] * p[0] + weights[1] * p[1] + weights[2] * p[2]).collect();
            crate::composite::pool().install(|| contmap(w, h, &mut rgb, &mut y, contrast, saturation, cancelled))?;
            Some(rgb)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_cancel() -> bool {
        false
    }

    #[test]
    fn the_pyramid_halves_until_a_side_is_under_three() {
        let p = pyramid_allocate(20, 9);
        assert_eq!(p.iter().map(|l| (l.cols, l.rows)).collect::<Vec<_>>(), [(20, 9), (10, 4)]);
    }

    #[test]
    fn the_gradient_is_the_forward_difference_with_a_zero_last_column_and_row() {
        let lum = [1.0, 3.0, 6.0, 10.0, 15.0, 21.0];
        let (mut gx, mut gy) = ([9.0; 6], [9.0; 6]);
        calculate_gradient(3, 2, &lum, &mut gx, &mut gy);
        assert_eq!(gx, [2.0, 3.0, 0.0, 5.0, 6.0, 0.0]);
        assert_eq!(gy, [9.0, 12.0, 15.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn the_response_tables_map_the_ends_and_interpolate_between_entries() {
        // W = 0 → R = 0;W = 0.01 (second entry) → R = 0.009434;halfway between the second and third entries.
        assert_eq!(lookup_table(LOOKUP_W_TO_R, &W_TABLE, &R_TABLE, 0.0), 0.0);
        assert!((lookup_table(LOOKUP_W_TO_R, &W_TABLE, &R_TABLE, 0.01) - 0.009434).abs() < 1e-6);
        let mid = lookup_table(LOOKUP_W_TO_R, &W_TABLE, &R_TABLE, 0.01559);
        assert!((mid - (0.009434 + 0.018868) / 2.0).abs() < 1e-5, "{mid}");
        // Past the last W the response is 1.
        assert_eq!(lookup_table(LOOKUP_W_TO_R, &W_TABLE, &R_TABLE, 1e6), 1.0);
        // G → R → G comes back for small gradients.
        let mut g = [0.05f32, -0.2, 0.0];
        transform_to_r(&mut g);
        transform_to_g(&mut g);
        assert!((g[0] - 0.05).abs() < 1e-3 && (g[1] + 0.2).abs() < 1e-3 && g[2] == 0.0, "{g:?}");
    }

    #[test]
    fn a_flat_image_has_no_gradient_so_the_solver_has_nothing_to_do() {
        // The right-hand side is zero everywhere (a flat field), so the solution stays at the initial value.
        let (c, r) = (16, 16);
        let mut pp = pyramid_allocate(c, r);
        pyramid_calculate_gradient(&mut pp, &vec![1.0; c * r]);
        assert!(pp.iter().all(|l| l.gx.iter().chain(&l.gy).all(|v| *v == 0.0)));
        let b = pyramid_divergence_sum(&pp);
        assert!(b.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn a_high_contrast_image_is_compressed_into_the_display_range() {
        // 32 × 32: dark left half, a very bright right half (1000×). After the mapping everything is in (0, ~1] and the order is kept.
        let (w, h) = (32usize, 32usize);
        let mut rgb: Vec<[f32; 4]> = (0..w * h).map(|i| if i % w < w / 2 { [0.01, 0.01, 0.01, 1.0] } else { [10.0, 10.0, 10.0, 1.0] }).collect();
        let mut y: Vec<f32> = rgb.iter().map(|p| p[0]).collect();
        contmap(w, h, &mut rgb, &mut y, 0.1, 0.8, &no_cancel).unwrap();
        let (dark, bright) = (rgb[16 * w + 4][0], rgb[16 * w + 28][0]);
        assert!(dark.is_finite() && bright.is_finite() && 0.0 < dark && dark < bright && bright < 4.0, "{dark} {bright}");
        assert!(bright / dark < 1000.0, "the 1000:1 range was compressed ({})", bright / dark);
    }
}
