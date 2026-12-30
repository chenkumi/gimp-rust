//! 線性光合成(文件的 `BlendSpace::Linear`,GIMP 3 的預設行為)。
//!
//! 依據(GPL-3.0-or-later):`app/operations/layer-modes/gimp-layer-modes.c` 的模式表。
//! - 合成(composite)空間:這裡支援的模式全部是線性光。
//! - 混合函式(blend)空間:Multiply 線性;Screen、Overlay、Difference 感知(sRGB 編碼值);
//!   Darken、Lighten 是逐通道取極值,兩個空間結果相同。
//!
//! 合成模式依 `gimpoperationlayermode-composite.c`:Normal 是聯集,其他模式 clip-to-backdrop。
//!
//! 累加器是**預乘的線性 RGBA16**(每像素 8 位元組,小端):8 位元線性值在暗部精度不夠。

use std::sync::OnceLock;

use gimp_engine::BlendMode;

/// 累加器每像素位元組數。
pub(crate) const BPP: usize = 8;

const MAX: u32 = 65535;

struct Tables {
    /// sRGB 8 位元 → 線性 16 位元。
    dec: [u16; 256],
    /// 線性 16 位元 → sRGB 8 位元。
    enc8: Vec<u8>,
    /// 16 位元圖層用:sRGB 16 位元 ↔ 線性 16 位元(索引是輸入值)。
    dec16: Vec<u16>,
    enc16: Vec<u16>,
    /// 線性 ↔ sRGB 的 0..=1 浮點對照(索引是輸入值 × 65535),只給需要感知空間的混合函式用。
    encf: Vec<f32>,
    decf: Vec<f32>,
}

/// 合成與混合的空間,加上像素的儲存方式(GIMP 的 `BlendSpace` 與精度的 TRC)。
///
/// - `Off`:感知混合(文件的 `BlendSpace::Perceptual`),累加器是編碼值,不走這裡的表。
/// - `Srgb`:線性光混合,像素存 sRGB 編碼值(非線性精度,預設)。
/// - `Raw`:線性光混合,像素**直接存線性值**(線性精度,`ColorSpace::LINEAR_SRGB`);解碼與編碼是恆等。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Off,
    Srgb,
    Raw,
}

impl Light {
    /// 文件的混合空間與儲存的傳遞函數。線性儲存只在線性光混合下成立(`NewDocument` 與 XCF 讀入保證)。
    pub fn of(blend: gimp_engine::BlendSpace, transfer: gimp_engine::TransferFunction) -> Self {
        match (blend, transfer) {
            (gimp_engine::BlendSpace::Perceptual, _) => Light::Off,
            (_, gimp_engine::TransferFunction::Linear) => Light::Raw,
            _ => Light::Srgb,
        }
    }

    /// 線性光混合(`Srgb` 或 `Raw`)。
    pub fn on(self) -> bool {
        self != Light::Off
    }

    pub fn raw(self) -> bool {
        self == Light::Raw
    }
}

/// `Raw` 用恆等的表;`Srgb` 與 `Off` 用 sRGB 的表。
fn tabs(light: Light) -> &'static Tables {
    if light.raw() { raw_tables() } else { tables() }
}

fn raw_tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| build(true))
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| build(false))
}

fn build(raw: bool) -> Tables {
    {
        let to_linear = |v: f64| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let to_srgb = |v: f64| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        let unit = |i: u32| i as f64 / MAX as f64;
        // 線性儲存:儲存值就是線性值,解碼與編碼只換位元深度。
        let (dec_f, enc_f): (fn(f64) -> f64, fn(f64) -> f64) = if raw { (|v| v, |v| v) } else { (to_linear, to_srgb) };
        Tables {
            dec: std::array::from_fn(|i| (dec_f(i as f64 / 255.0) * MAX as f64 + 0.5) as u16),
            dec16: (0..=MAX).map(|i| (dec_f(unit(i)) * MAX as f64 + 0.5) as u16).collect(),
            enc16: (0..=MAX).map(|i| (enc_f(unit(i)) * MAX as f64 + 0.5) as u16).collect(),
            enc8: (0..=MAX).map(|i| (enc_f(unit(i)) * 255.0 + 0.5) as u8).collect(),
            encf: (0..=MAX).map(|i| to_srgb(unit(i)) as f32).collect(),
            decf: (0..=MAX).map(|i| to_linear(unit(i)) as f32).collect(),
        }
    }
}

/// sRGB 編碼的 8 位元值(筆刷像素圖、檢色)→ 圖層儲存的 8 位元值。
pub(crate) fn stored8(light: Light, v: u8) -> u8 {
    if light.raw() { ((tables().dec[v as usize] as u32 * 255 + 32767) / 65535) as u8 } else { v }
}

/// sRGB 編碼的 8 位元值 → 圖層儲存的 16 位元值。
pub(crate) fn stored16(light: Light, v: u8) -> u16 {
    if light.raw() { tables().dec[v as usize] } else { v as u16 * 257 }
}

/// 圖層儲存的 8 位元值 → sRGB 編碼的 8 位元值(檢色、縮圖與魔術棒的視圖)。
pub(crate) fn view8(light: Light, v: u8) -> u8 {
    if light.raw() { tables().enc8[(v as usize * 257).min(MAX as usize)] } else { v }
}

/// 圖層儲存的 16 位元值 → sRGB 編碼的 8 位元值。
pub(crate) fn view8_from16(light: Light, v: u16) -> u8 {
    if light.raw() { tables().enc8[v as usize] } else { ((v as u32 * 255 + 32767) / 65535) as u8 }
}

/// 線性 16 位元累加器的值 → sRGB 編碼的 8 位元值。
pub(crate) fn srgb8(v: u16) -> u8 {
    tables().enc8[v as usize]
}

/// 儲存的 8 位元值 → 線性 0..=1。
pub(crate) fn decode(light: Light, v: u8) -> f32 {
    tabs(light).dec[v as usize] as f32 / MAX as f32
}

/// 儲存的 16 位元值 → 線性 0..=1。
pub(crate) fn decode16(light: Light, v: u16) -> f32 {
    tabs(light).dec16[v as usize] as f32 / MAX as f32
}

/// 線性 0..=1 → 儲存的 16 位元值。
pub(crate) fn encode16(light: Light, v: f32) -> u16 {
    tabs(light).enc16[index(v)]
}

/// 線性 0..=1 → 儲存的 8 位元值。
pub(crate) fn encode(light: Light, v: f32) -> u8 {
    tabs(light).enc8[index(v)]
}

pub(crate) fn index(v: f32) -> usize {
    (v.clamp(0.0, 1.0) * MAX as f32 + 0.5) as usize
}

#[inline(always)]
fn load(d: &[u8]) -> [u32; 4] {
    std::array::from_fn(|c| u16::from_le_bytes([d[c * 2], d[c * 2 + 1]]) as u32)
}

#[inline(always)]
fn save(d: &mut [u8], v: [u32; 4]) {
    for c in 0..4 {
        d[c * 2..c * 2 + 2].copy_from_slice(&(v[c] as u16).to_le_bytes());
    }
}

/// 四捨五入的 x / 65535(x ≤ 65535·65535)。
#[inline(always)]
fn d65535(x: u32) -> u32 {
    let t = x + 32768;
    (t + (t >> 16)) >> 16
}

/// Normal 混合(預乘 source-over)。`src` 是圖層的 RGBA8(非預乘),`opacity` 為 0..=65535。
pub(crate) fn normal_row(light: Light, dst: &mut [u8], src: &[u8], opacity: u32) {
    let dec = &tabs(light).dec;
    for (d, s) in dst.chunks_exact_mut(BPP).zip(src.chunks_exact(4)) {
        let sa = (s[3] as u32 * opacity + 127) / 255;
        if sa == 0 {
            continue;
        }
        let lin = [dec[s[0] as usize] as u32, dec[s[1] as usize] as u32, dec[s[2] as usize] as u32, MAX];
        if sa >= MAX {
            save(d, lin);
            continue;
        }
        let (p, inv) = (load(d), MAX - sa);
        save(d, std::array::from_fn(|c| d65535(lin[c] * sa + p[c] * inv)));
    }
}

/// 會改變 alpha 的模式(16 位元線性累加器);`src` 是 `bpp` 4(RGBA8)或 8(RGBA16)的圖層像素。
#[allow(clippy::too_many_arguments)]
pub(crate) fn alpha_row(light: Light, dst: &mut [u8], src: &[u8], bpp: usize, opacity: u32, mode: BlendMode, at: (i32, i32), dice: &mut crate::blend::Dice) {
    let t = tabs(light);
    const K: f32 = 1.0 / MAX as f32;
    let op = opacity as f32 * K;
    for (i, (d, s)) in dst.chunks_exact_mut(BPP).zip(src.chunks_exact(bpp)).enumerate() {
        let sa = if bpp == 8 { src16(s, 3) as f32 * K } else { s[3] as f32 / 255.0 } * op;
        let roll = dice.roll(mode, at.0 + i as i32, at.1);
        if sa <= 0.0 {
            continue;
        }
        let l = std::array::from_fn(|c| (if bpp == 8 { t.dec16[src16(s, c) as usize] } else { t.dec[s[c] as usize] }) as f32 * K);
        let v = load(d);
        let out = crate::blend::over_alpha_premultiplied(mode, std::array::from_fn(|c| v[c] as f32 * K), l, sa, roll, op, true);
        save(d, out.map(|x| (x * MAX as f32 + 0.5).clamp(0.0, MAX as f32) as u32));
    }
}

/// 非 Normal 混合(clip-to-backdrop):co = as·ab·B(cb,cs) + p·(1−as);ao = ab,全部在線性光。
pub(crate) fn mode_row(light: Light, dst: &mut [u8], src: &[u8], opacity: u32, mode: BlendMode) {
    let t = tabs(light);
    let raw = light.raw();
    const K: f32 = 1.0 / MAX as f32;
    let op = opacity as f32 * K;
    for (d, s) in dst.chunks_exact_mut(BPP).zip(src.chunks_exact(4)) {
        let sa = s[3] as f32 / 255.0 * op;
        if sa <= 0.0 {
            continue;
        }
        let v = load(d);
        let ab = v[3] as f32 * K;
        let mut out = v;
        let ext = crate::blend::is_extended(mode).then(|| {
            let cb = std::array::from_fn(|c| if ab > 0.0 { (v[c] as f32 * K / ab).min(1.0) } else { 0.0 });
            let cs = std::array::from_fn(|c| t.dec[s[c] as usize] as f32 * K);
            crate::blend::linear_with(mode, cb, cs, |x| t.encf[index(x)], |x| t.decf[index(x)])
        });
        for c in 0..3 {
            let p = v[c] as f32 * K;
            let cs = t.dec[s[c] as usize] as f32 * K;
            let cb = if ab > 0.0 { (p / ab).min(1.0) } else { 0.0 };
            let b = match mode {
                _ if ext.is_some() => ext.map_or(0.0, |e| e[c]),
                BlendMode::Multiply => cb * cs,
                BlendMode::Darken => cb.min(cs),
                BlendMode::Lighten => cb.max(cs),
                _ => {
                    // 感知空間的來源值:sRGB 儲存就是儲存值,線性儲存要先編碼。
                    let (eb, es) = (t.encf[index(cb)], if raw { t.encf[index(cs)] } else { s[c] as f32 / 255.0 });
                    let r = match mode {
                        BlendMode::Screen => eb + es - eb * es,
                        BlendMode::Difference => (eb - es).abs(),
                        BlendMode::Overlay => {
                            if eb <= 0.5 {
                                2.0 * eb * es
                            } else {
                                1.0 - 2.0 * (1.0 - eb) * (1.0 - es)
                            }
                        }
                        _ => es,
                    };
                    t.decf[index(r)]
                }
            };
            out[c] = index(sa * ab * b + p * (1.0 - sa)) as u32;
        }
        save(d, out);
    }
}

// ───────────── 16 位元圖層(每像素 4 個小端 `u16`,sRGB 編碼、非預乘) ─────────────
//
// 與 8 位元的 `normal_row` / `mode_row` 同一個算式,只是來源是 16 位元;分開寫是為了不動 8 位元的熱路徑。

#[inline(always)]
fn src16(s: &[u8], c: usize) -> u32 {
    u16::from_le_bytes([s[c * 2], s[c * 2 + 1]]) as u32
}

/// `normal_row` 的 16 位元版:`src` 是 RGBA16(非預乘,sRGB 編碼)。
pub(crate) fn normal_row16(light: Light, dst: &mut [u8], src: &[u8], opacity: u32) {
    let dec = &tabs(light).dec16;
    for (d, s) in dst.chunks_exact_mut(BPP).zip(src.chunks_exact(8)) {
        let sa = d65535(src16(s, 3) * opacity);
        if sa == 0 {
            continue;
        }
        let lin = [dec[src16(s, 0) as usize] as u32, dec[src16(s, 1) as usize] as u32, dec[src16(s, 2) as usize] as u32, MAX];
        if sa >= MAX {
            save(d, lin);
            continue;
        }
        let (p, inv) = (load(d), MAX - sa);
        save(d, std::array::from_fn(|c| d65535(lin[c] * sa + p[c] * inv)));
    }
}

/// `mode_row` 的 16 位元版。
pub(crate) fn mode_row16(light: Light, dst: &mut [u8], src: &[u8], opacity: u32, mode: BlendMode) {
    let t = tabs(light);
    let rawl = light.raw();
    const K: f32 = 1.0 / MAX as f32;
    let op = opacity as f32 * K;
    for (d, s) in dst.chunks_exact_mut(BPP).zip(src.chunks_exact(8)) {
        let sa = src16(s, 3) as f32 * K * op;
        if sa <= 0.0 {
            continue;
        }
        let v = load(d);
        let ab = v[3] as f32 * K;
        let mut out = v;
        let ext = crate::blend::is_extended(mode).then(|| {
            let cb = std::array::from_fn(|c| if ab > 0.0 { (v[c] as f32 * K / ab).min(1.0) } else { 0.0 });
            let cs = std::array::from_fn(|c| t.dec16[src16(s, c) as usize] as f32 * K);
            crate::blend::linear_with(mode, cb, cs, |x| t.encf[index(x)], |x| t.decf[index(x)])
        });
        for c in 0..3 {
            let p = v[c] as f32 * K;
            let raw = src16(s, c);
            let cs = t.dec16[raw as usize] as f32 * K;
            let cb = if ab > 0.0 { (p / ab).min(1.0) } else { 0.0 };
            let b = match mode {
                _ if ext.is_some() => ext.map_or(0.0, |e| e[c]),
                BlendMode::Multiply => cb * cs,
                BlendMode::Darken => cb.min(cs),
                BlendMode::Lighten => cb.max(cs),
                _ => {
                    let (eb, es) = (t.encf[index(cb)], if rawl { t.encf[index(cs)] } else { raw as f32 * K });
                    let r = match mode {
                        BlendMode::Screen => eb + es - eb * es,
                        BlendMode::Difference => (eb - es).abs(),
                        BlendMode::Overlay => {
                            if eb <= 0.5 {
                                2.0 * eb * es
                            } else {
                                1.0 - 2.0 * (1.0 - eb) * (1.0 - es)
                            }
                        }
                        _ => es,
                    };
                    t.decf[index(r)]
                }
            };
            out[c] = index(sa * ab * b + p * (1.0 - sa)) as u32;
        }
        save(d, out);
    }
}

/// 線性預乘累加器 → 儲存編碼、非預乘的 RGBA16(`flatten` 與匯出用;線性儲存就是線性值)。
pub(crate) fn to_rgba16(light: Light, out: &mut [u8], acc: &[u8]) {
    let enc = &tabs(light).enc16;
    for (o, a) in out.chunks_exact_mut(8).zip(acc.chunks_exact(BPP)) {
        let v = load(a);
        let alpha = v[3];
        if alpha == 0 {
            o.fill(0);
            continue;
        }
        for c in 0..3 {
            let straight = ((v[c] as u64 * MAX as u64 + alpha as u64 / 2) / alpha as u64).min(MAX as u64) as usize;
            o[c * 2..c * 2 + 2].copy_from_slice(&enc[straight].to_le_bytes());
        }
        o[6..8].copy_from_slice(&(alpha as u16).to_le_bytes());
    }
}

/// `mix` 的 16 位元版:兩個 sRGB 編碼的 16 位元值,依權重在線性光下混合。
pub(crate) fn mix16(light: Light, old: u16, new: u16, wo: u64, wn: u64) -> u16 {
    let t = tabs(light);
    let sum = t.dec16[old as usize] as u64 * wo + t.dec16[new as usize] as u64 * wn;
    let w = wo + wn;
    t.enc16[((sum + w / 2) / w) as usize]
}

/// 線性預乘累加器 → sRGB 編碼的 BGRA8 預乘(顯示分塊的格式)。
pub(crate) fn to_bgra(out: &mut [u8], acc: &[u8]) {
    let enc = &tables().enc8;
    for (o, a) in out.chunks_exact_mut(4).zip(acc.chunks_exact(BPP)) {
        let v = load(a);
        let alpha = v[3];
        if alpha >= MAX {
            o.copy_from_slice(&[enc[v[2] as usize], enc[v[1] as usize], enc[v[0] as usize], 255]);
            continue;
        }
        let a8 = (alpha + 128) / 257;
        if a8 == 0 {
            o.copy_from_slice(&[0; 4]);
            continue;
        }
        let c = |i: usize| {
            let straight = ((v[i] * MAX + alpha / 2) / alpha).min(MAX);
            ((enc[straight as usize] as u32 * a8 + 127) / 255) as u8
        };
        o.copy_from_slice(&[c(2), c(1), c(0), a8 as u8]);
    }
}

/// 非預乘 RGBA8 像素的平均(缺的像素視為全透明,所以除數是 `count`);顏色依 alpha 加權,`linear_light` 時在線性值上平均。
pub(crate) fn average_straight<'a>(out: &mut [u8], pixels: impl Iterator<Item = &'a [u8]>, count: usize, light: Light) {
    let t = tabs(light);
    let linear_light = light.on();
    let (mut sum, mut alpha) = ([0u64; 3], 0u64);
    for p in pixels {
        let a = p[3] as u64;
        if a == 0 {
            continue;
        }
        alpha += a;
        for c in 0..3 {
            sum[c] += a * if linear_light { t.dec[p[c] as usize] as u64 } else { p[c] as u64 };
        }
    }
    if alpha == 0 {
        return;
    }
    for c in 0..3 {
        let v = (sum[c] + alpha / 2) / alpha;
        out[c] = if linear_light { t.enc8[v as usize] } else { v as u8 };
    }
    out[3] = ((alpha + count as u64 / 2) / count as u64) as u8;
}

/// mip 縮圖:`r0`、`r1` 兩列每 2×2 個 sRGB 預乘像素(通道順序不拘,alpha 在最後)在線性光下平均成 `dst` 的一個像素。
///
/// 依 GEGL 0.4 `gegl/buffer/gegl-algorithms.c` 的 `gegl_downscale_2x2_u8_rgba` / `_u8_nl_alpha`:顏色轉線性光平均,
/// alpha 直接平均。未對齊:GEGL 處理的是非預乘像素、顏色不依 alpha 加權(透明像素的隱藏色會混入);這裡的分塊是
/// 預乘的,依 alpha 加權。
pub(crate) fn downsample_row(dst: &mut [u8], r0: &[u8], r1: &[u8]) {
    let t = tables();
    for ((d, a), b) in dst.chunks_exact_mut(4).zip(r0.chunks_exact(8)).zip(r1.chunks_exact(8)) {
        let (a, b): ([u8; 8], [u8; 8]) = (a.try_into().expect("8"), b.try_into().expect("8"));
        let (top, bottom) = (u64::from_le_bytes(a), u64::from_le_bytes(b));
        // 單色區塊最常見。
        if top == bottom && top as u32 == (top >> 32) as u32 {
            d.copy_from_slice(&a[..4]);
        } else if top & bottom & 0xff00_0000_ff00_0000 == 0xff00_0000_ff00_0000 {
            for c in 0..3 {
                let sum = t.dec[a[c] as usize] as u32 + t.dec[a[c + 4] as usize] as u32
                    + t.dec[b[c] as usize] as u32 + t.dec[b[c + 4] as usize] as u32;
                d[c] = t.enc8[(sum >> 2) as usize];
            }
            d[3] = 255;
        } else {
            let px = |s: &[u8; 8], i: usize| -> [u8; 4] { [s[i], s[i + 1], s[i + 2], s[i + 3]] };
            d.copy_from_slice(&average_translucent(t, [px(&a, 0), px(&a, 4), px(&b, 0), px(&b, 4)]));
        }
    }
}

fn average_translucent(t: &Tables, p: [[u8; 4]; 4]) -> [u8; 4] {
    let total: u32 = p.iter().map(|p| p[3] as u32).sum();
    let a = (total + 2) / 4;
    if a == 0 {
        return [0; 4];
    }
    let c = |c: usize| {
        let sum: u32 = p
            .iter()
            .filter(|p| p[3] > 0)
            .map(|p| {
                let straight = ((p[c] as u32 * 255 + p[3] as u32 / 2) / p[3] as u32).min(255);
                t.dec[straight as usize] as u32 * p[3] as u32
            })
            .sum();
        ((t.enc8[((sum + total / 2) / total) as usize] as u32 * a + 127) / 255) as u8
    };
    [c(0), c(1), c(2), a as u8]
}

/// sRGB 8 位元 → 線性 0..=1 的對照表。迴圈外取一次。
pub(crate) fn decode_table(light: Light) -> [f32; 256] {
    std::array::from_fn(|i| tabs(light).dec[i] as f32 / MAX as f32)
}

/// 線性 0..=1 → sRGB 8 位元的對照表,索引用 [`index`]。迴圈外取一次。
pub(crate) fn encode_table(light: Light) -> &'static [u8] {
    &tabs(light).enc8
}

/// 兩個顏色依權重 `wo`、`wn`(alpha × 遮罩)在線性光下混合。
pub(crate) fn mix(light: Light, old: u8, new: u8, wo: u32, wn: u32) -> u8 {
    let t = tabs(light);
    let sum = t.dec[old as usize] as u64 * wo as u64 + t.dec[new as usize] as u64 * wn as u64;
    let w = (wo + wn) as u64;
    t.enc8[((sum + w / 2) / w) as usize]
}

/// `over_straight` 的 16 位元版。
pub(crate) fn over_straight16(light: Light, dst: u16, src: u16, a: f32, da: f32, oa: f32) -> u16 {
    let t = tabs(light);
    let lin = |v: u16| t.dec16[v as usize] as f32 / MAX as f32;
    t.enc16[index((lin(src) * a + lin(dst) * da * (1.0 - a)) / oa.max(1e-6))]
}

/// 筆刷印章用:非預乘的 `src`(覆蓋率 `a`)在線性光下疊到非預乘的 `dst`(alpha `da`)上,`oa` 是結果 alpha。
pub(crate) fn over_straight(light: Light, dst: u8, src: u8, a: f32, da: f32, oa: f32) -> u8 {
    let t = tabs(light);
    let lin = |v: u8| t.dec[v as usize] as f32 / MAX as f32;
    t.enc8[index((lin(src) * a + lin(dst) * da * (1.0 - a)) / oa.max(1e-6))]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 16 位元來源經過 16 位元線性累加器:sRGB 16 位元 → 線性 16 位元 → sRGB 16 位元不是無損的,
    /// 因為暗部的線性值解析度比編碼值低(線性 = 編碼 / 12.92)。最大誤差 6 碼(0.009%),不到 8 位元一階(257 碼)的 3%。
    /// 要無損得把累加器換成浮點;這個測試把現況鎖住,誤差變大時要知道。
    #[test]
    fn the_16_bit_round_trip_through_linear_light_is_within_six_codes() {
        let t = tables();
        let worst = (0..=MAX as usize).map(|i| (t.enc16[t.dec16[i] as usize] as i32 - i as i32).abs()).max().unwrap();
        assert_eq!(worst, 6);
    }

    fn acc_of(rgb: [u8; 3]) -> [u8; BPP] {
        let mut acc = [0; BPP];
        normal_row(Light::Srgb, &mut acc, &[rgb[0], rgb[1], rgb[2], 255], MAX);
        acc
    }

    fn shown(acc: &[u8]) -> [u8; 4] {
        let mut out = [0; 4];
        to_bgra(&mut out, acc);
        [out[2], out[1], out[0], out[3]]
    }

    #[test]
    fn every_opaque_value_survives_the_round_trip() {
        for v in 0..=255 {
            assert_eq!(shown(&acc_of([v, v, v])), [v, v, v, 255]);
        }
    }

    #[test]
    fn normal_composites_in_linear_light() {
        let mut acc = acc_of([235, 235, 235]);
        normal_row(Light::Srgb, &mut acc, &[26, 77, 230, 255], (0.35f32 * 65535.0 + 0.5) as u32);
        // Blending the encoded values would give [162, 180, 233].
        assert_eq!(shown(&acc), [195, 198, 233, 255]);
    }

    /// GIMP's mode table: Multiply blends in linear light, Screen in the perceptual space.
    #[test]
    fn blend_functions_use_gimps_spaces() {
        let over = |mode| {
            let mut acc = acc_of([128, 128, 128]);
            mode_row(Light::Srgb, &mut acc, &[128, 128, 128, 255], MAX, mode);
            shown(&acc)[0]
        };
        // lin(128) = 0.2159; squared = 0.0466 -> 61 (encoded values multiplied would give 64).
        assert_eq!(over(BlendMode::Multiply), 61);
        // screen(0.502, 0.502) = 0.752 -> 192.
        assert_eq!(over(BlendMode::Screen), 192);
    }

    #[test]
    fn non_normal_modes_clip_to_the_backdrop() {
        let mut acc = [0; BPP];
        mode_row(Light::Srgb, &mut acc, &[200, 100, 50, 255], MAX, BlendMode::Multiply);
        assert_eq!(shown(&acc), [0; 4], "nothing below: nothing to multiply");
        normal_row(Light::Srgb, &mut acc, &[255, 255, 255, 255], MAX.div_ceil(2));
        let alpha = shown(&acc)[3];
        mode_row(Light::Srgb, &mut acc, &[0, 0, 0, 255], MAX, BlendMode::Multiply);
        assert_eq!(shown(&acc), [0, 0, 0, alpha]);
    }

    #[test]
    fn downscaling_averages_colour_in_linear_light() {
        let (black, white, clear): ([u8; 4], [u8; 4], [u8; 4]) = ([0, 0, 0, 255], [255; 4], [0; 4]);
        let average4 = |p: [&[u8; 4]; 4]| {
            let mut out = [0; 4];
            downsample_row(&mut out, &[*p[0], *p[1]].concat(), &[*p[2], *p[3]].concat());
            out
        };
        assert_eq!(average4([&black, &white, &white, &black]), [188, 188, 188, 255]);
        // Transparent pixels only lower the alpha (premultiplied output).
        assert_eq!(average4([&white, &white, &clear, &clear]), [128, 128, 128, 128]);
    }

    #[test]
    fn a_translucent_result_keeps_its_colour() {
        let mut acc = [0; BPP];
        normal_row(Light::Srgb, &mut acc, &[200, 100, 50, 255], MAX.div_ceil(2));
        assert_eq!(shown(&acc), [100, 50, 25, 128]); // premultiplied sRGB
    }
}
