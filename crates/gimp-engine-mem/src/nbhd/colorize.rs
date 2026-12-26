//! Colors > Map > Sample Colorize(移植自 `plug-ins/common/sample-colorize.c`,GPL-3.0-or-later)。
//!
//! 樣本由呼叫端整理成參數:`samples` 是樣本像素的 `[r, g, b, 出現次數]*`,或用 `gradient` 給 256 色。
//! 與原版的差異:不看樣本的選取範圍;隨機子色的亂數是固定序列。

use super::plugins::{planar, PluginProc};
use super::*;

type Rgb = [u8; 3];

fn lum100(c: Rgb) -> i32 {
    i32::from(c[0]) * 30 + i32::from(c[1]) * 59 + i32::from(c[2]) * 11
}

fn lum(c: Rgb) -> usize {
    (lum100(c) / 100) as usize
}

/// `color_error`。
fn color_error(a: Rgb, b: Rgb) -> i64 {
    let h = |c: Rgb| (3 * i64::from(c[0]) + 6 * i64::from(c[1]) + i64::from(c[2])) / 10;
    let d = h(a) - h(b);
    d * d + (0..3).map(|i| (i64::from(a[i]) - i64::from(b[i])).pow(2)).sum::<i64>()
}

/// 每個亮度的代表色與它的全部樣本色(`ideal_samples` + 補缺色)。
struct Table {
    color: [Rgb; 256],
    samples: Vec<Vec<(Rgb, u64)>>,
}

fn analyze(histogram: &[(Rgb, u64)], guess_missing: bool) -> Table {
    // `tol_col_err` 固定 5.5%。
    let tolerance = (color_error([0; 3], [255; 3]) as f64 * 5.5 * 5.5 / 10_000.0) as i64;
    let mut samples: Vec<Vec<(Rgb, u64)>> = vec![Vec::new(); 256];
    for &(c, n) in histogram {
        samples[lum(c)].push((c, n));
    }
    let mut color = [[0u8; 3]; 256];
    let mut previous: Option<Rgb> = None;
    for (level, list) in samples.iter_mut().enumerate() {
        if list.is_empty() {
            continue;
        }
        list.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let mut counted = vec![false; list.len()];
        let (mut ideal, mut max_sum) = (list[0].0, 0);
        for i in 0..list.len() {
            if counted[i] {
                continue;
            }
            // `cnt_same_sample_colortones`:計數只含後面的近似色;色調取最接近上一級代表色的。
            let reference = list[i].0;
            let (mut tone, mut sum) = (reference, 0);
            let mut best = previous.map_or(0, |p| color_error(reference, p));
            for j in i + 1..list.len() {
                let (c, n) = list[j];
                if !counted[j] && color_error(reference, c) <= tolerance {
                    sum += n;
                    counted[j] = true;
                    if let Some(p) = previous {
                        if color_error(c, p) < best {
                            (tone, best) = (c, color_error(c, p));
                        }
                    }
                }
            }
            if sum > max_sum {
                (max_sum, ideal) = (sum, tone);
            }
        }
        color[level] = ideal;
        previous = Some(ideal);
    }
    let from_sample: Vec<bool> = samples.iter().map(|s| !s.is_empty()).collect();
    let (mut low, mut low_index) = ([0u8; 3], 0usize);
    let mut fresh = [0u8; 3];
    for level in 0..256 {
        if from_sample[level] {
            if !guess_missing {
                low_index = level;
            }
            low = color[level];
            continue;
        }
        if level > 0 {
            let next = (level..256).find(|&i| from_sample[i]);
            let index = next.unwrap_or(255);
            if guess_missing {
                // `guess_missing_colors`:往下一個有樣本的亮度線性靠近(沒有就往白)。
                let high = next.map_or([255; 3], |i| color[i]);
                let div = (index - (level - 1)) as f32;
                fresh = std::array::from_fn(|k| (f32::from(low[k]) + (f32::from(high[k]) - f32::from(low[k])) / div) as u8);
            } else {
                // `fill_missing_colors`:取比較近的那一側。
                let high = next.map_or(low, |i| color[i]);
                fresh = if level > low_index + (index - low_index) / 2 || low_index == 0 { high } else { low };
            }
        }
        color[level] = fresh;
        if guess_missing {
            low = color[level];
        }
    }
    Table { color, samples }
}

/// `calculate_level_transfers`。
fn levels(in_low: f64, in_high: f64, gamma: f64, out_low: f64, out_high: f64) -> ([u8; 256], [u8; 256]) {
    let (in_min, in_max) = (in_low.min(in_high), in_low.max(in_high));
    let (out_min, out_max) = (out_low.min(out_high), out_low.max(out_high));
    let to8 = |v: f64| (v.clamp(0.0, 255.0) + 0.5) as u8;
    let input = std::array::from_fn(|i| to8((i as f64 / 255.0).powf(1.0 / gamma) * (in_max - in_min) + in_min));
    let output = std::array::from_fn(|i| to8(i as f64 / 255.0 * (out_max - out_min) + out_min));
    (input, output)
}

/// `remap_pixel` 的 Hold intensity:把 `mapped` 調到亮度 `wanted`(0..=25500)。
fn with_intensity(mapped: Rgb, wanted: f64) -> Rgb {
    if lum100(mapped) == 0 {
        return [(wanted / 100.0) as u8; 3];
    }
    const WEIGHT: [f64; 3] = [30.0, 59.0, 11.0];
    let m = mapped.map(f64::from);
    // 以第一個非零色版為基準,維持比例。
    let base = (0..3).find(|&i| m[i] > 0.0).unwrap_or(2);
    let value = wanted / (0..3).map(|i| WEIGHT[i] * m[i] / m[base]).sum::<f64>();
    let mut c: [f64; 3] = std::array::from_fn(|i| m[i] * value / m[base]);
    // 溢出的色版夾到 255,缺的亮度分給另外兩個(依 紅、綠、藍 的順序只處理第一個溢出者)。
    if let Some(over) = (0..3).find(|&i| c[i] > 255.0) {
        let others: [usize; 2] = match over {
            0 => [1, 2],
            1 => [0, 2],
            _ => [1, 0],
        };
        let [a, b] = others;
        if c[a] < 255.0 && c[b] < 255.0 {
            let missing = (c[over] - 255.0) * WEIGHT[over];
            let (da, db) = if m[a] > 0.0 {
                let da = missing / (WEIGHT[a] + WEIGHT[b] * m[b] / m[a]);
                (da, da * m[b] / m[a])
            } else if m[b] > 0.0 {
                let db = missing / (WEIGHT[b] + WEIGHT[a] * m[a] / m[b]);
                (db * m[a] / m[b], db)
            } else {
                (missing / (WEIGHT[a] + WEIGHT[b]), missing / (WEIGHT[a] + WEIGHT[b]))
            };
            c[a] += da;
            c[b] += db;
        }
        c[over] = 255.0;
        for (x, y) in [(a, b), (b, a)] {
            if c[x] > 255.0 {
                c[x] = 255.0;
                c[y] = (wanted - 255.0 * (WEIGHT[over] + WEIGHT[x])) / WEIGHT[y];
            }
        }
    }
    c.map(|v| (v + 0.5).clamp(0.0, 255.0) as u8)
}

fn integers(args: &Args, name: &str) -> Vec<i64> {
    match args.get(name) {
        Some(Value::List(list)) => list.iter().filter_map(|v| if let Value::Int(i) = v { Some(*i) } else { None }).collect(),
        _ => Vec::new(),
    }
}

fn colorize(args: &Args) -> TileFn {
    let number = |name: &str, default: f64| match args.get(name) {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        _ => default,
    };
    let flag = |name: &str, default: bool| match args.get(name) {
        Some(Value::Bool(v)) => *v,
        _ => default,
    };
    let rgb = |p: &[i64]| [p[0], p[1], p[2]].map(|v| v.clamp(0, 255) as u8);
    let (hold, original, random, guess) = (flag("hold-inten", true), flag("orig-inten", true), flag("rnd-subcolors", false), flag("guess-missing", true));
    let (input, output) = levels(number("in-low", 0.0), number("in-high", 255.0), number("gamma", 1.0).clamp(0.1, 10.0), number("out-low", 0.0), number("out-high", 255.0));
    let gradient: Vec<Rgb> = integers(args, "gradient").chunks_exact(3).map(rgb).collect();
    let table = if gradient.len() == 256 {
        Some(Table { color: std::array::from_fn(|i| gradient[i]), samples: gradient.iter().map(|&c| vec![(c, 1)]).collect() })
    } else {
        let histogram: Vec<(Rgb, u64)> = integers(args, "samples").chunks_exact(4).map(|p| (rgb(p), p[3].max(1) as u64)).collect();
        (!histogram.is_empty()).then(|| analyze(&histogram, guess))
    };
    planar(move |img, _, _| {
        let Some(table) = &table else { return };
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        for p in img.iter_mut() {
            let source = [p[0], p[1], p[2]];
            let level = usize::from(output[usize::from(input[lum(source)])]);
            let mut mapped = table.color[level];
            let all: u64 = table.samples[level].iter().map(|s| s.1).sum();
            if random && all > 1 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let mut left = state % all;
                for &(c, n) in &table.samples[level] {
                    if left < n {
                        mapped = c;
                        break;
                    }
                    left -= n;
                }
            }
            if hold {
                let wanted = if original { f64::from(lum100(source)) } else { 100.0 * f64::from(input[lum(source)]) };
                mapped = with_intensity(mapped, wanted);
            }
            p[..3].copy_from_slice(&mapped);
        }
    })
}

pub(super) fn register(r: &mut gimp_engine::ProcedureRegistry) {
    let list = |name: &str, label: &str| ParamSpec { name: name.into(), label: label.into(), ty: ParamType::String, default: None, range: None };
    let mut info = info(
        "gimp:sample-colorize",
        &["Map", "Sample Colorize"],
        vec![
            list("samples", "Sample colors"),
            list("gradient", "Gradient colors"),
            bool_param("hold-inten", "Hold intensity", true),
            bool_param("orig-inten", "Original intensity", true),
            bool_param("rnd-subcolors", "Use subcolors", false),
            bool_param("guess-missing", "Smooth samples", true),
            int_param("in-low", "Input low", 0, (0.0, 254.0)),
            int_param("in-high", "Input high", 255, (1.0, 255.0)),
            float_param("gamma", "Gamma", 1.0, (0.1, 10.0)),
            int_param("out-low", "Output low", 0, (0.0, 254.0)),
            int_param("out-high", "Output high", 255, (1.0, 255.0)),
        ],
    );
    info.effect_capable = false;
    r.register(Arc::new(PluginProc { info, build: colorize })).expect("unique");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_levels_are_filled_and_intensity_is_held() {
        // 單一紅色樣本(亮度 76):往下線性靠近黑,往上靠近白。
        let t = analyze(&[([255, 0, 0], 3)], true);
        assert_eq!(t.color[76], [255, 0, 0]);
        assert_eq!(t.color[0], [0, 0, 0]);
        assert!(t.color[200][1] > 100 && t.color[255][1] > 200);
        // 不補缺色:全部取唯一的樣本色。
        assert!(analyze(&[([255, 0, 0], 3)], false).color.iter().skip(1).all(|c| *c == [255, 0, 0]));
        let held = with_intensity([255, 0, 0], f64::from(lum100([128, 128, 128])));
        assert!((lum(held) as i32 - 128).abs() <= 1, "{held:?}");
        assert_eq!(held[0], 255);
    }
}
