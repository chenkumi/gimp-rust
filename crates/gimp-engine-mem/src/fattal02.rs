//! Colors > Tone Mapping > Fattal 2002(`gegl:fattal02`)。
//!
//! 移植自 GEGL(LGPL-3.0-or-later)`operations/common/fattal02.c`(pfstmo 的 Fattal 等人 2002 梯度域壓縮):
//! 亮度取對數,建高斯金字塔,各層的梯度平均與 `alpha`/`beta`/`noise` 算出衰減矩陣 Φ,衰減後的梯度取散度,
//! 用全多重網格(V 循環 2 次、每層 `linbcg` 20 步)解 Poisson 方程再取指數,去掉 0.1% / 99.5% 以外的值後重新正規化,
//! 最後 `(原色 / 原亮度)^saturation × 新亮度`。算術都用 32 位元浮點,與 C 的 `gfloat` 一致。
//!
//! 照 C 原樣保留的怪異處(會影響結果,所以不修):`restrict` 的垂直方向用了 `dx` 而不是 `dy`;`upsample` 在上一層是奇數尺寸時
//! 寫入的列寬是 `2 × 寬`;短邊小於 64 時只有一層金字塔,Φ 保持 0(結果退化成平的)。
//!
//! 未對齊:亮度係數依圖層的色域(sRGB、Display P3、Adobe RGB、Rec.2020;`tonemap.rs`),ICC 描述檔的色域程序看不到,照 sRGB 算;GEGL 的輸出格式是
//! 沒有 Alpha 的 `RGB float`,所以輸出的 Alpha 一律是 1(原本的 Alpha 不保留);沒有 OpenCL 路徑。

use gimp_engine::extension::{Args, ParamSpec, ParamType, ProcedureContext, ProcedureVersion, ResourceLimits};
use gimp_engine::{Procedure, ProcedureInfo, Result, Value};

use crate::tonemap::run_whole;

const MINIMUM_PYRAMID: usize = 32;
const MINS: usize = 16;
const SMOOTH_IT: usize = 1;
const BCG_STEPS: i32 = 20;
const V_CYCLE: usize = 2;

/// `LEVEL_WIDTH` / `LEVEL_HEIGHT`:整數除以 2 的 `level` 次方。
fn level(extent: (usize, usize), k: usize) -> (usize, usize) {
    (extent.0 >> k, extent.1 >> k)
}

fn level_size(extent: (usize, usize), k: usize) -> usize {
    let (w, h) = level(extent, k);
    w * h
}

fn restrict(input: &[f32], ext_i: (usize, usize), output: &mut [f32], ext_o: (usize, usize)) {
    let (in_cols, in_rows) = ext_i;
    let (out_cols, out_rows) = ext_o;
    let dx = in_cols as f32 / out_cols as f32;
    let dy = in_rows as f32 / out_rows as f32;
    let filter_size = 0.5f32;
    let mut sy = dy / 2.0 - 0.5;
    for y in 0..out_rows {
        let mut sx = dx / 2.0 - 0.5;
        for x in 0..out_cols {
            let (mut pix, mut w) = (0.0f32, 0.0f32);
            let x0 = (sx - dx * filter_size).ceil().max(0.0) as i64;
            let x1 = (sx + dx * filter_size).floor().min((in_cols - 1) as f32) as i64;
            // C 的原碼垂直方向也用 `dx`。
            let y0 = (sy - dx * filter_size).ceil().max(0.0) as i64;
            let y1 = (sy + dx * filter_size).floor().min((in_rows - 1) as f32) as i64;
            for ix in x0..=x1 {
                for iy in y0..=y1 {
                    pix += input[ix as usize + iy as usize * in_cols];
                    w += 1.0;
                }
            }
            output[x + y * out_cols] = pix / w;
            sx += dx;
        }
        sy += dy;
    }
}

fn prolongate(input: &[f32], ext_i: (usize, usize), output: &mut [f32], ext_o: (usize, usize)) {
    let dx = ext_i.0 as f32 / ext_o.0 as f32;
    let dy = ext_i.1 as f32 / ext_o.1 as f32;
    let (out_cols, out_rows) = ext_o;
    let (in_cols, in_rows) = (ext_i.0 as f32, ext_i.1 as f32);
    let mut sy = -dy / 2.0;
    for y in 0..out_rows {
        let mut sx = -dx / 2.0;
        for x in 0..out_cols {
            let (mut pix, mut weight) = (0.0f32, 0.0f32);
            let mut ix = (sx - 1.0).ceil().max(0.0);
            let ix_end = (sx + 1.0).floor().min(in_cols - 1.0);
            while ix <= ix_end {
                let mut iy = (sy - 1.0).ceil().max(0.0);
                let iy_end = (sy + 1.0).floor().min(in_rows - 1.0);
                while iy <= iy_end {
                    let fx = (sx - ix).abs();
                    let fy = (sy - iy).abs();
                    let fval = (1.0 - fx) * (1.0 - fy);
                    pix += input[ix as usize + iy as usize * ext_i.0] * fval;
                    weight += fval;
                    iy += 1.0;
                }
                ix += 1.0;
            }
            output[x + y * out_cols] = pix / weight;
            sx += dx;
        }
        sy += dy;
    }
}

/// `atimes`:拉普拉斯算子(邊界是諾伊曼:缺的鄰居不算)。
fn atimes(rows: usize, cols: usize, x: &[f32], res: &mut [f32]) {
    let i = |r: usize, c: usize| r * cols + c;
    for r in 1..rows - 1 {
        for c in 1..cols - 1 {
            res[i(r, c)] = x[i(r - 1, c)] + x[i(r + 1, c)] + x[i(r, c - 1)] + x[i(r, c + 1)] - 4.0 * x[i(r, c)];
        }
    }
    for r in 1..rows - 1 {
        res[i(r, 0)] = x[i(r - 1, 0)] + x[i(r + 1, 0)] + x[i(r, 1)] - 3.0 * x[i(r, 0)];
        res[i(r, cols - 1)] = x[i(r - 1, cols - 1)] + x[i(r + 1, cols - 1)] + x[i(r, cols - 2)] - 3.0 * x[i(r, cols - 1)];
    }
    for c in 1..cols - 1 {
        res[i(0, c)] = x[i(1, c)] + x[i(0, c - 1)] + x[i(0, c + 1)] - 3.0 * x[i(0, c)];
        res[i(rows - 1, c)] = x[i(rows - 2, c)] + x[i(rows - 1, c - 1)] + x[i(rows - 1, c + 1)] - 3.0 * x[i(rows - 1, c)];
    }
    res[i(0, 0)] = x[i(1, 0)] + x[i(0, 1)] - 2.0 * x[i(0, 0)];
    res[i(rows - 1, 0)] = x[i(rows - 2, 0)] + x[i(rows - 1, 1)] - 2.0 * x[i(rows - 1, 0)];
    res[i(0, cols - 1)] = x[i(1, cols - 1)] + x[i(0, cols - 2)] - 2.0 * x[i(0, cols - 1)];
    res[i(rows - 1, cols - 1)] = x[i(rows - 2, cols - 1)] + x[i(rows - 1, cols - 2)] - 2.0 * x[i(rows - 1, cols - 1)];
}

fn asolve(b: &[f32], x: &mut [f32]) {
    for (x, b) in x.iter_mut().zip(b) {
        *x = -4.0 * b;
    }
}

/// `snrm` 的 `itol <= 3`(這裡只會用到 `itol = 1`):2-範數。
fn snrm(s: &[f32]) -> f32 {
    let mut ans = 0.0f32;
    for v in s {
        ans += v * v;
    }
    ans.sqrt()
}

/// `linbcg` 的 `itol = 1`:Numerical Recipes 的雙共軛梯度法(最多 `itmax + 1` 次迭代)。
fn linbcg(rows: usize, cols: usize, b: &[f32], x: &mut [f32], tol: f32, itmax: i32) {
    let n = rows * cols;
    let (mut p, mut pp, mut r, mut rr, mut z, mut zz) = (vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n], vec![0.0f32; n]);
    let mut iter = 0;
    atimes(rows, cols, x, &mut r);
    for j in 0..n {
        r[j] = b[j] - r[j];
        rr[j] = r[j];
    }
    atimes(rows, cols, &r, &mut rr);
    let bnrm = snrm(b);
    asolve(&r, &mut z);
    let mut bkden = 1.0f32;
    while iter <= itmax {
        iter += 1;
        asolve(&rr, &mut zz);
        let mut bknum = 0.0f32;
        for j in 0..n {
            bknum += z[j] * rr[j];
        }
        if iter == 1 {
            p.copy_from_slice(&z);
            pp.copy_from_slice(&zz);
        } else {
            let bk = bknum / bkden;
            for j in 0..n {
                p[j] = bk * p[j] + z[j];
                pp[j] = bk * pp[j] + zz[j];
            }
        }
        bkden = bknum;
        atimes(rows, cols, &p, &mut z);
        let mut akden = 0.0f32;
        for j in 0..n {
            akden += z[j] * pp[j];
        }
        let ak = bknum / akden;
        atimes(rows, cols, &pp, &mut zz);
        for j in 0..n {
            x[j] += ak * p[j];
            r[j] -= ak * z[j];
            rr[j] -= ak * zz[j];
        }
        asolve(&r, &mut z);
        let err = snrm(&r) / bnrm;
        if err <= tol {
            break;
        }
    }
}

fn calculate_defect(d: &mut [f32], u: &[f32], f: &[f32], ext: (usize, usize)) {
    let (sx, sy) = ext;
    for y in 0..sy {
        for x in 0..sx {
            let w = if x == 0 { 0 } else { x - 1 };
            let n = if y == 0 { 0 } else { y - 1 };
            let s = if y + 1 == sy { y } else { y + 1 };
            let e = if x + 1 == sx { x } else { x + 1 };
            let at = |x: usize, y: usize| u[x + y * sx];
            // C 的 `4.0 * U` 是 double,整個式子以 double 算再存回 float。
            d[x + y * sx] = (f[x + y * sx] as f64 - (at(e, y) as f64 + at(w, y) as f64 + at(x, n) as f64 + at(x, s) as f64 - 4.0 * at(x, y) as f64)) as f32;
        }
    }
}

/// `fattal02_solve_pde_multigrid`:`f` 是右手邊,`u` 是初值也是結果。
fn solve_pde_multigrid(f: &[f32], u: &mut [f32], ext: (usize, usize)) {
    let (xmax, ymax) = ext;
    let mut levels = 0;
    {
        let mut mins = xmax.min(ymax);
        while mins >= MINS {
            levels += 1;
            mins /= 2;
        }
    }
    let size = |k: usize| level_size(ext, k);
    let mut rhs: Vec<Vec<f32>> = vec![f.to_vec()];
    let mut iu: Vec<Vec<f32>> = vec![u.to_vec()];
    let mut vf: Vec<Vec<f32>> = vec![vec![0.0; xmax * ymax]];
    for k in 0..levels {
        let mut next = vec![0.0f32; size(k + 1)];
        restrict(&rhs[k], level(ext, k), &mut next, level(ext, k + 1));
        rhs.push(next);
        iu.push(vec![0.0; size(k + 1)]);
        vf.push(vec![0.0; size(k + 1)]);
    }
    // 最粗層的「精確解」:C 原碼把它設成 0。
    iu[levels].fill(0.0);
    for k in (0..levels).rev() {
        let (lo, hi) = iu.split_at_mut(k + 1);
        prolongate(&hi[0], level(ext, k + 1), &mut lo[k], level(ext, k));
        vf[k].copy_from_slice(&rhs[k]);
        for _ in 0..V_CYCLE {
            for k2 in k..levels {
                if k2 != k {
                    iu[k2].fill(0.0);
                }
                for _ in 0..SMOOTH_IT {
                    let (w, h) = level(ext, k2);
                    linbcg(h, w, &vf[k2], &mut iu[k2], 0.001, BCG_STEPS);
                }
                let mut d = vec![0.0f32; size(k2)];
                calculate_defect(&mut d, &iu[k2], &vf[k2], level(ext, k2));
                let mut next = vec![0.0f32; size(k2 + 1)];
                restrict(&d, level(ext, k2), &mut next, level(ext, k2 + 1));
                vf[k2 + 1] = next;
            }
            iu[levels].fill(0.0);
            for k2 in (k..levels).rev() {
                let mut c = vec![0.0f32; size(k2)];
                prolongate(&iu[k2 + 1], level(ext, k2 + 1), &mut c, level(ext, k2));
                for (a, b) in iu[k2].iter_mut().zip(&c) {
                    *a += b;
                }
                for _ in 0..SMOOTH_IT {
                    let (w, h) = level(ext, k2);
                    linbcg(h, w, &vf[k2], &mut iu[k2], 0.001, BCG_STEPS);
                }
            }
        }
    }
    u.copy_from_slice(&iu[0]);
}

fn downsample(input: &[f32], ext: (usize, usize), output: &mut [f32]) {
    let (width, height) = (ext.0 / 2, ext.1 / 2);
    for y in 0..height {
        for x in 0..width {
            let mut p = 0.0f32;
            p += input[2 * y * ext.0 + 2 * x];
            p += input[2 * y * ext.0 + 2 * x + 1];
            p += input[(2 * y + 1) * ext.0 + 2 * x];
            p += input[(2 * y + 1) * ext.0 + 2 * x + 1];
            output[y * width + x] = p / 4.0;
        }
    }
}

/// 半徑 1 的 [1 2 1] / 4 模糊(邊界 [3 1] / 4);輸入與輸出可以是同一塊(經暫存)。
fn gaussian_blur(input: &[f32], ext: (usize, usize), output: &mut [f32]) {
    let (width, height) = ext;
    let mut temp = vec![0.0f32; width * height];
    for y in 0..height {
        for x in 1..width - 1 {
            let mut p = 2.0 * input[x + y * width];
            p += input[x - 1 + y * width];
            p += input[x + 1 + y * width];
            temp[x + y * width] = p / 4.0;
        }
        temp[y * width] = (3.0 * input[y * width] + input[1 + y * width]) / 4.0;
        temp[width - 1 + y * width] = (3.0 * input[width - 1 + y * width] + input[width - 2 + y * width]) / 4.0;
    }
    for x in 0..width {
        for y in 1..height - 1 {
            let mut p = 2.0 * temp[x + y * width];
            p += temp[x + (y - 1) * width];
            p += temp[x + (y + 1) * width];
            output[x + y * width] = p / 4.0;
        }
        output[x] = (3.0 * temp[x] + temp[x + width]) / 4.0;
        output[x + (height - 1) * width] = (3.0 * temp[x + (height - 1) * width] + temp[x + (height - 2) * width]) / 4.0;
    }
}

fn gaussian_pyramids(zero: &[f32], ext: (usize, usize), levels: usize) -> Vec<Vec<f32>> {
    let mut pyramid = vec![zero.to_vec()];
    let mut blur = vec![0.0f32; ext.0 * ext.1];
    gaussian_blur(&pyramid[0], ext, &mut blur);
    for i in 1..levels {
        let mut next = vec![0.0f32; level_size(ext, i)];
        downsample(&blur, level(ext, i - 1), &mut next);
        gaussian_blur(&next, level(ext, i), &mut blur);
        pyramid.push(next);
    }
    pyramid
}

/// 回傳梯度的平均。
fn calculate_gradients(input: &[f32], ext: (usize, usize), output: &mut [f32], k: usize) -> f32 {
    let (width, height) = ext;
    let divider = 2.0f32.powf((k + 1) as f32);
    let mut average = 0.0f32;
    for y in 0..height {
        for x in 0..width {
            let w = if x == 0 { 0 } else { x - 1 };
            let n = if y == 0 { 0 } else { y - 1 };
            let s = if y + 1 == height { y } else { y + 1 };
            let e = if x + 1 == width { x } else { x + 1 };
            let gx = (input[w + y * width] - input[e + y * width]) / divider;
            let gy = (input[x + s * width] - input[x + n * width]) / divider;
            output[x + y * width] = (gx * gx + gy * gy).sqrt();
            average += output[x + y * width];
        }
    }
    average / (width * height) as f32
}

fn upsample(input: &[f32], ext: (usize, usize), output: &mut [f32]) {
    let (width_i, height_i) = ext;
    let (width_o, height_o) = (width_i * 2, height_i * 2);
    for y_o in 0..height_o {
        for x_o in 0..width_o {
            let x_i = (x_o / 2).min(width_i - 1);
            let y_i = (y_o / 2).min(height_i - 1);
            output[x_o + y_o * width_o] = input[x_i + y_i * width_i];
        }
    }
}

fn fi_matrix(ext: (usize, usize), gradients: &[Vec<f32>], averages: &[f32], levels: usize, alfa: f32, beta: f32, noise: f32) -> Vec<f32> {
    let mut fi: Vec<Vec<f32>> = vec![Vec::new(); levels];
    fi[levels - 1] = vec![1.0; level_size(ext, levels - 1)];
    let mut result = vec![0.0f32; ext.0 * ext.1];
    for i in (0..levels).rev() {
        let (w, h) = level(ext, i);
        // 只有一層時,C 的 `fi[0] = FI` 會丟掉剛算的結果,Φ 維持 0。
        if !(levels == 1) {
            let target: &mut Vec<f32> = if i == 0 { &mut result } else { &mut fi[i] };
            for y in 0..h {
                for x in 0..w {
                    let grad = gradients[i][x + y * w];
                    let a = alfa * averages[i];
                    let mut value = 1.0f32;
                    if grad > 1e-4 {
                        value = a / (grad + noise) * ((grad + noise) / a).powf(beta);
                    }
                    target[x + y * w] *= value;
                }
            }
        }
        if i > 0 {
            let mut next = if i > 1 { vec![0.0f32; level_size(ext, i - 1)] } else { std::mem::take(&mut result) };
            let src = if i == 0 { &result } else { &fi[i] };
            upsample(src, level(ext, i), &mut next);
            let copy = next.clone();
            gaussian_blur(&copy, level(ext, i - 1), &mut next);
            if i > 1 {
                fi[i - 1] = next;
            } else {
                result = next;
            }
        }
    }
    result
}

fn find_percentiles(array: &[f32], min_percent: f32, max_percent: f32) -> (f32, f32) {
    let mut sorting = array.to_vec();
    sorting.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let size = sorting.len() as f32;
    (sorting[(min_percent * size) as usize], sorting[(max_percent * size) as usize])
}

/// `fattal02_tonemap`:亮度 `input`(線性)→ 新亮度。
pub(crate) fn tonemap(input: &[f32], ext: (usize, usize), alfa: f32, beta: f32, noise: f32) -> Vec<f32> {
    let (width, height) = ext;
    let size = width * height;
    let mut max_input = f32::MIN_POSITIVE;
    for v in input {
        max_input = max_input.max(*v);
    }
    let h: Vec<f32> = input.iter().map(|v| ((100.0f32 * v / max_input + 1e-4f32) as f64).ln() as f32).collect();
    let mut levels = 0;
    {
        let mut min_size = width.min(height);
        while min_size / 2 >= MINIMUM_PYRAMID {
            levels += 1;
            min_size /= 2;
        }
    }
    if levels == 0 {
        levels = 1;
    }
    let pyramid = gaussian_pyramids(&h, ext, levels);
    let mut gradient: Vec<Vec<f32>> = Vec::new();
    let mut averages = Vec::new();
    for (i, p) in pyramid.iter().enumerate() {
        let mut g = vec![0.0f32; level_size(ext, i)];
        averages.push(calculate_gradients(p, level(ext, i), &mut g, i));
        gradient.push(g);
    }
    let fi = fi_matrix(ext, &gradient, &averages, levels, alfa, beta, noise);
    let (mut gx, mut gy) = (vec![0.0f32; size], vec![0.0f32; size]);
    for y in 0..height {
        for x in 0..width {
            let s = if y + 1 == height { y } else { y + 1 };
            let e = if x + 1 == width { x } else { x + 1 };
            gx[x + y * width] = (h[e + y * width] - h[x + y * width]) * fi[x + y * width];
            gy[x + y * width] = (h[x + s * width] - h[x + y * width]) * fi[x + y * width];
        }
    }
    let mut divergence = vec![0.0f32; size];
    for y in 0..height {
        for x in 0..width {
            let mut d = gx[x + y * width] + gy[x + y * width];
            if x > 0 {
                d -= gx[x - 1 + y * width];
            }
            if y > 0 {
                d -= gy[x + (y - 1) * width];
            }
            divergence[x + y * width] = d;
        }
    }
    let mut u = vec![0.0f32; size];
    solve_pde_multigrid(&divergence, &mut u, ext);
    let mut output: Vec<f32> = u.iter().map(|v| v.exp() - 1e-4f32).collect();
    let (min, max) = find_percentiles(&output, 0.001, 0.995);
    let range = max - min;
    for o in output.iter_mut() {
        *o = (*o - min) / range;
        if *o <= 0.0 {
            *o = 1e-4;
        }
    }
    output
}

pub(crate) struct Fattal02 {
    info: ProcedureInfo,
}

pub(crate) fn fattal02() -> Fattal02 {
    let float = |name: &str, label: &str, default: f64, range: (f64, f64)| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::Float, default: Some(Value::Float(default)), range: Some(range) };
    Fattal02 {
        info: ProcedureInfo {
            name: "gegl:fattal02".into(),
            version: ProcedureVersion { major: 1, minor: 0 },
            label: "Fattal 2002".into(),
            menu_path: vec!["Colors".into(), "Tone Mapping".into(), "Fattal 2002".into()],
            params: vec![
                float("alpha", "Alpha", 1.0, (0.0, 2.0)),
                float("beta", "Beta", 0.9, (0.1, 2.0)),
                float("saturation", "Saturation", 0.8, (0.0, 1.0)),
                float("noise", "Noise", 0.0, (0.0, 1.0)),
            ],
            needs_layer: true,
            // 整層一起算(金字塔與 PDE)。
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

impl Procedure for Fattal02 {
    fn info(&self) -> &ProcedureInfo {
        &self.info
    }

    fn run(&self, cx: &mut ProcedureContext<'_>, args: &Args) -> Result<Vec<Value>> {
        let alpha = float_arg(args, "alpha", 1.0).clamp(0.0, 2.0) as f32;
        let beta = float_arg(args, "beta", 0.9).clamp(0.1, 2.0) as f32;
        let saturation = float_arg(args, "saturation", 0.8).clamp(0.0, 1.0) as f32;
        let noise = float_arg(args, "noise", 0.0).clamp(0.0, 1.0);
        // 沒設雜訊底限時取 `alpha × 0.1`(`fattal02_process`)。
        let noise = if noise == 0.0 { (alpha as f64 * 0.1) as f32 } else { noise as f32 };
        run_whole(cx, "Fattal 2002", |px, (w, h), weights, _| {
            let lum: Vec<f32> = px.iter().map(|p| weights[0] * p[0] + weights[1] * p[1] + weights[2] * p[2]).collect();
            let out = tonemap(&lum, (w, h), alpha, beta, noise);
            Some(
                px.iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let c = |v: f32| (v / lum[i]).powf(saturation) * out[i];
                        [c(p[0]), c(p[1]), c(p[2]), 1.0]
                    })
                    .collect(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restrict_averages_a_window_and_prolongate_interpolates_back() {
        // 4 × 4 的 1..16 縮成 2 × 2:每格是 2 × 2 範圍(以 `sx ± dx × 0.5` 取到的整數座標)的平均。
        let input: Vec<f32> = (1..=16).map(|v| v as f32).collect();
        let mut out = vec![0.0f32; 4];
        restrict(&input, (4, 4), &mut out, (2, 2));
        // 第一格:sx = sy = 0.5,範圍 ceil(-0.5)..floor(1.5) = 0..1 → (1 + 2 + 5 + 6) / 4。
        assert_eq!(out[0], 3.5);
        assert_eq!(out[3], 13.5);
        // 常數場放大後仍是常數(權重正規化)。
        let mut up = vec![0.0f32; 16];
        prolongate(&[2.0; 4], (2, 2), &mut up, (4, 4));
        assert!(up.iter().all(|v| (*v - 2.0).abs() < 1e-6), "{up:?}");
    }

    #[test]
    fn the_laplacian_of_a_constant_is_zero_and_the_gaussian_keeps_a_constant() {
        let mut res = vec![1.0f32; 6 * 5];
        atimes(5, 6, &[3.0; 30], &mut res);
        assert!(res.iter().all(|v| *v == 0.0), "{res:?}");
        let mut out = vec![0.0f32; 30];
        gaussian_blur(&[3.0; 30], (6, 5), &mut out);
        assert!(out.iter().all(|v| (*v - 3.0).abs() < 1e-6));
    }

    #[test]
    fn linbcg_solves_a_small_poisson_problem() {
        // 在 8 × 8 上選一個平滑的 x,b = A x;解出來的 x 應讓 A x 接近 b(殘差小於起點)。
        let (w, h) = (8, 8);
        let truth: Vec<f32> = (0..w * h).map(|i| ((i % w) as f32 * 0.3).sin() + ((i / w) as f32 * 0.2).cos()).collect();
        let mut b = vec![0.0f32; w * h];
        atimes(h, w, &truth, &mut b);
        let mut x = vec![0.0f32; w * h];
        linbcg(h, w, &b, &mut x, 0.001, 20);
        let mut ax = vec![0.0f32; w * h];
        atimes(h, w, &x, &mut ax);
        let (before, after) = (snrm(&b), snrm(&b.iter().zip(&ax).map(|(b, a)| b - a).collect::<Vec<_>>()));
        assert!(after < before * 0.1, "{before} {after}");
    }

    #[test]
    fn a_gradient_with_a_bright_spot_is_compressed_into_zero_to_one_ish() {
        // 128 × 128 的暗背景加一個很亮的區塊:色調映射後的值落在重新正規化的範圍,而且亮區仍比背景亮。
        let (w, h) = (128, 128);
        let mut lum = vec![0.01f32; w * h];
        for y in 40..60 {
            for x in 40..60 {
                lum[y * w + x] = 10.0;
            }
        }
        let out = tonemap(&lum, (w, h), 1.0, 0.9, 0.1);
        assert!(out.iter().all(|v| v.is_finite() && *v > 0.0), "no NaN or non-positive value");
        assert!(out[50 * w + 50] > out[100 * w + 100], "the bright patch stays brighter");
    }
}
