//! 筆刷遮罩:生成式圓形筆刷、長寬比 / 角度 / 硬度的變形,以及落筆時的子像素取樣。
//!
//! 移植自 GIMP(GPL-3.0-or-later):
//! - `app/core/gimpbrushgenerated.c`:`gimp_brush_generated_calc`、`_calc_lut`、`_get_size`、`_transform_mask`
//!   (生成式筆刷不走位圖的雙線性變形,而是依縮放後的半徑直接重新生成遮罩)。
//! - `app/paint/gimpbrushcore.c`:`gimp_brush_core_eval_transform_dynamics`(大小 → 縮放)、
//!   `gimp_brush_core_get_brush_mask`、`gimp_brush_core_paste_canvas`(落筆位置 = `floor(座標) − 遮罩寬 / 2`)。
//! - `app/paint/gimpbrushcore-loops.cc`、`gimpbrushcore-kernels.h`:`gimp_brush_core_subsample_mask`(5×5 個 3×3
//!   核心)與 `gimp_brush_core_solidify_mask`(2×2 個硬邊遮罩)。
//! - `app/paint/gimppaintoptions.c`:`brush-aspect-ratio`(-20..20)、`brush-angle` 的內部換算
//!   (`brush_angle = −角度 / 360`)。
//!
//! - `app/core/gimpbrush-load.c`(`gimp_brush_load_brush`):`.gbr` 檔(版本 1 / 2,灰階與 RGBA)。
//! - `app/core/gimpbrush-transform.cc`(`gimp_brush_real_transform_mask`、`gimp_brush_transform_matrix`、
//!   `_get_scale`、`_bounding_box`、`_blur`、`_blur_radius`、`_adjust_hardness_matrix`)與
//!   `gimpbrush-mipmap.cc`:位圖筆刷的縮放、旋轉、長寬比與硬度(雙線性 + 模糊)。
//! - `libgimpmath/gimpmatrix.c`:`GimpMatrix3` 的 `translate`、`scale`、`rotate`、`invert`、`transform_point`。
//!
//! 未對齊:RGBA 的 `.gbr` 只取 alpha 當遮罩,彩色像素圖(`gimp_brush_core_color_area_with_pixmap`)沒有;
//! `.gbr` 版本 3(CinePaint 16 位浮點)與舊的 `.gpb` 附帶圖樣不支援;位圖筆刷的 `reflect` 與符號對稱沒有
//! (`gimp_brush_transform_matrix` 的 `reflect` 已移植,但還沒有東西會設它)。預設筆刷 `2. Hardness 050` 的原生值(半徑 25、尖角 2、硬度 0.5、
//! 長寬比 1、角度 0)取自 GIMP 的資料檔,該檔不在原始碼樹內,數值依記憶,未對照檔案。

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::{Arc, Mutex};

/// `gimpbrushgenerated.c` 的 `OVERSAMPLING`。
const OVERSAMPLING: usize = 4;

/// 預設筆刷(`2. Hardness 050`)的原生半徑。
pub const NATIVE_RADIUS: f64 = 25.0;
const NATIVE_SPIKES: i32 = 2;

/// 單通道浮點遮罩(GIMP 的 `Y float`)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrushMask {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
    /// 來自 8 位元遮罩(GIMP 的 `Y u8`):子像素取樣用整數核心與 `(x + 128) / 256` 取整。
    pub quantized: bool,
}

impl BrushMask {
    fn zeroed(w: usize, h: usize) -> Self {
        BrushMask { w, h, data: vec![0.0; w * h], quantized: false }
    }

    fn from_u8(m: &MaskU8) -> Self {
        BrushMask { w: m.w, h: m.h, data: m.data.iter().map(|&v| v as f32 / 255.0).collect(), quantized: true }
    }
}

/// `GimpBrushGeneratedShape`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Circle,
    Square,
    Diamond,
}

/// `gauss()`:不是真正的高斯,是 GIMP 用的分段二次曲線。
fn gauss(f: f64) -> f64 {
    if f < -0.5 {
        let f = -1.0 - f;
        return 2.0 * f * f;
    }
    if f < 0.5 {
        return 1.0 - 2.0 * f * f;
    }
    let f = 1.0 - f;
    2.0 * f * f
}

/// `gimp_brush_generated_calc_lut`:由中心往外的覆蓋率,索引是 `距離 × OVERSAMPLING`。
fn calc_lut(radius: f64, hardness: f64) -> Vec<f32> {
    let os = OVERSAMPLING as f64;
    let length = OVERSAMPLING * (1.0 + (2.0 * (radius + 1.0).ceil().powi(2)).sqrt()).ceil() as usize;
    let mut lookup = vec![0f32; length];
    let exponent = if 1.0 - hardness < 0.000_000_4 { 1_000_000.0 } else { 0.4 / (1.0 - hardness) };
    let mut buffer = [0.0f64; OVERSAMPLING];
    let mut sum = 0.0;
    let mut d = 0.0;
    for (x, b) in buffer.iter_mut().enumerate() {
        d = ((x as f64 + 0.5) / os - 0.5).abs();
        *b = if d > radius { 0.0 } else { gauss((d / radius).powf(exponent)) };
        sum += *b;
    }
    let mut x = 0;
    while (d < radius || sum > 0.000_01) && x < length {
        sum -= buffer[x % OVERSAMPLING];
        buffer[x % OVERSAMPLING] = if d > radius { 0.0 } else { gauss((d / radius).powf(exponent)) };
        sum += buffer[x % OVERSAMPLING];
        lookup[x] = (sum / os) as f32;
        x += 1;
        d += 1.0 / os;
    }
    lookup
}

/// `gimp_brush_generated_get_size`:遮罩尺寸(強制為奇數)與旋轉的正餘弦。
fn get_size(shape: Shape, radius: f64, spikes: i32, aspect_ratio: f64, angle_deg: f64, reflect: bool) -> (usize, usize, f64, f64) {
    // GIMP 先把角度四捨五入到千分之一度,避免浮點誤差讓同一輸入得到不同尺寸。
    let angle = (angle_deg * 1000.0).round_ties_even() / 1000.0;
    let (s, mut c) = (angle.to_radians().sin(), angle.to_radians().cos());
    // 反射(對稱繪畫用):`gimp_brush_generated_get_size` 把 cos 反號。
    if reflect {
        c = -c;
    }
    let short = radius / aspect_ratio;
    let (xx, xy) = (c * radius, -s * radius);
    let (yx, yy) = (s * short, c * short);
    let (mut half_w, mut half_h) = match shape {
        Shape::Circle => ((xx * xx + yx * yx).sqrt(), (xy * xy + yy * yy).sqrt()),
        Shape::Square => (xx.abs() + yx.abs(), xy.abs() + yy.abs()),
        Shape::Diamond => (xx.abs().max(yx.abs()), xy.abs().max(yy.abs())),
    };
    if spikes > 2 {
        half_w = (radius * radius + short * short).sqrt();
        half_h = half_w;
    }
    let mut w = ((half_w * 2.0).ceil() as i64).max(1);
    let mut h = ((half_h * 2.0).ceil() as i64).max(1);
    if w & 1 == 0 {
        w += 1;
    }
    if h & 1 == 0 {
        h += 1;
    }
    (w as usize, h as usize, s, c)
}

/// `gimp_brush_generated_calc`。`radius`、`hardness`、`aspect_ratio`(≥ 1)、`angle_deg` 先過 f32,
/// 和 GIMP 的 `gfloat` 參數一樣。
pub fn generated_mask(shape: Shape, radius: f64, spikes: i32, hardness: f64, aspect_ratio: f64, angle_deg: f64, reflect: bool) -> BrushMask {
    let (radius, hardness) = (radius as f32 as f64, hardness as f32 as f64);
    let (aspect_ratio, angle_deg) = (aspect_ratio as f32 as f64, angle_deg as f32 as f64);
    let (w, h, s, c) = get_size(shape, radius, spikes, aspect_ratio, angle_deg, reflect);
    let mut mask = BrushMask::zeroed(w, h);
    let (half_w, half_h) = ((w / 2) as i64, (h / 2) as i64);
    let lookup = calc_lut(radius, hardness);
    let spikes = spikes.max(1);
    let (cs, ss) = ((-2.0 * PI / spikes as f64).cos(), (-2.0 * PI / spikes as f64).sin());
    let center = (half_h * w as i64 + half_w) as isize;
    let w_i = w as isize;
    let total = mask.data.len() as isize;
    // 偶數個尖角只算一半再鏡射。
    let y0 = if spikes % 2 != 0 { -half_h } else { 0 };
    for y in y0..=half_h {
        for x in -half_w..=half_w {
            let (xf, yf) = (x as f64, y as f64);
            let mut tx = c * xf - s * yf;
            let mut ty = (s * xf + c * yf).abs();
            if spikes > 2 {
                let mut angle = ty.atan2(tx);
                while angle > PI / spikes as f64 {
                    let (sx, sy) = (tx, ty);
                    tx = cs * sx - ss * sy;
                    ty = ss * sx + cs * sy;
                    angle -= 2.0 * PI / spikes as f64;
                }
            }
            ty *= aspect_ratio;
            let d = match shape {
                Shape::Circle => (tx * tx + ty * ty).sqrt(),
                Shape::Square => tx.abs().max(ty.abs()),
                Shape::Diamond => tx.abs() + ty.abs(),
            };
            let a = if d < radius + 1.0 { lookup.get((d * OVERSAMPLING as f64).round_ties_even() as usize).copied().unwrap_or(0.0) } else { 0.0 };
            let i = center + y as isize * w_i + x as isize;
            if (0..total).contains(&i) {
                mask.data[i as usize] = a;
            }
            if spikes % 2 == 0 {
                let j = center - y as isize * w_i - x as isize;
                if (0..total).contains(&j) {
                    mask.data[j as usize] = a;
                }
            }
        }
    }
    mask
}

/// `gimp_brush_generated_transform_mask` 的參數換算:把繪畫選項(長寬比 -20..20、角度 度)變成生成式筆刷的
/// (比例 ≥ 1、角度 度)。
///
/// `brush-angle` 在 GIMP 內部存成 `−角度 / 360`(圈);長寬比為負時,生成式筆刷等於轉 90° 後取倒數。
fn shape_params(aspect_option: f64, angle_option_deg: f64) -> (f64, f64) {
    let ratio = (aspect_option.abs() * 19.0 / 20.0 + 1.0).min(20.0);
    let mut turns = -angle_option_deg / 360.0;
    if aspect_option < 0.0 {
        turns += 0.25;
    }
    turns = ((turns % 1.0) + 1.0) % 1.0;
    (ratio, turns * 360.0)
}

/// 筆刷的來源:生成式筆刷(含預設圓形),或載入的位圖筆刷。
#[derive(Clone)]
pub enum BrushSource {
    Generated(Arc<GeneratedBrush>),
    Bitmap(Arc<LoadedBrush>),
    /// 筆刷管線(`.gih`):許多位圖筆刷,每個動作事件依規則挑一支。
    Pipe(Arc<BrushPipe>),
}

impl BrushSource {
    /// 管線的代表筆刷(`GimpBrushPipe` 的遮罩、軸、間距與大小都取自第一支,`gimp_brush_pipe_load` 最後幾行)。
    fn lead(&self) -> BrushSource {
        match self {
            BrushSource::Pipe(p) => BrushSource::Bitmap(p.brushes[0].clone()),
            other => other.clone(),
        }
    }

    /// 筆刷的座標軸(`gimp_brush_get_x_axis` / `_y_axis`),取點間距用:位圖筆刷是半寬與半高;生成式筆刷是
    /// `gimp_brush_generated_get_size` 算出的軸(原生半徑、長寬比與角度)。
    pub fn axes(&self) -> ((f64, f64), (f64, f64)) {
        match &self.lead() {
            BrushSource::Pipe(_) => unreachable!(),
            BrushSource::Generated(g) => {
                let angle = (g.angle * 1000.0).round_ties_even() / 1000.0;
                let (s, c) = (angle.to_radians().sin(), angle.to_radians().cos());
                let short = g.radius / g.aspect_ratio;
                let x = (c * g.radius, -s * g.radius);
                let y = if g.spikes > 2 { (s * g.radius, c * g.radius) } else { (s * short, c * short) };
                (x, y)
            }
            BrushSource::Bitmap(b) => ((b.w as f64 / 2.0, 0.0), (0.0, b.h as f64 / 2.0)),
        }
    }

    /// 原生遮罩的長邊(`gimp_brush_core_eval_transform_dynamics` 的 `max_side`)。
    pub fn max_side(&self) -> usize {
        match &self.lead() {
            BrushSource::Pipe(_) => unreachable!(),
            BrushSource::Generated(g) => g.native.0.max(g.native.1),
            BrushSource::Bitmap(b) => b.w.max(b.h),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            BrushSource::Generated(g) => &g.name,
            BrushSource::Bitmap(b) => &b.name,
            BrushSource::Pipe(p) => &p.name,
        }
    }

    /// 選這支筆刷時 GIMP 連結進繪畫選項的原生值(`gimp_paint_options_set_default_brush_*`):
    /// `(大小, 硬度, 長寬比選項, 角度, 間距 %)`。
    /// 生成式:大小 = 不帶長寬比與角度的遮罩邊長、硬度與角度取筆刷的、長寬比由比例換回選項值 `(比例 − 1) × 20 / 19`;
    /// 其他筆刷:大小 = 遮罩邊長、硬度 1、長寬比與角度 0。
    pub fn defaults(&self) -> (f32, f32, f32, f32, u32) {
        match &self.lead() {
            BrushSource::Pipe(_) => unreachable!(),
            BrushSource::Generated(g) => {
                let (w, h, ..) = get_size(g.shape, g.radius, g.spikes, 1.0, 0.0, false);
                (w.max(h) as f32, g.hardness as f32, ((g.aspect_ratio - 1.0) * 20.0 / 19.0) as f32, g.angle as f32, g.spacing)
            }
            BrushSource::Bitmap(b) => (b.w.max(b.h) as f32, 1.0, 0.0, 0.0, b.spacing),
        }
    }

    pub fn is_color(&self) -> bool {
        matches!(self.lead(), BrushSource::Bitmap(b) if b.color)
    }

    pub fn size(&self) -> (usize, usize) {
        match &self.lead() {
            BrushSource::Pipe(_) => unreachable!(),
            BrushSource::Generated(g) => g.native,
            BrushSource::Bitmap(b) => (b.w, b.h),
        }
    }
}

/// 筆刷在某個大小、長寬比、角度、硬度下的遮罩,加上落筆時的子像素快取。
pub struct StampBrush {
    base: BrushMask,
    /// 彩色筆刷變形後的像素圖(3 通道);落筆時顏色取自它,不用前景色。
    pixmap: Option<Arc<MaskU8>>,
    soft: Vec<Option<BrushMask>>,
    solid: Vec<Option<BrushMask>>,
}

const KERNEL_SUBSAMPLE: usize = 4;

impl StampBrush {
    /// `size` 是畫面上的筆刷大小(像素);縮放比 = `size / 原生遮罩邊長`
    /// (`gimp_brush_core_eval_transform_dynamics`)。
    #[cfg(test)]
    pub fn new(source: &BrushSource, size: f32, aspect_option: f32, angle_option_deg: f32, hardness: f32) -> Self {
        Self::with_scale(source, size as f64 / source.max_side() as f64, aspect_option, angle_option_deg, hardness, (0.0, false))
    }

    /// 同 `new`,但縮放比由呼叫端給(筆刷管線:縮放比用整條管線的長邊,遮罩取目前選到的那支筆刷)。
    ///
    /// `symmetry` = (角度 度, 反射):對稱繪畫給這一筆的變形(`gimp_symmetry_get_transform`)。GIMP 把角度加進
    /// 筆刷角度(`gimp_brush_core_get_angle`,筆刷角度存成 `−度 / 360`,所以相當於選項角度減去它),反射與位圖 / 生成式
    /// 筆刷的反射旗標相同(`core->reflect` 只有 lock-to-view 會設,這裡沒有)。
    pub fn with_scale(source: &BrushSource, scale: f64, aspect_option: f32, angle_option_deg: f32, hardness: f32, symmetry: (f64, bool)) -> Self {
        let (sym_angle, reflect) = symmetry;
        let angle_option_deg = (angle_option_deg as f64 - sym_angle) as f32;
        let mut pixmap = None;
        let base = match source {
            BrushSource::Generated(g) => {
                let (ratio, angle) = shape_params(aspect_option as f64, angle_option_deg as f64);
                generated_mask(g.shape, g.radius * scale, g.spikes, hardness as f64, ratio, angle, reflect)
            }
            BrushSource::Pipe(_) => unreachable!("a stamp is made from one brush of the pipe"),
            BrushSource::Bitmap(b) => {
                // `brush_angle = −角度 / 360`,`gimp_brush_core_get_angle` 再折回 [0, 1)。
                let turns = (((-(angle_option_deg as f64) / 360.0) % 1.0) + 1.0) % 1.0;
                if b.color {
                    pixmap = Some(Arc::new(transform_pixmap(b, scale, aspect_option as f64, turns, reflect, hardness as f64)));
                }
                BrushMask::from_u8(&transform_bitmap(b, scale, aspect_option as f64, turns, reflect, hardness as f64))
            }
        };
        StampBrush { base, pixmap, soft: vec![None; (KERNEL_SUBSAMPLE + 1) * (KERNEL_SUBSAMPLE + 1)], solid: vec![None; 4] }
    }

    /// 彩色筆刷的像素圖(落筆時顏色的來源;沒有 = 用前景色)。
    pub fn pixmap(&self) -> Option<Arc<MaskU8>> {
        self.pixmap.clone()
    }

    #[cfg(test)]
    pub fn base(&self) -> &BrushMask {
        &self.base
    }

    /// 在(圖層座標)`x`, `y` 落筆用的遮罩。`hard`:鉛筆的硬邊遮罩(`GIMP_BRUSH_HARD`),否則是子像素取樣。
    /// 回傳的遮罩比原遮罩各邊多 1 格;左上角在 `floor(x) − (寬 >> 1)`。
    pub fn mask_at(&mut self, x: f32, y: f32, hard: bool) -> &BrushMask {
        if hard {
            let (ox, oy) = solid_offsets(&self.base, x as f64, y as f64);
            let slot = oy * 2 + ox;
            if self.solid[slot].is_none() {
                self.solid[slot] = Some(solidify(&self.base, ox, oy));
            }
            self.solid[slot].as_ref().expect("just filled")
        } else {
            let (i1, i2, ox, oy) = subsample_index(&self.base, x as f64, y as f64);
            let slot = i2 * (KERNEL_SUBSAMPLE + 1) + i1;
            if self.soft[slot].is_none() {
                self.soft[slot] = Some(subsample(&self.base, ox, oy, i1, i2));
            }
            self.soft[slot].as_ref().expect("just filled")
        }
    }
}

/// `gimp_brush_core_solidify_mask` 的偏移:偶數邊長的遮罩依小數部分 ≥ 0.5 往右 / 下移一格。
fn solid_offsets(mask: &BrushMask, mut x: f64, mut y: f64) -> (usize, usize) {
    let (mut ox, mut oy) = (0, 0);
    if mask.w % 2 == 0 {
        if x < 0.0 {
            x = x % mask.w as f64 + mask.w as f64;
        }
        if x - x.floor() >= 0.5 {
            ox = 1;
        }
    }
    if mask.h % 2 == 0 {
        if y < 0.0 {
            y = y % mask.h as f64 + mask.h as f64;
        }
        if y - y.floor() >= 0.5 {
            oy = 1;
        }
    }
    (ox, oy)
}

/// `gimp_brush_core_solidify_mask`:非零的像素一律全滿,放在比原遮罩大一圈的緩衝中。
fn solidify(mask: &BrushMask, ox: usize, oy: usize) -> BrushMask {
    let mut dest = BrushMask::zeroed(mask.w + 2, mask.h + 2);
    for j in 0..mask.h {
        for i in 0..mask.w {
            if mask.data[j * mask.w + i] != 0.0 {
                dest.data[(oy + 1 + j) * dest.w + (ox + 1 + i)] = 1.0;
            }
        }
    }
    dest
}

/// `gimp_brush_core_subsample_mask` 選核心與偏移的部分。
fn subsample_index(mask: &BrushMask, x: f64, y: f64) -> (usize, usize, usize, usize) {
    let n = (KERNEL_SUBSAMPLE + 1) as f64;
    let mut index1 = ((x - x.floor()) * n) as usize;
    let mut index2 = ((y - y.floor()) * n) as usize;
    let (mut ox, mut oy) = (0, 0);
    if mask.w % 2 == 0 {
        index1 += KERNEL_SUBSAMPLE >> 1;
        if index1 > KERNEL_SUBSAMPLE {
            index1 -= KERNEL_SUBSAMPLE + 1;
            ox = 1;
        }
    }
    if mask.h % 2 == 0 {
        index2 += KERNEL_SUBSAMPLE >> 1;
        if index2 > KERNEL_SUBSAMPLE {
            index2 -= KERNEL_SUBSAMPLE + 1;
            oy = 1;
        }
    }
    (index1, index2, ox, oy)
}

/// `gimp_brush_core_subsample_mask_impl<gfloat>`:原遮罩的每個像素依核心散到 3×3 個目標像素。
/// 核心係數是 `gimpbrushcore-kernels.h` 的整數除以 256。超出目標範圍的貢獻丟棄(同 GIMP;
/// 那些位置的係數本來就是 0)。
fn subsample(mask: &BrushMask, ox: usize, oy: usize, index1: usize, index2: usize) -> BrushMask {
    let mut dest = BrushMask::zeroed(mask.w + 2, mask.h + 2);
    let kernel = &SUBSAMPLE_KERNEL[index2][index1];
    for j in 0..mask.h {
        for i in 0..mask.w {
            let m = mask.data[j * mask.w + i];
            if m == 0.0 {
                continue;
            }
            for r in 0..3 {
                let dy = j + r + oy;
                if dy >= dest.h {
                    continue;
                }
                for s in 0..3 {
                    let dx = i + s + ox;
                    if dx >= dest.w {
                        continue;
                    }
                    dest.data[dy * dest.w + dx] += m * kernel[r * 3 + s] as f32 / 256.0;
                }
            }
        }
    }
    if mask.quantized {
        // `Subsample<guchar>`:整數累加,`(x + 128) / 256` 取整。用 f32 累加的結果重做一次整數版。
        let mut acc = vec![0u32; dest.w * dest.h];
        for j in 0..mask.h {
            for i in 0..mask.w {
                let m = (mask.data[j * mask.w + i] * 255.0).round() as u32;
                for r in 0..3 {
                    for s in 0..3 {
                        let (dy, dx) = (j + r + oy, i + s + ox);
                        if dy < dest.h && dx < dest.w {
                            acc[dy * dest.w + dx] += m * kernel[r * 3 + s] as u32;
                        }
                    }
                }
            }
        }
        for (d, a) in dest.data.iter_mut().zip(acc) {
            *d = ((a + 128) / 256).min(255) as f32 / 255.0;
        }
        dest.quantized = true;
    }
    dest
}

/// `gimpbrushcore-kernels.h` 的 `Subsample::kernel[5][5][9]`(`[y 的小數][x 的小數][3×3]`)。
#[rustfmt::skip]
const SUBSAMPLE_KERNEL: [[[u16; 9]; 5]; 5] = [
    [
        [64, 64, 0, 64, 64, 0, 0, 0, 0],
        [25, 103, 0, 25, 103, 0, 0, 0, 0],
        [0, 128, 0, 0, 128, 0, 0, 0, 0],
        [0, 103, 25, 0, 103, 25, 0, 0, 0],
        [0, 64, 64, 0, 64, 64, 0, 0, 0],
    ],
    [
        [25, 25, 0, 103, 103, 0, 0, 0, 0],
        [6, 44, 0, 44, 162, 0, 0, 0, 0],
        [0, 50, 0, 0, 206, 0, 0, 0, 0],
        [0, 44, 6, 0, 162, 44, 0, 0, 0],
        [0, 25, 25, 0, 103, 103, 0, 0, 0],
    ],
    [
        [0, 0, 0, 128, 128, 0, 0, 0, 0],
        [0, 0, 0, 50, 206, 0, 0, 0, 0],
        [0, 0, 0, 0, 256, 0, 0, 0, 0],
        [0, 0, 0, 0, 206, 50, 0, 0, 0],
        [0, 0, 0, 0, 128, 128, 0, 0, 0],
    ],
    [
        [0, 0, 0, 103, 103, 0, 25, 25, 0],
        [0, 0, 0, 44, 162, 0, 6, 44, 0],
        [0, 0, 0, 0, 206, 0, 0, 50, 0],
        [0, 0, 0, 0, 162, 44, 0, 44, 6],
        [0, 0, 0, 0, 103, 103, 0, 25, 25],
    ],
    [
        [0, 0, 0, 64, 64, 0, 64, 64, 0],
        [0, 0, 0, 25, 103, 0, 25, 103, 0],
        [0, 0, 0, 0, 128, 0, 0, 128, 0],
        [0, 0, 0, 0, 103, 25, 0, 103, 25],
        [0, 0, 0, 0, 64, 64, 0, 64, 64],
    ],
];

// ───────────────────────── 位圖筆刷(.gbr / .gpb) ─────────────────────────

/// 8 位元的點陣(1 通道 = 遮罩,GIMP 的 `Y u8`;3 通道 = 像素圖,`R'G'B' u8`)。
#[derive(Clone, Debug, PartialEq)]
pub struct MaskU8 {
    pub w: usize,
    pub h: usize,
    pub channels: usize,
    pub data: Vec<u8>,
}

/// 載入的位圖筆刷(`gimp_brush_load_brush`)。
pub struct LoadedBrush {
    pub name: String,
    pub w: usize,
    pub h: usize,
    /// 筆刷自帶的間距(百分比,`GimpBrushHeader.spacing`)。
    pub spacing: u32,
    /// 有彩色像素圖(RGBA 的 `.gbr`,或附帶圖樣的 `.gpb`)。
    pub color: bool,
    /// 已算出的遮罩 mipmap,鍵是 (水平減半次數, 垂直減半次數)。
    mips: Mutex<HashMap<(usize, usize), Arc<MaskU8>>>,
    /// 同上,像素圖的。
    pixmap_mips: Mutex<HashMap<(usize, usize), Arc<MaskU8>>>,
}

const GIMP_BRUSH_MAGIC: u32 = u32::from_be_bytes(*b"GIMP");
const GIMP_PATTERN_MAGIC: u32 = u32::from_be_bytes(*b"GPAT");
/// `GIMP_BRUSH_MAX_SIZE`、`GIMP_BRUSH_MAX_NAME`。
const MAX_SIZE: u32 = 10_000;
const MAX_NAME: usize = 256;

impl LoadedBrush {
    /// 解析 `.gbr` / `.gpb`。檔頭欄位都是大端(`GimpBrushHeader`):檔頭大小、版本、寬、高、位元組數、魔術數、間距,
    /// 接著是以 NUL 結尾的名稱與 `寬 × 高 × 位元組數` 的資料。
    /// - 版本 1 沒有魔術數與間距(間距固定 25);
    /// - 版本 3 是 CinePaint 的 16 位浮點灰階(位元組數 18);
    /// - 灰階後面緊接著同尺寸的圖樣(`GPAT`,3 位元組)就是舊的 `.gpb`:圖樣當彩色像素圖;
    /// - RGBA:RGB 是像素圖,alpha 是遮罩。
    pub fn from_gbr(bytes: &[u8]) -> Result<Self, String> {
        Self::from_gbr_prefix(bytes).map(|(b, _)| b)
    }

    /// 同 `from_gbr`,另外回傳用掉的位元組數(`.gih` 把許多 `.gbr` 接在一起,載入器是從串流依序讀)。
    pub fn from_gbr_prefix(bytes: &[u8]) -> Result<(Self, usize), String> {
        let be = |at: usize| -> Result<u32, String> {
            bytes.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| "truncated brush header".to_string())
        };
        let (mut header_size, version, width, height, mut depth) = (be(0)?, be(4)?, be(8)?, be(12)?, be(16)?);
        if width == 0 {
            return Err("invalid brush width 0".into());
        }
        if height == 0 {
            return Err("invalid brush height 0".into());
        }
        if depth == 0 {
            return Err("invalid brush depth 0".into());
        }
        if width > MAX_SIZE || height > MAX_SIZE {
            return Err(format!("brush too large: {width} x {height}"));
        }
        let (spacing, fixed) = match version {
            1 => {
                header_size += 8;
                (25, 20)
            }
            2 | 3 if be(20)? == GIMP_BRUSH_MAGIC => {
                if version == 3 {
                    if depth != 18 {
                        return Err(format!("unknown depth {depth}"));
                    }
                    depth = 2;
                }
                (be(24)?, 28)
            }
            _ => return Err(format!("unknown brush version {version}")),
        };
        if (header_size as usize) < 28 {
            return Err("unsupported brush format".into());
        }
        let name_len = header_size as usize - 28;
        if name_len > MAX_NAME {
            return Err(format!("brush name is too long: {name_len}"));
        }
        let name_bytes = bytes.get(fixed..fixed + name_len).ok_or("truncated brush name")?;
        let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(name_bytes.len());
        let name = if name_len == 0 { "Unnamed".to_string() } else { String::from_utf8_lossy(&name_bytes[..end]).into_owned() };
        let (w, h, depth) = (width as usize, height as usize, depth as usize);
        let start = fixed + name_len;
        let data = bytes.get(start..start + w * h * depth).ok_or("truncated brush data")?;
        let mut consumed = start + w * h * depth;
        let (mask, pixmap) = match depth {
            1 => {
                // 舊的 `.gpb`:後面接著同尺寸的圖樣。
                let rest = &bytes[start + w * h..];
                let pattern = (|| {
                    let pbe = |at: usize| rest.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
                    let (hs, ver, pw, ph, pb, magic) = (pbe(0)?, pbe(4)?, pbe(8)?, pbe(12)?, pbe(16)?, pbe(20)?);
                    if magic == GIMP_PATTERN_MAGIC && ver == 1 && hs > 24 && pb == 3 && pw as usize == w && ph as usize == h {
                        rest.get(hs as usize..hs as usize + w * h * 3).map(|d| d.to_vec())
                    } else {
                        None
                    }
                })();
                if let Some(p) = &pattern {
                    // 圖樣的檔頭(`header_size`)加上像素。
                    let hs = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
                    consumed = start + w * h + hs + p.len();
                }
                (data.to_vec(), pattern)
            }
            // CinePaint:每個值是 32 位浮點的高 16 位。
            2 => (data.chunks_exact(2).map(|p| (f32::from_bits((u16::from_be_bytes([p[0], p[1]]) as u32) << 16) * 255.0 + 0.5) as u8).collect(), None),
            4 => (data.chunks_exact(4).map(|p| p[3]).collect(), Some(data.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect())),
            _ => return Err(format!("unsupported brush depth {depth}: GIMP brushes must be GRAY or RGBA")),
        };
        let level0 = |data: Vec<u8>, channels| {
            let mut m = HashMap::new();
            m.insert((0, 0), Arc::new(MaskU8 { w, h, channels, data }));
            Mutex::new(m)
        };
        let color = pixmap.is_some();
        Ok((
            LoadedBrush {
                name,
                w,
                h,
                spacing,
                color,
                mips: level0(mask, 1),
                pixmap_mips: level0(pixmap.unwrap_or_default(), 3),
            },
            consumed,
        ))
    }

    /// `gimp_brush_mipmap_get`:依縮放比選最接近(不小於)的 mipmap,並把縮放比乘上 2 的冪補回。
    fn mipmap(&self, pixmap: bool, scale_x: &mut f64, scale_y: &mut f64) -> Arc<MaskU8> {
        let n_horz = (self.w as f64).log2().floor() as usize + 1;
        let n_vert = (self.h as f64).log2().floor() as usize + 1;
        let level = |scale: f64, n: usize| -> usize {
            let v = (1.0 / scale.max(0.0)).ln() / std::f64::consts::LN_2;
            // SAFE_CLAMP:NaN 當 0。
            let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, (n - 1) as f64) };
            v.floor() as usize
        };
        let (x, y) = (level(*scale_x, n_horz), level(*scale_y, n_vert));
        *scale_x *= 2f64.powi(x as i32);
        *scale_y *= 2f64.powi(y as i32);
        let mut mips = if pixmap { self.pixmap_mips.lock() } else { self.mips.lock() }.expect("mip cache");
        if let Some(m) = mips.get(&(x, y)) {
            return m.clone();
        }
        for i in 1..=(x + y) as i64 {
            let (mut u, mut v) = (x as i64 - i, y as i64);
            if u < 0 {
                v += u;
                u = 0;
            }
            while u <= x as i64 && v >= 0 {
                if mips.contains_key(&(u as usize, v as usize)) {
                    while x as i64 - u > y as i64 - v {
                        let src = mips[&(u as usize, v as usize)].clone();
                        mips.insert((u as usize + 1, v as usize), Arc::new(downscale(&src, true, false)));
                        u += 1;
                    }
                    while y as i64 - v > x as i64 - u {
                        let src = mips[&(u as usize, v as usize)].clone();
                        mips.insert((u as usize, v as usize + 1), Arc::new(downscale(&src, false, true)));
                        v += 1;
                    }
                    while u < x as i64 {
                        let src = mips[&(u as usize, v as usize)].clone();
                        mips.insert((u as usize + 1, v as usize + 1), Arc::new(downscale(&src, true, true)));
                        u += 1;
                        v += 1;
                    }
                    return mips[&(u as usize, v as usize)].clone();
                }
                u += 1;
                v -= 1;
            }
        }
        unreachable!("the level 0 mipmap always exists")
    }
}

/// `MipmapAlgorithms::downscale / _horz / _vert`:2 × 2(或 2 × 1、1 × 2)取平均,`(Σ + n / 2) / n`。
fn downscale(src: &MaskU8, horz: bool, vert: bool) -> MaskU8 {
    let (w, h) = (if horz { src.w / 2 } else { src.w }, if vert { src.h / 2 } else { src.h });
    let (sx, sy) = (if horz { 2 } else { 1 }, if vert { 2 } else { 1 });
    let n = src.channels;
    let mut data = Vec::with_capacity(w * h * n);
    for y in 0..h {
        for x in 0..w {
            for c in 0..n {
                let mut sum = 0u32;
                for dy in 0..sy {
                    for dx in 0..sx {
                        sum += src.data[((y * sy + dy) * src.w + x * sx + dx) * n + c] as u32;
                    }
                }
                let k = (sx * sy) as u32;
                data.push(((sum + k / 2) / k) as u8);
            }
        }
    }
    MaskU8 { w, h, channels: n, data }
}

/// `GimpMatrix3`(`coeff[列][欄]`)。
#[derive(Clone, Copy)]
struct Matrix3([[f64; 3]; 3]);

impl Matrix3 {
    fn identity() -> Self {
        Matrix3([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
    }

    fn translate(&mut self, x: f64, y: f64) {
        let [g, h, i] = self.0[2];
        for (k, v) in [g, h, i].into_iter().enumerate() {
            self.0[0][k] += x * v;
            self.0[1][k] += y * v;
        }
    }

    fn scale(&mut self, x: f64, y: f64) {
        for k in 0..3 {
            self.0[0][k] *= x;
            self.0[1][k] *= y;
        }
    }

    fn rotate(&mut self, theta: f64) {
        let (cost, sint) = (theta.cos(), theta.sin());
        for k in 0..3 {
            let (t1, t2) = (self.0[0][k], self.0[1][k]);
            self.0[0][k] = cost * t1 - sint * t2;
            self.0[1][k] = sint * t1 + cost * t2;
        }
    }

    fn invert(&mut self) {
        let m = self.0;
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[1][0] * (m[0][1] * m[2][2] - m[0][2] * m[2][1])
            + m[2][0] * (m[0][1] * m[1][2] - m[0][2] * m[1][1]);
        if det == 0.0 {
            return;
        }
        let det = 1.0 / det;
        self.0[0][0] = (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * det;
        self.0[1][0] = -(m[1][0] * m[2][2] - m[1][2] * m[2][0]) * det;
        self.0[2][0] = (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * det;
        self.0[0][1] = -(m[0][1] * m[2][2] - m[0][2] * m[2][1]) * det;
        self.0[1][1] = (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * det;
        self.0[2][1] = -(m[0][0] * m[2][1] - m[0][1] * m[2][0]) * det;
        self.0[0][2] = (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * det;
        self.0[1][2] = -(m[0][0] * m[1][2] - m[0][2] * m[1][0]) * det;
        self.0[2][2] = (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * det;
    }

    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        let m = &self.0;
        let w = m[2][0] * x + m[2][1] * y + m[2][2];
        let w = if w == 0.0 { 1.0 } else { 1.0 / w };
        ((m[0][0] * x + m[0][1] * y + m[0][2]) * w, (m[1][0] * x + m[1][1] * y + m[1][2]) * w)
    }

    fn is_identity(&self) -> bool {
        (0..3).all(|i| (0..3).all(|j| (self.0[i][j] - if i == j { 1.0 } else { 0.0 }).abs() <= 1e-6))
    }
}

/// `gimp_brush_transform_get_scale`。
fn transform_scale(scale: f64, aspect_ratio: f64) -> (f64, f64) {
    if aspect_ratio < 0.0 {
        (scale * (1.0 + aspect_ratio / 20.0), scale)
    } else {
        (scale, scale * (1.0 - aspect_ratio / 20.0))
    }
}

/// `gimp_brush_transform_matrix`。`angle` 是圈數(0..1)。
fn transform_matrix(width: f64, height: f64, sx: f64, sy: f64, angle: f64, reflect: bool) -> Matrix3 {
    let (cx, cy) = (width / 2.0, height / 2.0);
    let mut m = Matrix3::identity();
    m.scale(sx, sy);
    m.translate(-cx * sx, -cy * sy);
    m.rotate(-2.0 * PI * angle);
    if reflect {
        m.scale(-1.0, 1.0);
    }
    m.translate(cx * sx, cy * sy);
    m
}

/// `gimp_brush_transform_bounding_box`:`(x, y, 寬, 高)`,寬高至少 1。
fn bounding_box(w: usize, h: usize, m: &Matrix3) -> (i32, i32, i32, i32) {
    let (w, h) = (w as f64, h as f64);
    let pts = [m.point(0.0, 0.0), m.point(w, 0.0), m.point(0.0, h), m.point(w, h)];
    let min_x = pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let max_x = pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let min_y = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_y = pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let x = (min_x - 0.5).ceil() as i32;
    let y = (min_y - 0.5).ceil() as i32;
    (x, y, (((max_x - 0.5).ceil() as i32) - x).max(1), (((max_y - 0.5).ceil() as i32) - y).max(1))
}

/// `gimp_brush_transform_blur_radius`。
fn blur_radius(w: i32, h: i32, hardness: f64) -> i32 {
    ((1.0 - hardness) * (0.5f64.sqrt() - 0.5) * w.min(h) as f64).floor() as i32
}

/// `gimp_brush_transform_adjust_hardness_matrix`。
fn adjust_hardness_matrix(w: f64, h: f64, radius: f64, m: &mut Matrix3) {
    if radius == 0.0 {
        return;
    }
    let scale = (w.min(h) - 2.0 * radius) / w.min(h);
    m.scale(scale, scale);
    m.translate((1.0 - scale) * w / 2.0, (1.0 - scale) * h / 2.0);
}

/// `gimp_brush_real_transform_mask`:縮放、旋轉、長寬比與硬度(位圖筆刷的遮罩)。`angle` 是圈數(0..1)。
pub fn transform_bitmap(brush: &LoadedBrush, scale: f64, aspect_ratio: f64, angle: f64, reflect: bool, hardness: f64) -> MaskU8 {
    let (mut sx, mut sy) = transform_scale(scale, aspect_ratio);
    let source = brush.mipmap(false, &mut sx, &mut sy);
    transform_source(&source, sx, sy, angle, reflect, hardness)
}

/// `gimp_brush_real_transform_pixmap`:同一個變形套在彩色像素圖上(算法與遮罩完全相同,只是 3 個通道)。
pub fn transform_pixmap(brush: &LoadedBrush, scale: f64, aspect_ratio: f64, angle: f64, reflect: bool, hardness: f64) -> MaskU8 {
    let (mut sx, mut sy) = transform_scale(scale, aspect_ratio);
    let source = brush.mipmap(true, &mut sx, &mut sy);
    transform_source(&source, sx, sy, angle, reflect, hardness)
}

/// 雙線性變形的本體(定點數,12 位小數)與硬度模糊。
fn transform_source(source: &MaskU8, sx: f64, sy: f64, angle: f64, reflect: bool, hardness: f64) -> MaskU8 {
    let (sw, sh) = (source.w as i32, source.h as i32);
    let nc = source.channels;
    let mut matrix = transform_matrix(sw as f64, sh as f64, sx, sy, angle, reflect);
    if matrix.is_identity() && hardness == 1.0 {
        return source.clone();
    }
    let (x, y, dw, dh) = bounding_box(source.w, source.h, &matrix);
    let mut radius = 0;
    if hardness < 1.0 {
        let unrotated = transform_matrix(sw as f64, sh as f64, sx, sy, 0.0, false);
        let (_, _, uw, uh) = bounding_box(source.w, source.h, &unrotated);
        radius = blur_radius(uh, uw, hardness);
        adjust_hardness_matrix(dw as f64, dh as f64, radius as f64, &mut matrix);
    }
    matrix.translate(-(x as f64), -(y as f64));
    matrix.invert();
    matrix.translate(-0.5, -0.5);

    // 用反變換後目的影像四個角的位置決定來源的起點與每步的 U、V 增量。
    const FRACTION_BITS: i32 = 12;
    const INT_MULTIPLE: i32 = 1 << FRACTION_BITS;
    let (dw_u, dh_u) = (dw as usize, dh as usize);
    let (t_lx, t_ly) = matrix.point(0.5, 0.5);
    let (t_rx, t_ry) = matrix.point(dw as f64 - 0.5, 0.5);
    let (b_lx, b_ly) = matrix.point(0.5, dh as f64 - 0.5);
    let step = |delta: f64, n: i32| (delta / (n - 1).max(1) as f64 * INT_MULTIPLE as f64) as i32;
    let (ux, uy) = (step(t_rx - t_lx, dw), step(t_ry - t_ly, dw));
    let (vx, vy) = (step(b_lx - t_lx, dh), step(b_ly - t_ly, dh));
    let (x_min, y_min) = (-INT_MULTIPLE / 2, -INT_MULTIPLE / 2);
    let (x_max, y_max) = (sw * INT_MULTIPLE - INT_MULTIPLE / 2, sh * INT_MULTIPLE - INT_MULTIPLE / 2);
    let mut out = vec![0u8; dw_u * dh_u * nc];
    let (mut row_x, mut row_y) = ((t_lx * INT_MULTIPLE as f64) as i32, (t_ly * INT_MULTIPLE as f64) as i32);
    let at = |px: i32, py: i32, c: usize| source.data[(py as usize * source.w + px as usize) * nc + c] as u64;
    for v in 0..dh_u {
        let (mut cx, mut cy) = (row_x, row_y);
        for u in 0..dw_u {
            if cx >= x_min && cx < x_max && cy >= y_min && cy < y_max {
                let (px, py) = (cx >> FRACTION_BITS, cy >> FRACTION_BITS);
                let (mut p00, mut p10, mut p01, mut p11) = ((px, py), (px + 1, py), (px, py + 1), (px + 1, py + 1));
                if px < 0 {
                    p00 = p10;
                    p01 = p11;
                } else if px >= sw - 1 {
                    p10 = p00;
                    p11 = p01;
                }
                if py < 0 {
                    p00 = p01;
                    p10 = p11;
                } else if py >= sh - 1 {
                    p01 = p00;
                    p11 = p10;
                }
                let dx = (cx & (INT_MULTIPLE - 1)) as u64;
                let dy = (cy & (INT_MULTIPLE - 1)) as u64;
                let (ox, oy) = (INT_MULTIPLE as u64 - dx, INT_MULTIPLE as u64 - dy);
                for c in 0..nc {
                    let sum = (at(p00.0, p00.1, c) * ox + at(p10.0, p10.1, c) * dx) * oy + (at(p01.0, p01.1, c) * ox + at(p11.0, p11.1, c) * dx) * dy;
                    out[(v * dw_u + u) * nc + c] = (sum >> (2 * FRACTION_BITS)) as u8;
                }
            }
            cx += ux;
            cy += uy;
        }
        row_x += vx;
        row_y += vy;
    }
    let mut result = MaskU8 { w: dw_u, h: dh_u, channels: nc, data: out };
    blur(&mut result, radius.max(0) as usize);
    result
}

/// `gimp_brush_transform_blur`:核心的 (dx, dy) 權重是 `|dy × n + dx|`(`n = 2r + 1`;等於把長度 n² 的陣列
/// `|i − n² / 2|` 排成 n × n),總權重 `m (m + 1)`(`m = n² / 2`),超出邊界的像素當 0。
/// GIMP 用滑動視窗;這裡每個像素用「每列的水平和與加權和」做 O(r),結果相同(測試對照直接的雙重迴圈)。
fn blur(buf: &mut MaskU8, r: usize) {
    let (w, h, nc) = (buf.w, buf.h, buf.channels);
    if r == 0 || w <= 1 || h <= 1 {
        return;
    }
    let n = (2 * r + 1) as f64;
    let m = ((n * n) / 2.0).floor();
    let weight_inv = 1.0 / (m * (m + 1.0));
    for c in 0..nc {
        // 每個像素、水平方向 ±r 視窗內的 Σp、Σ(dx·p)、Σ(|dx|·p)。
        let mut sum = vec![0f64; w * h];
        let mut wsum = vec![0f64; w * h];
        let mut asum = vec![0f64; w * h];
        for y in 0..h {
            for x in 0..w {
                let (mut s, mut ws, mut a) = (0.0, 0.0, 0.0);
                for dx in -(r as i64)..=r as i64 {
                    let xx = x as i64 + dx;
                    if xx < 0 || xx >= w as i64 {
                        continue;
                    }
                    let p = buf.data[(y * w + xx as usize) * nc + c] as f64;
                    s += p;
                    ws += dx as f64 * p;
                    a += dx.abs() as f64 * p;
                }
                sum[y * w + x] = s;
                wsum[y * w + x] = ws;
                asum[y * w + x] = a;
            }
        }
        for y in 0..h {
            for x in 0..w {
                let mut acc = asum[y * w + x];
                for k in 1..=r {
                    let kn = k as f64 * n;
                    if y + k < h {
                        acc += kn * sum[(y + k) * w + x] + wsum[(y + k) * w + x];
                    }
                    if y >= k {
                        acc += kn * sum[(y - k) * w + x] - wsum[(y - k) * w + x];
                    }
                }
                buf.data[(y * w + x) * nc + c] = (acc * weight_inv + 0.5).floor().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

// ───────────────────────── 筆刷管線(.gih) ─────────────────────────

/// `PipeSelectModes`(`gimpbrushpipe.h`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeSelect {
    Constant,
    Incremental,
    Angular,
    Velocity,
    Random,
    Pressure,
    TiltX,
    TiltY,
}

/// 筆刷管線(`GimpBrushPipe`):`n_brushes` 支位圖筆刷排成 `dimension` 維的格子,每一維有大小(rank)與選取方式。
pub struct BrushPipe {
    pub name: String,
    pub brushes: Vec<Arc<LoadedBrush>>,
    pub rank: Vec<usize>,
    pub select: Vec<PipeSelect>,
    stride: Vec<usize>,
}

/// 管線在一筆之中的選取狀態(`pipe->index`):每一維目前的索引與亂數狀態。
pub struct PipeState {
    index: Vec<usize>,
    rng: u64,
    /// 選到的筆刷(`pipe->current`)。
    pub current: usize,
}

/// 選筆刷用的座標(`GimpCoords` 中管線用得到的欄位)。`direction` 是 0..1 圈(`gimp_coords_direction`)。
#[derive(Clone, Copy, Debug, Default)]
pub struct PipeCoords {
    pub x: f64,
    pub y: f64,
    pub pressure: f64,
    pub direction: f64,
    pub velocity: f64,
    pub xtilt: f64,
    pub ytilt: f64,
}

/// `gimp_coords_direction`:`a` 是前一點,`b` 是目前點;原地不動沿用 `a.direction`。
pub fn coords_direction(a: &PipeCoords, b: &PipeCoords) -> f64 {
    let (dx, dy) = (a.x - b.x, a.y - b.y);
    if dx == 0.0 && dy == 0.0 {
        a.direction
    } else if dx == 0.0 {
        if dy > 0.0 { 0.25 } else { 0.75 }
    } else if dy == 0.0 {
        if dx < 0.0 { 0.0 } else { 0.5 }
    } else {
        let mut d = (-dy / dx).atan() / (2.0 * PI);
        if dx > 0.0 {
            d += 0.5;
        }
        if d < 0.0 {
            d += 1.0;
        }
        d
    }
}

impl BrushPipe {
    /// `gimp_brush_pipe_load`:第一行名稱,第二行 `筆刷數 參數`,接著是依序接在一起的 `.gbr`。
    /// 參數是 `gimp_pixpipe_params_parse` 的 `dim:` / `rankN:` / `selN:`(其他欄位 GIMP 也不使用);
    /// 沒有參數 = 一維、大小 = 筆刷數、incremental(`gimp_brush_pipe_set_params`)。
    pub fn from_gih(bytes: &[u8]) -> Result<Self, String> {
        let corrupt = || "Fatal parse error in brush file: File is corrupt.".to_string();
        let mut pos = 0;
        let mut line = || -> Option<String> {
            let mut s = Vec::new();
            while pos < bytes.len() {
                let c = bytes[pos];
                pos += 1;
                if c == b'\n' || s.len() >= 1024 {
                    break;
                }
                s.push(c);
            }
            (!s.is_empty() && s.len() < 1024).then(|| String::from_utf8_lossy(&s).into_owned())
        };
        let name = line().ok_or_else(corrupt)?;
        let second = line().ok_or_else(corrupt)?;
        let digits = second.trim_start().find(|c: char| !c.is_ascii_digit() && c != '-' && c != '+').unwrap_or(second.trim_start().len());
        let n: i64 = second.trim_start()[..digits].parse().unwrap_or(0);
        if n < 1 {
            return Err(corrupt());
        }
        let params = second.trim_start()[digits..].trim_start().to_string();
        let mut brushes = Vec::new();
        for _ in 0..n {
            let (b, used) = LoadedBrush::from_gbr_prefix(&bytes[pos..])?;
            pos += used;
            brushes.push(Arc::new(b));
        }
        let n = brushes.len();
        let (mut rank, mut select);
        if params.is_empty() {
            rank = vec![n];
            select = vec![PipeSelect::Incremental];
        } else {
            // `gimp_pixpipe_params_init` 的預設:dim 1、rank0 = 1、其餘 rank 0、選取 random。
            let mut dim = 1usize;
            let mut ranks = [1i64, 0, 0, 0];
            let mut sels = ["random".to_string(), "random".to_string(), "random".to_string(), "random".to_string()];
            for token in params.split([' ', '\r', '\n']).filter(|t| !t.is_empty()) {
                let Some((key, value)) = token.split_once(':') else { continue };
                let atoi = |s: &str| -> i64 {
                    let t = s.trim_start();
                    let end = t.find(|c: char| !c.is_ascii_digit() && !(c == '-' || c == '+')).unwrap_or(t.len());
                    t[..end].parse().unwrap_or(0)
                };
                if key == "dim" {
                    dim = atoi(value).clamp(1, 4) as usize;
                } else if let Some(i) = key.strip_prefix("rank") {
                    let i = atoi(i);
                    if i >= 0 && (i as usize) < dim.max(4) {
                        ranks[i as usize] = atoi(value);
                    }
                } else if let Some(i) = key.strip_prefix("sel") {
                    let i = atoi(i);
                    if i >= 0 && (i as usize) < dim.max(4) {
                        sels[i as usize] = value.to_string();
                    }
                }
            }
            rank = (0..dim).map(|i| ranks[i].max(1) as usize).collect();
            select = (0..dim)
                .map(|i| match sels[i].as_str() {
                    "incremental" => PipeSelect::Incremental,
                    "angular" => PipeSelect::Angular,
                    "velocity" => PipeSelect::Velocity,
                    "random" => PipeSelect::Random,
                    "pressure" => PipeSelect::Pressure,
                    "xtilt" => PipeSelect::TiltX,
                    "ytilt" => PipeSelect::TiltY,
                    _ => PipeSelect::Constant,
                })
                .collect();
        }
        // rank 是檔案給的,乘積可能溢位;GIMP 在這種參數上同樣讀不出一致的 stride。
        let total = rank.iter().try_fold(1usize, |a, &r| a.checked_mul(r)).ok_or("Fatal parse error in brush file: Inconsistent parameters.")?;
        let mut stride = vec![0; rank.len()];
        for i in 0..rank.len() {
            stride[i] = if i == 0 { total / rank[i] } else { stride[i - 1] / rank[i] };
        }
        if *stride.last().unwrap() != 1 {
            return Err("Fatal parse error in brush file: Inconsistent parameters.".into());
        }
        rank.shrink_to_fit();
        select.shrink_to_fit();
        Ok(BrushPipe { name, brushes, rank, select, stride })
    }

    pub fn new_state(&self) -> PipeState {
        PipeState { index: vec![0; self.rank.len()], rng: 0x2545_F491_4F6C_DD1D, current: 0 }
    }

    /// `gimp_brush_pipe_want_null_motion`:有「angular」維的管線在原地不動時不畫(不知道該選哪支)。
    pub fn wants_null_motion(&self) -> bool {
        self.brushes.len() == 1 || !self.select.contains(&PipeSelect::Angular)
    }

    /// `gimp_brush_pipe_select_brush`:每個動作事件選一次,選到的筆刷用在這個事件的所有印章。
    /// 亂數用固定種子的 xorshift(GIMP 用 `g_random_int_range`,結果本來就不可重現)。
    pub fn select_brush(&self, st: &mut PipeState, c: &PipeCoords) -> usize {
        if self.brushes.len() == 1 {
            return 0;
        }
        let rint = |v: f64| v.round_ties_even() as i64;
        let mut brushix = 0usize;
        for i in 0..self.rank.len() {
            let rank = self.rank[i] as i64;
            let ix = match self.select[i] {
                PipeSelect::Incremental => (st.index[i] as i64 + 1) % rank,
                PipeSelect::Angular => rint((1.0 - c.direction + 0.25) * rank as f64) % rank,
                PipeSelect::Velocity => (c.velocity * rank as f64).round() as i64,
                PipeSelect::Random => {
                    st.rng ^= st.rng << 13;
                    st.rng ^= st.rng >> 7;
                    st.rng ^= st.rng << 17;
                    (st.rng % rank as u64) as i64
                }
                PipeSelect::Pressure => rint(c.pressure * (rank - 1) as f64),
                PipeSelect::TiltX => rint(c.xtilt / 2.0 * rank as f64) + rank / 2,
                PipeSelect::TiltY => rint(c.ytilt / 2.0 * rank as f64) + rank / 2,
                PipeSelect::Constant => st.index[i] as i64,
            };
            st.index[i] = ix.clamp(0, rank - 1) as usize;
            brushix += self.stride[i] * st.index[i];
        }
        st.current = brushix.min(self.brushes.len() - 1);
        st.current
    }
}

// ───────────────────────── 生成式筆刷(.vbr) ─────────────────────────

/// 生成式筆刷(`GimpBrushGenerated`):形狀、半徑、尖角數、硬度、長寬比(≥ 1)、角度(度)與間距。
pub struct GeneratedBrush {
    pub name: String,
    pub shape: Shape,
    pub radius: f64,
    pub spikes: i32,
    pub hardness: f64,
    pub aspect_ratio: f64,
    pub angle: f64,
    /// 百分比。
    pub spacing: u32,
    /// 原生遮罩的邊長(`gimp_brush_get_width / height`;縮放比的分母)。
    native: (usize, usize),
}

impl GeneratedBrush {
    /// `gimp_brush_generated_new` + 各個 `set_*` 的夾限。
    pub fn new(name: &str, shape: Shape, radius: f64, spikes: i32, hardness: f64, aspect_ratio: f64, angle: f64, spacing: u32) -> Self {
        let radius = radius.clamp(0.1, 4000.0);
        let spikes = spikes.clamp(2, 20);
        let hardness = hardness.clamp(0.0, 1.0);
        let aspect_ratio = aspect_ratio.clamp(1.0, 1000.0);
        let angle = if angle < 0.0 { -(angle % 180.0) } else if angle > 180.0 { angle % 180.0 } else { angle };
        let (w, h, ..) = get_size(shape, radius, spikes, aspect_ratio, angle, false);
        GeneratedBrush { name: name.to_string(), shape, radius, spikes, hardness, aspect_ratio, angle, spacing, native: (w, h) }
    }

    /// 預設筆刷 `2. Hardness 050`(原生值依記憶,見檔頭)。
    pub fn default_round() -> Self {
        GeneratedBrush::new("round", Shape::Circle, NATIVE_RADIUS, NATIVE_SPIKES, 0.5, 1.0, 0.0, 10)
    }

    /// `gimp_brush_generated_load`(`.vbr`):文字檔,第一行 `GIMP-VBR`,第二行版本 `1.0` 或 `1.5`(有形狀),
    /// 然後是名稱、(形狀)、間距、半徑、(尖角數)、硬度、長寬比、角度,每行一個。
    pub fn from_vbr(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().enumerate();
        let mut next = |what: &str| -> Result<(usize, &str), String> {
            lines.next().map(|(i, l)| (i + 1, l)).ok_or_else(|| format!("missing {what}"))
        };
        let at = |n: usize, e: String| format!("In line {n} of brush file: {e}");
        let (n, magic) = next("header")?;
        if !magic.starts_with("GIMP-VBR") {
            return Err(at(n, "Not a GIMP brush file.".into()));
        }
        let (n, version) = next("version")?;
        let have_shape = if version.starts_with("1.0") {
            false
        } else if version.starts_with("1.5") {
            true
        } else {
            return Err(at(n, "Unknown GIMP brush version.".into()));
        };
        let (_, name) = next("name")?;
        let name = if name.trim().is_empty() { "Untitled" } else { name.trim() }.to_string();
        let shape = if have_shape {
            let (n, s) = next("shape")?;
            match s.trim() {
                "circle" => Shape::Circle,
                "square" => Shape::Square,
                "diamond" => Shape::Diamond,
                _ => return Err(at(n, "Unknown GIMP brush shape.".into())),
            }
        } else {
            Shape::Circle
        };
        let mut number = |what: &str| -> Result<f64, String> {
            let (n, s) = next(what)?;
            s.trim().parse::<f64>().map_err(|_| at(n, format!("Invalid brush {what}.")))
        };
        let spacing = number("spacing")?;
        let radius = number("radius")?;
        let spikes = if have_shape {
            let v = number("spike count")?;
            if v.fract() != 0.0 || !(2.0..=20.0).contains(&v) {
                return Err(at(0, "Invalid brush spike count.".into()));
            }
            v as i32
        } else {
            2
        };
        let hardness = number("hardness")?;
        let aspect = number("aspect ratio")?;
        let angle = number("angle")?;
        Ok(GeneratedBrush::new(&name, shape, radius, spikes, hardness, aspect, angle, spacing as u32))
    }
}

/// 全域的筆刷庫(筆刷是資源,不屬於任何文件)。
pub enum LibraryBrush {
    Generated(Arc<GeneratedBrush>),
    Bitmap(Arc<LoadedBrush>),
    Pipe(Arc<BrushPipe>),
}

impl LibraryBrush {
    pub fn name(&self) -> &str {
        match self {
            LibraryBrush::Generated(g) => &g.name,
            LibraryBrush::Bitmap(b) => &b.name,
            LibraryBrush::Pipe(p) => &p.name,
        }
    }

    pub fn source(&self) -> BrushSource {
        match self {
            LibraryBrush::Generated(g) => BrushSource::Generated(g.clone()),
            LibraryBrush::Bitmap(b) => BrushSource::Bitmap(b.clone()),
            LibraryBrush::Pipe(p) => BrushSource::Pipe(p.clone()),
        }
    }
}

pub struct BrushLibrary {
    brushes: Mutex<Vec<LibraryBrush>>,
}

impl Default for BrushLibrary {
    /// 內建預設筆刷 `"round"`。
    fn default() -> Self {
        BrushLibrary { brushes: Mutex::new(vec![LibraryBrush::Generated(Arc::new(GeneratedBrush::default_round()))]) }
    }
}

impl BrushLibrary {
    /// 拿掉一支筆刷;預設的 `"round"` 留著。
    pub fn remove(&self, name: &str) -> bool {
        let mut all = self.brushes.lock().expect("brush library");
        let before = all.len();
        all.retain(|b| b.name() != name || name == "round");
        all.len() != before
    }

    /// 原生大小的遮罩(面板的縮圖用);管線取第一支。
    pub fn mask(&self, name: &str) -> Option<(usize, usize, Vec<u8>)> {
        let source = self.all().into_iter().find(|b| b.name() == name)?;
        match source.lead() {
            BrushSource::Pipe(_) => unreachable!("lead() is never a pipe"),
            BrushSource::Generated(g) => {
                let m = generated_mask(g.shape, g.radius, g.spikes, g.hardness, g.aspect_ratio, g.angle, false);
                Some((m.w, m.h, m.data.iter().map(|v| (v * 255.0 + 0.5) as u8).collect()))
            }
            BrushSource::Bitmap(b) => {
                let m = b.mips.lock().expect("mip cache").get(&(0, 0))?.clone();
                Some((m.w, m.h, m.data.to_vec()))
            }
        }
    }

    /// 登錄一支筆刷;同名的取代舊的。
    pub fn register(&self, brush: LibraryBrush) -> BrushSource {
        let source = brush.source();
        let mut all = self.brushes.lock().expect("brush library");
        match all.iter_mut().find(|b| b.name() == brush.name()) {
            Some(slot) => *slot = brush,
            None => all.push(brush),
        }
        source
    }

    pub fn get(&self, name: &str) -> Option<BrushSource> {
        self.brushes.lock().expect("brush library").iter().find(|b| b.name() == name).map(LibraryBrush::source)
    }

    pub fn all(&self) -> Vec<BrushSource> {
        self.brushes.lock().expect("brush library").iter().map(LibraryBrush::source).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round() -> BrushSource {
        BrushSource::Generated(Arc::new(GeneratedBrush::default_round()))
    }

    /// 預設筆刷:半徑 25 的圓,遮罩 51 × 51,大小預設就是 51(縮放 1)。
    #[test]
    fn the_native_brush_is_51_pixels() {
        assert_eq!(BrushSource::Generated(Arc::new(GeneratedBrush::default_round())).max_side(), 51);
        let m = generated_mask(Shape::Circle, 25.0, 2, 0.5, 1.0, 0.0, false);
        assert_eq!((m.w, m.h), (51, 51));
        // 查表是 1 px 寬的窗平均,所以中心略小於 1(0.99858…);硬度 0.5 時邊緣(d = r)已降到很小。
        let center = m.data[25 * 51 + 25];
        assert!((0.998..1.0).contains(&center), "{center}");
        assert!(m.data[25 * 51] < 0.05, "left edge, distance 25: {}", m.data[25 * 51]);
        assert_eq!(m.data[25 * 51 + 20], m.data[25 * 51 + 30], "symmetric about the centre");
    }

    /// 長寬比選項 10 → 比例 10.5;負值等於轉 90°:短邊是 y(正)或 x(負)。
    #[test]
    fn the_aspect_option_becomes_a_ratio_and_a_quarter_turn() {
        assert_eq!(shape_params(10.0, 0.0), (10.5, 0.0));
        assert_eq!(shape_params(20.0, 0.0).0, 20.0);
        let (ratio, angle) = shape_params(-10.0, 0.0);
        assert_eq!((ratio, angle), (10.5, 90.0));
        // 角度選項正值 = 內部負角:−30° → 330°。
        assert_eq!(shape_params(0.0, 30.0).1, 330.0);
    }

    /// 壓扁的筆刷:長邊 = 半徑,短邊 = 半徑 / 比例,遮罩尺寸跟著變。
    #[test]
    fn a_flat_brush_is_as_tall_as_radius_over_ratio() {
        let m = generated_mask(Shape::Circle, 20.0, 2, 1.0, 4.0, 0.0, false);
        assert_eq!((m.w, m.h), (41, 11));
        // 轉 90° 後長邊變垂直。
        let m = generated_mask(Shape::Circle, 20.0, 2, 1.0, 4.0, 90.0, false);
        assert_eq!((m.w, m.h), (11, 41));
    }

    /// 子像素核心每一列的係數和是 256(整張遮罩的總量不變)。
    #[test]
    fn the_subsample_kernels_keep_the_total() {
        for row in SUBSAMPLE_KERNEL.iter() {
            for k in row.iter() {
                assert_eq!(k.iter().map(|&v| v as u32).sum::<u32>(), 256);
            }
        }
        // 對齊在像素中心(小數 0.4..0.6 → 索引 2)時不改變遮罩。
        let mut b = StampBrush::new(&round(), 11.0, 0.0, 0.0, 1.0);
        let base = b.base().clone();
        let sub = b.mask_at(5.5, 5.5, false).clone();
        for j in 0..base.h {
            for i in 0..base.w {
                assert_eq!(sub.data[(j + 1) * sub.w + (i + 1)], base.data[j * base.w + i]);
            }
        }
    }

    /// 硬邊:任何非零的像素都是 1。
    #[test]
    fn the_solid_mask_is_all_or_nothing() {
        let mut b = StampBrush::new(&round(), 21.0, 0.0, 0.0, 0.5);
        let m = b.mask_at(10.5, 10.5, true).clone();
        assert!(m.data.iter().all(|&v| v == 0.0 || v == 1.0));
        assert_eq!(m.data[(m.h / 2) * m.w + m.w / 2], 1.0);
    }

    /// 組一個 `.gbr`(版本 2)。
    fn gbr(name: &str, w: u32, h: u32, depth: u32, spacing: u32, data: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        let size = 28 + name.len() as u32 + 1;
        for v in [size, 2, w, h, depth, u32::from_be_bytes(*b"GIMP"), spacing] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(name.as_bytes());
        b.push(0);
        b.extend_from_slice(data);
        b
    }

    fn solid(w: usize, h: usize, v: u8) -> LoadedBrush {
        LoadedBrush::from_gbr(&gbr("solid", w as u32, h as u32, 1, 20, &vec![v; w * h])).unwrap()
    }

    /// `gimp_brush_load_brush`:名稱、間距與灰階資料;RGBA 只取 alpha;版本 1 的間距固定 25。
    #[test]
    fn a_gbr_file_loads_like_gimps_loader() {
        let b = LoadedBrush::from_gbr(&gbr("Star", 2, 2, 1, 33, &[0, 64, 128, 255])).unwrap();
        assert_eq!((b.name.as_str(), b.w, b.h, b.spacing, b.color), ("Star", 2, 2, 33, false));
        assert_eq!(b.mips.lock().unwrap()[&(0, 0)].data, vec![0, 64, 128, 255]);
        let rgba = LoadedBrush::from_gbr(&gbr("Color", 1, 2, 4, 10, &[1, 2, 3, 40, 4, 5, 6, 250])).unwrap();
        assert!(rgba.color);
        assert_eq!(rgba.mips.lock().unwrap()[&(0, 0)].data, vec![40, 250]);
        // 版本 1:5 個欄位的檔頭(20 位元組),名稱緊接著。
        let mut v1 = Vec::new();
        for v in [20 + 2, 1, 1, 1, 1] {
            v1.extend_from_slice(&(v as u32).to_be_bytes());
        }
        v1.extend_from_slice(b"A\0");
        v1.push(200);
        let b = LoadedBrush::from_gbr(&v1).unwrap();
        assert_eq!((b.name.as_str(), b.spacing, b.mips.lock().unwrap()[&(0, 0)].data.clone()), ("A", 25, vec![200]));
    }

    #[test]
    fn a_broken_gbr_file_is_refused() {
        let good = gbr("x", 2, 2, 1, 20, &[1, 2, 3, 4]);
        assert!(LoadedBrush::from_gbr(&good[..10]).is_err(), "truncated header");
        assert!(LoadedBrush::from_gbr(&good[..good.len() - 1]).is_err(), "truncated data");
        assert!(LoadedBrush::from_gbr(&gbr("x", 0, 2, 1, 20, &[])).is_err(), "zero width");
        assert!(LoadedBrush::from_gbr(&gbr("x", 2, 2, 3, 20, &[0; 12])).is_err(), "depth 3");
        assert!(LoadedBrush::from_gbr(&gbr("x", 10_001, 1, 1, 20, &[])).is_err(), "too large");
        let mut bad_magic = good.clone();
        bad_magic[20] = b'X';
        assert!(LoadedBrush::from_gbr(&bad_magic).is_err());
    }

    /// `gimp_brush_mipmap`:縮到一半以下時改用減半的 mipmap,取 `(Σ + n / 2) / n`,縮放比補回 2 的冪。
    #[test]
    fn mipmaps_halve_with_rounding_and_restore_the_scale() {
        let data: Vec<u8> = (0..16).map(|i| i * 10).collect();
        let b = LoadedBrush::from_gbr(&gbr("m", 4, 4, 1, 20, &data)).unwrap();
        let (mut sx, mut sy) = (0.5, 0.5);
        let m = b.mipmap(false, &mut sx, &mut sy);
        assert_eq!((m.w, m.h, sx, sy), (2, 2, 1.0, 1.0));
        // 左上 2×2:0,10,40,50 → (100 + 2) / 4 = 25。
        assert_eq!(m.data[0], 25);
        // 只有水平縮小時只減半寬。
        let (mut sx, mut sy) = (0.5, 1.0);
        let m = b.mipmap(false, &mut sx, &mut sy);
        assert_eq!((m.w, m.h, sx, sy), (2, 4, 1.0, 1.0));
        assert_eq!(m.data[0], 5, "(0 + 10 + 1) / 2");
        // 放大不用 mipmap。
        let (mut sx, mut sy) = (3.0, 3.0);
        assert_eq!(b.mipmap(false, &mut sx, &mut sy).w, 4);
    }

    /// 縮放 1、硬度 1、不轉:原樣;放大一倍:尺寸加倍,常數遮罩仍是常數(雙線性)。
    #[test]
    fn the_bitmap_transform_scales_and_keeps_constants() {
        let b = LoadedBrush::from_gbr(&gbr("g", 3, 2, 1, 20, &[0, 100, 200, 50, 150, 250])).unwrap();
        let same = transform_bitmap(&b, 1.0, 0.0, 0.0, false, 1.0);
        assert_eq!((same.w, same.h, same.data), (3, 2, vec![0, 100, 200, 50, 150, 250]));
        let big = transform_bitmap(&solid(2, 2, 255), 2.0, 0.0, 0.0, false, 1.0);
        assert_eq!((big.w, big.h), (4, 4));
        assert!(big.data.iter().all(|&v| v == 255));
        let small = transform_bitmap(&solid(4, 4, 200), 0.5, 0.0, 0.0, false, 1.0);
        assert_eq!((small.w, small.h), (2, 2));
        assert!(small.data.iter().all(|&v| v == 200));
    }

    /// 長寬比 10(`scale_y = 0.5`)與轉 90°(圈數 0.25):尺寸跟著變。
    #[test]
    fn the_bitmap_transform_applies_aspect_and_angle() {
        let flat = transform_bitmap(&solid(8, 8, 255), 1.0, 10.0, 0.0, false, 1.0);
        assert_eq!((flat.w, flat.h), (8, 4));
        let turned = transform_bitmap(&solid(8, 8, 255), 1.0, 10.0, 0.25, false, 1.0);
        assert_eq!((turned.w, turned.h), (4, 8));
        let wide = transform_bitmap(&solid(8, 8, 255), 1.0, -10.0, 0.0, false, 1.0);
        assert_eq!((wide.w, wide.h), (4, 8));
    }

    /// 硬度 < 1 時先把內容縮小、再用核心 `|dy × n + dx|` 模糊;模糊半徑 = `floor((1 − 硬度) × (√½ − ½) × 短邊)`。
    #[test]
    fn hardness_blurs_the_bitmap_brush() {
        assert_eq!(blur_radius(100, 100, 0.5), 10);
        assert_eq!(blur_radius(100, 100, 1.0), 0);
        let soft = transform_bitmap(&solid(40, 40, 255), 1.0, 0.0, 0.0, false, 0.5);
        assert_eq!((soft.w, soft.h), (40, 40));
        assert!(soft.data[20 * 40 + 20] > 200, "the middle stays solid");
        assert!(soft.data[0] < 50, "the corner fades");
        assert!(soft.data[20 * 40] < soft.data[20 * 40 + 20]);
    }

    /// 快速模糊 = 直接照核心定義的雙重迴圈(邊界外當 0、權重固定)。
    #[test]
    fn the_fast_blur_equals_the_direct_kernel() {
        let (w, h, r) = (9usize, 7usize, 2usize);
        let data: Vec<u8> = (0..w * h).map(|i| ((i * 37 + 11) % 256) as u8).collect();
        let n = 2 * r + 1;
        let m = (n * n / 2) as f64;
        let mut expect = vec![0u8; w * h];
        for y in 0..h as i64 {
            for x in 0..w as i64 {
                let mut acc = 0.0;
                for dy in -(r as i64)..=r as i64 {
                    for dx in -(r as i64)..=r as i64 {
                        let (xx, yy) = (x + dx, y + dy);
                        if xx < 0 || yy < 0 || xx >= w as i64 || yy >= h as i64 {
                            continue;
                        }
                        acc += (dy * n as i64 + dx).abs() as f64 * data[yy as usize * w + xx as usize] as f64;
                    }
                }
                expect[y as usize * w + x as usize] = (acc / (m * (m + 1.0)) + 0.5).floor() as u8;
            }
        }
        let mut got = MaskU8 { w, h, channels: 1, data };
        blur(&mut got, r);
        assert_eq!(got.data, expect);
    }

    /// 版本 3(CinePaint):位元組數 18,每個值是 32 位浮點的高 16 位(`0x3F80` = 1.0,`0x3F00` = 0.5)。
    #[test]
    fn a_cinepaint_brush_reads_16_bit_floats() {
        let mut b = gbr("Float", 2, 1, 18, 20, &[0x3F, 0x80, 0x3F, 0x00]);
        b[4..8].copy_from_slice(&3u32.to_be_bytes());
        let l = LoadedBrush::from_gbr(&b).unwrap();
        assert_eq!(l.mips.lock().unwrap()[&(0, 0)].data, vec![255, 128]);
    }

    /// RGBA 的 `.gbr`:RGB 是像素圖、alpha 是遮罩;`.gpb`:灰階後面緊接著同尺寸的圖樣。
    #[test]
    fn color_brushes_keep_their_pixmap() {
        let rgba = LoadedBrush::from_gbr(&gbr("C", 2, 1, 4, 20, &[10, 20, 30, 255, 40, 50, 60, 128])).unwrap();
        assert!(rgba.color);
        assert_eq!(rgba.pixmap_mips.lock().unwrap()[&(0, 0)].data, vec![10, 20, 30, 40, 50, 60]);
        // `.gpb`:灰階遮罩 + 圖樣(頭 24 位元組 + 名稱 "p\0" = 26)+ 像素。
        let mut gpb = gbr("G", 2, 1, 1, 20, &[255, 128]);
        for v in [26u32, 1, 2, 1, 3, u32::from_be_bytes(*b"GPAT")] {
            gpb.extend_from_slice(&v.to_be_bytes());
        }
        gpb.extend_from_slice(b"p\0");
        gpb.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        let l = LoadedBrush::from_gbr(&gpb).unwrap();
        assert!(l.color);
        assert_eq!(l.mips.lock().unwrap()[&(0, 0)].data, vec![255, 128]);
        assert_eq!(l.pixmap_mips.lock().unwrap()[&(0, 0)].data, vec![1, 2, 3, 4, 5, 6]);
        // 灰階後面沒有圖樣就不是彩色。
        assert!(!LoadedBrush::from_gbr(&gbr("N", 2, 1, 1, 20, &[1, 2])).unwrap().color);
    }

    /// 像素圖與遮罩走同一個變形,尺寸一致;常數像素圖變形後仍是常數。
    #[test]
    fn the_pixmap_follows_the_mask_through_the_transform() {
        let data: Vec<u8> = (0..16).flat_map(|_| [200, 100, 50, 255]).collect();
        let b = LoadedBrush::from_gbr(&gbr("C", 4, 4, 4, 20, &data)).unwrap();
        for (scale, ar, angle, hardness) in [(0.5, 0.0, 0.0, 1.0), (1.5, 10.0, 0.125, 0.5)] {
            let m = transform_bitmap(&b, scale, ar, angle, false, hardness);
            let p = transform_pixmap(&b, scale, ar, angle, false, hardness);
            assert_eq!((m.w, m.h, p.w, p.h, p.channels), (m.w, m.h, m.w, m.h, 3));
        }
        let p = transform_pixmap(&b, 2.0, 0.0, 0.0, false, 1.0);
        assert!(p.data.chunks(3).all(|c| c == [200, 100, 50]));
    }

    /// `.vbr`:版本 1.0 沒有形狀與尖角,1.5 有;數值依 `gimp_brush_generated_new` 夾限。
    #[test]
    fn a_vbr_file_makes_a_generated_brush() {
        let g = GeneratedBrush::from_vbr("GIMP-VBR\n1.0\nMy brush\n25\n10.0\n0.30\n2.0\n45.0\n").unwrap();
        assert_eq!((g.name.as_str(), g.shape, g.spacing, g.radius, g.spikes, g.hardness, g.aspect_ratio, g.angle), ("My brush", Shape::Circle, 25, 10.0, 2, 0.3, 2.0, 45.0));
        let g = GeneratedBrush::from_vbr("GIMP-VBR\n1.5\nStar\nsquare\n10\n8.0\n5\n1.0\n1.0\n0.0\n").unwrap();
        assert_eq!((g.shape, g.spikes), (Shape::Square, 5));
        // 夾限:半徑上限 4000、硬度 0..1、長寬比 ≥ 1、角度 > 180 取餘。
        let g = GeneratedBrush::new("c", Shape::Circle, 9999.0, 99, 2.0, 0.2, 270.0, 10);
        assert_eq!((g.radius, g.spikes, g.hardness, g.aspect_ratio, g.angle), (4000.0, 20, 1.0, 1.0, 90.0));
        for bad in ["nope", "GIMP-VBR\n2.0\nx", "GIMP-VBR\n1.5\nx\ncube\n1\n1\n2\n1\n1\n0", "GIMP-VBR\n1.5\nx\ncircle\n1\n1\n1\n1\n1\n0", "GIMP-VBR\n1.0\nx\nabc"] {
            assert!(GeneratedBrush::from_vbr(bad).is_err(), "{bad}");
        }
        assert_eq!(GeneratedBrush::from_vbr("GIMP-VBR\n1.0\n  \n1\n1\n1\n1\n0\n").unwrap().name, "Untitled");
    }

    /// 選筆刷連結的原生值:生成式 = 無長寬比 / 角度的遮罩邊長、硬度、`(比例 − 1) × 20 / 19`、角度、間距。
    #[test]
    fn a_brushs_native_values_are_what_gimp_links() {
        assert_eq!(round().defaults(), (51.0, 0.5, 0.0, 0.0, 10));
        let g = BrushSource::Generated(Arc::new(GeneratedBrush::new("g", Shape::Circle, 10.0, 2, 0.8, 20.0, 30.0, 25)));
        let (size, hardness, aspect, angle, spacing) = g.defaults();
        assert_eq!((size, hardness, aspect, angle, spacing), (21.0, 0.8, 20.0, 30.0, 25));
        let b = BrushSource::Bitmap(Arc::new(LoadedBrush::from_gbr(&gbr("b", 7, 3, 1, 33, &[0; 21])).unwrap()));
        assert_eq!(b.defaults(), (7.0, 1.0, 0.0, 0.0, 33));
        // 縮放比的分母是原生遮罩(含它自己的長寬比與角度):這支又扁又斜,遮罩是 19 × 11,不是 21。
        assert_eq!((g.size(), g.max_side()), ((19, 11), 19));
    }

    fn gih(name: &str, header2: &str, brushes: &[Vec<u8>]) -> Vec<u8> {
        let mut v = format!("{name}\n{header2}\n").into_bytes();
        for b in brushes {
            v.extend_from_slice(b);
        }
        v
    }

    fn three() -> Vec<Vec<u8>> {
        (0..3u8).map(|i| gbr(&format!("b{i}"), 1, 1, 1, 20, &[10 + i])).collect()
    }

    /// `.gih`:名稱行、`筆刷數 參數` 行,後面接著依序的 `.gbr`;沒有參數 = 一維 incremental。
    #[test]
    fn a_gih_file_is_a_pipe_of_gbr_brushes() {
        let p = BrushPipe::from_gih(&gih("Pipe", "3", &three())).unwrap();
        assert_eq!((p.name.as_str(), p.brushes.len(), p.rank.clone(), p.select.clone()), ("Pipe", 3, vec![3], vec![PipeSelect::Incremental]));
        assert_eq!(p.brushes[2].name, "b2");
        // 兩維:rank 3 × 2,第一維 incremental、第二維 pressure;stride = [2, 1]。
        let two = (0..6u8).map(|i| gbr("x", 1, 1, 1, 20, &[i])).collect::<Vec<_>>();
        let p = BrushPipe::from_gih(&gih("P", "6 ncells:6 dim:2 rank0:3 sel0:incremental rank1:2 sel1:pressure", &two)).unwrap();
        assert_eq!((p.rank.clone(), p.select.clone(), p.stride.clone()), (vec![3, 2], vec![PipeSelect::Incremental, PipeSelect::Pressure], vec![2, 1]));
        // 壞的:沒有筆刷、筆刷不夠、格子數對不上。
        assert!(BrushPipe::from_gih(b"x\n0\n").is_err());
        assert!(BrushPipe::from_gih(&gih("P", "3", &three()[..2])).is_err());
        assert!(BrushPipe::from_gih(&gih("P", "3 dim:2 rank0:2 sel0:random rank1:0 sel1:random", &three())).is_ok(), "rank 0 counts as 1");
    }

    /// `gimp_brush_pipe_select_brush`:incremental 從索引 1 開始(先加一再用)、繞回;pressure 四捨五入到 rank − 1;
    /// angular 把方向換成索引(加 90°);constant 不動。
    #[test]
    fn the_pipe_selects_like_gimp() {
        let p = BrushPipe::from_gih(&gih("P", "3", &three())).unwrap();
        let mut st = p.new_state();
        let c = PipeCoords::default();
        assert_eq!((0..5).map(|_| p.select_brush(&mut st, &c)).collect::<Vec<_>>(), vec![1, 2, 0, 1, 2]);

        let p = BrushPipe::from_gih(&gih("P", "3 dim:1 rank0:3 sel0:pressure", &three())).unwrap();
        let mut st = p.new_state();
        let at = |pressure| PipeCoords { pressure, ..Default::default() };
        assert_eq!([0.0, 0.24, 0.26, 0.5, 1.0].map(|v| p.select_brush(&mut st, &at(v))), [0, 0, 1, 1, 2]);

        let p = BrushPipe::from_gih(&gih("P", "3 dim:1 rank0:3 sel0:angular", &three())).unwrap();
        assert!(!p.wants_null_motion());
        let mut st = p.new_state();
        // 方向 0(往右)→ (1 − 0 + 0.25) × 3 = 3.75 → 4 % 3 = 1;方向 0.25 → 3.0 → 0;方向 0.75 → 1.5 → 2(偶數)。
        let dir = |d| PipeCoords { direction: d, ..Default::default() };
        assert_eq!([0.0, 0.25, 0.75].map(|d| p.select_brush(&mut st, &dir(d))), [1, 0, 2]);

        let p = BrushPipe::from_gih(&gih("P", "3 dim:1 rank0:3 sel0:constant", &three())).unwrap();
        let mut st = p.new_state();
        assert_eq!((0..3).map(|_| p.select_brush(&mut st, &c)).collect::<Vec<_>>(), vec![0, 0, 0]);

        // 隨機:每次都在範圍內,而且不會總是同一支。
        let p = BrushPipe::from_gih(&gih("P", "3 dim:1 rank0:3 sel0:random", &three())).unwrap();
        let mut st = p.new_state();
        let picks: Vec<usize> = (0..60).map(|_| p.select_brush(&mut st, &c)).collect();
        assert!(picks.iter().all(|&i| i < 3) && (0..3).all(|i| picks.contains(&i)));
    }

    /// `gimp_coords_direction`:右 = 0、上 = 0.25、左 = 0.5、下 = 0.75;原地不動沿用前一個方向。
    #[test]
    fn the_stroke_direction_is_in_turns() {
        let at = |x, y| PipeCoords { x, y, direction: 0.9, ..Default::default() };
        let d = |a: PipeCoords, b: PipeCoords| coords_direction(&a, &b);
        let o = at(0.0, 0.0);
        assert_eq!([d(o, at(5.0, 0.0)), d(o, at(0.0, -5.0)), d(o, at(-5.0, 0.0)), d(o, at(0.0, 5.0))], [0.0, 0.25, 0.5, 0.75]);
        assert_eq!(d(o, o), 0.9);
        assert!((d(o, at(5.0, -5.0)) - 0.125).abs() < 1e-12);
        assert!((d(o, at(-5.0, 5.0)) - 0.625).abs() < 1e-12);
    }

    /// 反射把生成式筆刷的 cos 反號:橢圓往另一個斜向傾斜;沒有反射的 180° 旋轉對橢圓沒有差別。
    #[test]
    fn the_reflected_ellipse_leans_the_other_way() {
        let lean = |m: &BrushMask| {
            // 左上與右上象限的覆蓋量差:正 = 偏向左上到右下。
            let (w, h) = (m.w, m.h);
            let q = |x0: usize, y0: usize| (0..h / 2).flat_map(|y| (0..w / 2).map(move |x| (x, y))).map(|(x, y)| m.data[(y0 + y) * w + x0 + x]).sum::<f32>();
            q(0, 0) - q(w / 2 + 1, 0)
        };
        let plain = generated_mask(Shape::Circle, 20.0, 2, 1.0, 4.0, 45.0, false);
        let reflected = generated_mask(Shape::Circle, 20.0, 2, 1.0, 4.0, 45.0, true);
        let turned = generated_mask(Shape::Circle, 20.0, 2, 1.0, 4.0, 225.0, false);
        assert!(lean(&plain) * lean(&reflected) < 0.0, "{} {}", lean(&plain), lean(&reflected));
        assert_eq!(plain.data, turned.data, "an ellipse is symmetric under a half turn");
    }

    /// 對稱給的角度加進筆刷角度(筆刷角度存成 `−度`,所以選項角度減去它)。
    #[test]
    fn the_symmetry_angle_turns_the_brush() {
        let g = BrushSource::Generated(Arc::new(GeneratedBrush::new("g", Shape::Circle, 10.0, 2, 1.0, 5.0, 0.0, 10)));
        let mut a = StampBrush::with_scale(&g, 1.0, 0.0, 0.0, 1.0, (90.0, false));
        let mut b = StampBrush::with_scale(&g, 1.0, 0.0, 270.0, 1.0, (0.0, false));
        assert_eq!(a.mask_at(0.5, 0.5, false).data, b.mask_at(0.5, 0.5, false).data);
    }
}
