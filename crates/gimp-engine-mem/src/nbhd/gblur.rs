//! `gegl:gblur-1d`(`gblur-1d.c`,LGPL-3.0-or-later;Young–van Vliet IIR 由 Jan Ruegg 等移植):
//! `gegl:gaussian-blur` 的 `filter = auto`;`abyss-policy` 只有 clamp 與 none。
//! `iir_young_find_constants`、`iir_young_blur_1D_generic`、`fix_right_boundary_generic`、
//! `fir_calc_convolve_matrix_length`、`fir_gen_convolve_matrix`。
//! 每個軸各自決定:σ < 1 用 FIR,否則 IIR。輸入輸出都是預乘的線性值。

enum Line {
    Fir(Vec<f32>),
    Iir { b: [f64; 4], m: [[f64; 3]; 3] },
}

impl Line {
    /// `filter`:0 auto(σ < 1 用 FIR)、1 FIR、2 IIR。
    fn new(sigma: f32, filter: u32) -> Self {
        if filter == 1 || (filter == 0 && sigma < 1.0) || sigma <= 0.0 {
            // `gaussian_func_1d` 降到 1e-3 以下為止。
            let s = sigma as f64;
            let g = |x: f64| 1.0 / (s * (2.0 * std::f64::consts::PI).sqrt()) * (-(x * x) / (2.0 * s * s)).exp();
            let mut half = 0;
            if s > 0.0 {
                while g(half as f64) > 1e-3 {
                    half += 1;
                }
            }
            if half == 0 {
                return Line::Fir(vec![1.0]);
            }
            let w: Vec<f32> = (-half..=half).map(|i| g(i as f64) as f32).collect();
            let sum: f64 = w.iter().map(|&v| v as f64).sum();
            return Line::Fir(w.iter().map(|&v| (v as f64 / sum) as f32).collect());
        }
        let sigma = sigma as f64;
        let (k1, k2, k3) = (2.44413, 1.4281, 0.422205);
        let q = if sigma >= 2.5 { 0.98711 * sigma - 0.96330 } else { 3.97156 - 4.14554 * (1.0 - 0.26891 * sigma).sqrt() };
        let b0 = 1.57825 + q * (k1 + q * (k2 + q * k3));
        let b1 = q * (k1 + q * (2.0 * k2 + q * 3.0 * k3));
        let b2 = (-k2 * q * q) + (-k3 * 3.0 * q * q * q);
        let b3 = q * q * q * k3;
        let (a1, a2, a3) = (b1 / b0, b2 / b0, b3 / b0);
        let c = 1.0 / ((1.0 + a1 - a2 + a3) * (1.0 + a2 + (a1 - a3) * a3));
        let m = [
            [c * (-a3 * (a1 + a3) - a2 + 1.0), c * (a3 + a1) * (a2 + a3 * a1), c * a3 * (a1 + a3 * a2)],
            [c * (a1 + a3 * a2), c * (1.0 - a2) * (a2 + a3 * a1), c * a3 * (1.0 - a3 * a1 - a3 * a3 - a2)],
            [c * (a3 * a1 + a2 + a1 * a1 - a2 * a2), c * (a1 * a2 + a3 * a2 * a2 - a1 * a3 * a3 - a3 * a3 * a3 - a3 * a2 + a3), c * a3 * (a1 + a3 * a2)],
        ];
        Line::Iir { b: [1.0 - (b1 + b2 + b3) / b0, a1, a2, a3], m }
    }

    fn apply(&self, line: &mut [[f32; 4]], none: bool) {
        let n = line.len();
        if n == 0 {
            return;
        }
        match self {
            Line::Fir(k) => {
                if k.len() == 1 {
                    return;
                }
                let src = line.to_vec();
                let half = (k.len() / 2) as isize;
                for (i, out) in line.iter_mut().enumerate() {
                    let mut sum = [0.0f32; 4];
                    for (j, w) in k.iter().enumerate() {
                        let at = i as isize + j as isize - half;
                        if none && (at < 0 || at >= n as isize) {
                            continue;
                        }
                        let p = src[at.clamp(0, n as isize - 1) as usize];
                        for c in 0..4 {
                            sum[c] += p[c] * w;
                        }
                    }
                    *out = sum;
                }
            }
            Line::Iir { b, m } => {
                let (first, last) = if none { ([0.0; 4], [0.0; 4]) } else { (line[0], line[n - 1]) };
                // 前後各三格:前面是起始值,後面是右邊界修正的值。
                let mut t = vec![[0.0f64; 4]; n + 6];
                for v in &mut t[..3] {
                    *v = first.map(f64::from);
                }
                for i in 0..n {
                    for c in 0..4 {
                        t[i + 3][c] = b[0] * line[i][c] as f64 + b[1] * t[i + 2][c] + b[2] * t[i + 1][c] + b[3] * t[i][c];
                    }
                }
                let u: [[f64; 4]; 3] = std::array::from_fn(|k| std::array::from_fn(|c| t[n + 2 - k][c] - last[c] as f64));
                for i in 0..3 {
                    for c in 0..4 {
                        t[n + 3 + i][c] = m[i][0] * u[0][c] + m[i][1] * u[1][c] + m[i][2] * u[2][c] + last[c] as f64;
                    }
                }
                for i in (3..n + 3).rev() {
                    for c in 0..4 {
                        t[i][c] = b[0] * t[i][c] + b[1] * t[i + 1][c] + b[2] * t[i + 2][c] + b[3] * t[i + 3][c];
                    }
                    line[i - 3] = t[i].map(|v| v as f32);
                }
            }
        }
    }
}

/// 整個 `w × h` 平面就地模糊:先水平、再垂直,邊界夾住。
pub(super) fn blur(plane: &mut [[f32; 4]], w: usize, h: usize, sigma_x: f32, sigma_y: f32) {
    run(plane, w, h, sigma_x, sigma_y, false, 0);
}

/// 指定 `abyss-policy`(none 或 clamp)與 `filter`。
pub(super) fn blur_with(plane: &mut [[f32; 4]], w: usize, h: usize, sigma_x: f32, sigma_y: f32, none: bool, filter: u32) {
    run(plane, w, h, sigma_x, sigma_y, none, filter);
}

/// 同 [`blur`],但平面以外是 0(`abyss-policy = none`)。
pub(super) fn blur_abyss_none(plane: &mut [[f32; 4]], w: usize, h: usize, sigma_x: f32, sigma_y: f32) {
    run(plane, w, h, sigma_x, sigma_y, true, 0);
}

fn run(plane: &mut [[f32; 4]], w: usize, h: usize, sigma_x: f32, sigma_y: f32, none: bool, filter: u32) {
    if w == 0 || h == 0 {
        return;
    }
    let (x, y) = (Line::new(sigma_x, filter), Line::new(sigma_y, filter));
    // 用 std 執行緒而不是 rayon:呼叫端在 rayon 工作裡用 `OnceLock` 包住這一步,在裡面偷工作會重入而卡死。
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|scope| {
        for rows in plane.chunks_mut(h.div_ceil(threads) * w) {
            let x = &x;
            scope.spawn(move || rows.chunks_mut(w).for_each(|row| x.apply(row, none)));
        }
    });
    let source = &*plane;
    let columns: Vec<Vec<[f32; 4]>> = std::thread::scope(|scope| {
        let y = &y;
        let parts: Vec<_> = (0..w)
            .step_by(w.div_ceil(threads))
            .map(|from| {
                scope.spawn(move || {
                    (from..(from + w.div_ceil(threads)).min(w))
                        .map(|i| {
                            let mut column: Vec<[f32; 4]> = (0..h).map(|j| source[j * w + i]).collect();
                            y.apply(&mut column, none);
                            column
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        parts.into_iter().flat_map(|p| p.join().expect("blur thread")).collect()
    });
    for (j, row) in plane.chunks_mut(w).enumerate() {
        for (i, p) in row.iter_mut().enumerate() {
            *p = columns[i][j];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 定值影像不變(邊界夾住),脈衝的總和保持、左右對稱。
    #[test]
    fn iir_keeps_a_flat_image_and_the_total_of_an_impulse() {
        let mut flat = vec![[0.5f32; 4]; 40 * 30];
        blur(&mut flat, 40, 30, 5.0, 0.6);
        assert!(flat.iter().all(|p| p.iter().all(|v| (v - 0.5).abs() < 1e-5)));

        let mut impulse = vec![[0.0f32; 4]; 201];
        impulse[100] = [1.0; 4];
        blur(&mut impulse, 201, 1, 4.0, 0.0);
        let total: f32 = impulse.iter().map(|p| p[0]).sum();
        assert!((total - 1.0).abs() < 1e-3, "total {total}");
        assert!((impulse[92][0] - impulse[108][0]).abs() < 2e-3);
    }
}
