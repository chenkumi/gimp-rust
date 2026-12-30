//! 原型用的兩個濾鏡,原生與 WASM 共用同一份原始碼。像素是 RGBA f32,列優先。

/// 輸入窗口與要算的矩形(在窗口座標裡)。
#[derive(Clone, Copy)]
pub struct Job {
    pub width: usize,
    pub height: usize,
    pub left: usize,
    pub top: usize,
    pub out_width: usize,
    pub out_height: usize,
}

/// 取樣半徑。
pub fn margin(kind: u32, sigma: f32) -> usize {
    if kind == 0 { 0 } else { (sigma * 3.0).ceil() as usize }
}

/// `kind`:0 反相(逐像素,幾乎只有搬資料)、1 可分離的高斯模糊(重運算)。
pub fn run(kind: u32, sigma: f32, window: &[[f32; 4]], job: Job, out: &mut [[f32; 4]]) {
    if kind == 0 {
        for y in 0..job.out_height {
            let row = &window[(job.top + y) * job.width + job.left..][..job.out_width];
            for (o, p) in out[y * job.out_width..][..job.out_width].iter_mut().zip(row) {
                *o = [1.0 - p[0], 1.0 - p[1], 1.0 - p[2], p[3]];
            }
        }
        return;
    }
    let r = margin(kind, sigma) as isize;
    let weights: Vec<f32> = (-r..=r).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = weights.iter().sum();
    let weights: Vec<f32> = weights.iter().map(|w| w / sum).collect();
    // 水平:輸出寬度 × 窗口高度;超出窗口的位置夾住。
    let mut mid = vec![[0f32; 4]; job.out_width * job.height];
    for y in 0..job.height {
        let row = &window[y * job.width..][..job.width];
        for x in 0..job.out_width {
            let mut acc = [0f32; 4];
            for (k, &w) in weights.iter().enumerate() {
                let sx = ((job.left + x) as isize + k as isize - r).clamp(0, job.width as isize - 1) as usize;
                for c in 0..4 {
                    acc[c] += row[sx][c] * w;
                }
            }
            mid[y * job.out_width + x] = acc;
        }
    }
    let out = &mut out[..job.out_width * job.out_height];
    out.fill([0.0; 4]);
    for y in 0..job.out_height {
        let line = &mut out[y * job.out_width..][..job.out_width];
        for (k, &w) in weights.iter().enumerate() {
            let sy = ((job.top + y) as isize + k as isize - r).clamp(0, job.height as isize - 1) as usize;
            for (o, p) in line.iter_mut().zip(&mid[sy * job.out_width..][..job.out_width]) {
                for c in 0..4 {
                    o[c] += p[c] * w;
                }
            }
        }
    }
}

/// 平的 f32 切片當像素看。
pub fn pixels(v: &[f32]) -> &[[f32; 4]] {
    v.as_chunks().0
}
