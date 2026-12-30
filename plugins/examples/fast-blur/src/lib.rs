//! 範例:替換內建的 `gimp:gaussian-blur-fir`。兩次一維卷積(FIR),邊緣延伸。

use gimp_filter_sdk::{export_filter, number, Arg, Filter, Info, Param, Value, Window};

struct FastBlur;

fn sigmas(args: &[Arg]) -> (f32, f32) {
    (number(args, "std-dev-x", 1.5).max(0.0) as f32, number(args, "std-dev-y", 1.5).max(0.0) as f32)
}

fn kernel(sigma: f32) -> Vec<f32> {
    let r = (sigma * 4.0).ceil() as i32;
    if r == 0 {
        return vec![1.0];
    }
    let weights: Vec<f32> = (-r..=r).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = weights.iter().sum();
    weights.iter().map(|w| w / sum).collect()
}

impl Filter for FastBlur {
    fn describe() -> Info {
        let param = |name: &str, label: &str, default: Value, range: (f64, f64)| Param { name: name.into(), label: label.into(), default, range: Some(range) };
        Info {
            id: "example.fast-blur".into(),
            version_major: 0,
            version_minor: 1,
            label: "Gaussian Blur".into(),
            replaces: Some("gimp:gaussian-blur-fir".into()),
            // 替換品要接受內建的全部參數。
            params: vec![
                param("std-dev-x", "Size X", Value::Number(1.5), (0.0, 200.0)),
                param("std-dev-y", "Size Y", Value::Number(1.5), (0.0, 200.0)),
                param("filter", "Filter", Value::Integer(0), (0.0, 2.0)),
                param("abyss-policy", "Abyss policy", Value::Integer(1), (0.0, 3.0)),
                // 宿主依它決定給線性值或編碼值,這裡不用讀。
                Param { name: "perceptual".into(), label: "Blur in perceptual space".into(), default: Value::Flag(false), range: None },
            ],
            linear: true,
            pointwise: false,
        }
    }

    fn margin(args: &[Arg]) -> u32 {
        let (x, y) = sigmas(args);
        (x.max(y) * 4.0).ceil() as u32
    }

    fn output_growth(_args: &[Arg]) -> [u32; 4] {
        // 邊緣延伸:輸出範圍和輸入相同。
        [0; 4]
    }

    fn run(args: &[Arg], window: Window<'_>, out: &mut [[f32; 4]]) {
        let (sx, sy) = sigmas(args);
        let (kx, ky) = (kernel(sx), kernel(sy));
        let (rx, ry) = ((kx.len() / 2) as i32, (ky.len() / 2) as i32);
        let (w, h) = (window.job.out_width as i32, window.job.out_height as i32);
        // 水平一次:輸出寬度 × (輸出高度 + 上下各 ry)。在預乘空間加總,透明像素的顏色才不會滲出來。
        let mut mid = vec![[0f32; 4]; (w * (h + 2 * ry)) as usize];
        for y in -ry..h + ry {
            for x in 0..w {
                let mut sum = [0f32; 4];
                for (k, &weight) in kx.iter().enumerate() {
                    let p = window.get(x + k as i32 - rx, y);
                    let a = p[3] * weight;
                    sum = [sum[0] + p[0] * a, sum[1] + p[1] * a, sum[2] + p[2] * a, sum[3] + a];
                }
                mid[((y + ry) * w + x) as usize] = sum;
            }
        }
        for (i, o) in out.iter_mut().enumerate() {
            let (x, y) = (i as i32 % w, i as i32 / w);
            let mut sum = [0f32; 4];
            for (k, &weight) in ky.iter().enumerate() {
                let p = mid[((y + k as i32) * w + x) as usize];
                for c in 0..4 {
                    sum[c] += p[c] * weight;
                }
            }
            *o = if sum[3] <= 0.0 { [0.0; 4] } else { [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3], sum[3]] };
        }
    }
}

export_filter!(FastBlur);
