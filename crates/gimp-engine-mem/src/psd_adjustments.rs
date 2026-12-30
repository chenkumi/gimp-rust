// SPDX-License-Identifier: GPL-3.0-or-later
//! PSD 的調整圖層換成濾鏡。區塊格式依 Adobe 的檔案格式規格,參數對到引擎現有的 GIMP 濾鏡;兩邊公式不同的種類,
//! 結果只是接近。回 `None` 的情況(不支援的種類或選項)整個調整略過。
//!
//! `gimp-master` 也讀其中幾種(`psd-load.c` 的 `add_adjustment_layer`);這裡是獨立實作,沒有和它逐項對齊。

use gimp_engine::command::Value;
use gimp_engine::extension::Args;

/// 調整圖層的區塊名稱。亮度 / 對比只做舊版(`brit`);新版(`CgEd` 的 `useLegacy` 為否)的曲線沒有公開,不套。
pub const KEYS: [&[u8; 4]; 11] = [b"nvrt", b"post", b"thrs", b"levl", b"curv", b"expA", b"hue2", b"blnc", b"brit", b"mixr", b"grdm"];

fn word(data: &[u8], at: usize) -> Option<i64> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?) as i64)
}

fn signed(data: &[u8], at: usize) -> Option<f64> {
    Some(f64::from(i16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?)))
}

fn float(data: &[u8], at: usize) -> Option<f64> {
    Some(f64::from(f32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?)))
}

/// 曲線最多 64 個點(`gimp:curves`)。
const SAMPLES: usize = 64;

/// 一組色階(輸入下限、上限、輸出下限、上限、gamma×100)作用在 0..1 的值上。
fn level(&[low, high, out_low, out_high, gamma]: &[f64; 5], x: f64) -> f64 {
    let t = ((x * 255.0 - low) / (high - low).max(1.0)).clamp(0.0, 1.0).powf(100.0 / gamma.max(1.0));
    (out_low + t * (out_high - out_low)) / 255.0
}

/// sRGB 的編碼值與線性值互換。
fn decode(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn encode(v: f64) -> f64 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// 三個色版共用的單一函數,取樣成 Value 曲線。
fn curve(set: &mut impl FnMut(&str, Value), f: impl Fn(f64) -> f64) {
    set("value-n", Value::Int(SAMPLES as i64));
    for i in 0..SAMPLES {
        let x = i as f64 / (SAMPLES - 1) as f64;
        set(&format!("value-x{i}"), Value::Float(x));
        set(&format!("value-y{i}"), Value::Float(f(x).clamp(0.0, 1.0)));
        set(&format!("value-c{i}"), Value::Bool(true));
    }
}

/// 區塊轉成 `(程序, 參數)`。
pub fn filter(key: &[u8], data: &[u8]) -> Option<(&'static str, Args)> {
    let mut args = Args::default();
    let mut set = |name: &str, value: Value| {
        args.insert(name.to_owned(), value);
    };
    let procedure = match key {
        // Photoshop 在編碼值上反相;`gimp:invert` 在線性光,所以用色階把輸出倒過來。
        b"nvrt" => {
            set("low-output", Value::Float(255.0));
            set("high-output", Value::Float(0.0));
            "gimp:levels"
        }
        b"post" => {
            set("levels", Value::Int(word(data, 0)?));
            "gimp:posterize"
        }
        b"thrs" => {
            // Photoshop 依亮度分黑白(通道 5 = Luminance)。
            set("channel", Value::Int(5));
            set("low", Value::Float(word(data, 0)? as f64));
            "gimp:threshold"
        }
        b"levl" => {
            // 版本之後每個色版 5 個 u16:輸入下限、上限、輸出下限、上限、gamma×100。第 0 組是合成色版,接著紅、綠、藍。
            let record = |i: usize| -> Option<[f64; 5]> {
                let v: Vec<f64> = (0..5).map(|k| word(data, 2 + i * 10 + k * 2).map(|v| v as f64)).collect::<Option<_>>()?;
                v.try_into().ok()
            };
            let all = record(0)?;
            let identity = [0.0, 255.0, 0.0, 255.0, 100.0];
            let channels: [[f64; 5]; 3] = std::array::from_fn(|i| record(i + 1).unwrap_or(identity));
            if channels.iter().all(|c| *c == identity) {
                for (name, v) in [("low-input", all[0]), ("high-input", all[1]), ("low-output", all[2]), ("high-output", all[3])] {
                    set(name, Value::Float(v));
                }
                set("gamma", Value::Float(all[4] / 100.0));
                "gimp:levels"
            } else {
                // `gimp:levels` 沒有色版參數:各色版先套自己的、再套合成色版,取樣成折線曲線。
                for (channel, name) in channels.iter().zip(["red", "green", "blue"]) {
                    set(&format!("{name}-n"), Value::Int(SAMPLES as i64));
                    for i in 0..SAMPLES {
                        let x = i as f64 / (SAMPLES - 1) as f64;
                        set(&format!("{name}-x{i}"), Value::Float(x));
                        set(&format!("{name}-y{i}"), Value::Float(level(&all, level(channel, x))));
                        set(&format!("{name}-c{i}"), Value::Bool(true));
                    }
                }
                "gimp:curves"
            }
        }
        b"curv" => {
            // 是否為手繪表、版本、色版位元遮罩,接著每個色版:點數與 (輸出, 輸入)。
            if *data.first()? != 0 || word(data, 1)? != 1 {
                return None;
            }
            let bits = u32::from_be_bytes(data.get(3..7)?.try_into().ok()?);
            if bits >> 4 != 0 {
                return None;
            }
            let mut at = 7;
            for (channel, name) in ["value", "red", "green", "blue"].into_iter().enumerate() {
                if bits & 1 << channel == 0 {
                    continue;
                }
                let n = word(data, at)? as usize;
                at += 2;
                if !(2..=64).contains(&n) {
                    return None;
                }
                set(&format!("{name}-n"), Value::Int(n as i64));
                for i in 0..n {
                    set(&format!("{name}-y{i}"), Value::Float(word(data, at)? as f64 / 255.0));
                    set(&format!("{name}-x{i}"), Value::Float(word(data, at + 2)? as f64 / 255.0));
                    at += 4;
                }
            }
            "gimp:curves"
        }
        // 曝光:在線性光上乘 2^曝光、加位移,再套 gamma;GIMP 的黑色階算法不同,所以取樣成曲線。
        b"expA" => {
            let (gain, offset, gamma) = (float(data, 2)?.exp2(), float(data, 6)?, float(data, 10)?.max(0.01));
            curve(&mut set, |x| encode((decode(x) * gain + offset).max(0.0).powf(1.0 / gamma)));
            "gimp:curves"
        }
        // 舊版亮度 / 對比(沒有 `CgEd`):先加亮度,再以中灰為中心拉對比。
        b"brit" => {
            let (brightness, contrast) = (signed(data, 0)?, signed(data, 2)?.clamp(-100.0, 100.0));
            let k = if contrast >= 0.0 { 100.0 / (100.0 - contrast).max(1.0) } else { (100.0 + contrast) / 100.0 };
            curve(&mut set, |x| ((x * 255.0 + brightness - 127.5) * k + 127.5) / 255.0);
            "gimp:curves"
        }
        b"hue2" => {
            // 版本、上色開關、填充、上色的色相 / 飽和度 / 明度、主色的三個值;各色相範圍的調整不支援。
            if *data.get(2)? != 0 {
                set("hue", Value::Float((signed(data, 4)? + 360.0) % 360.0));
                set("saturation", Value::Float(signed(data, 6)?));
                set("lightness", Value::Float(signed(data, 8)?));
                "gimp:colorize"
            } else {
                for (name, at) in [("hue", 10), ("saturation", 12), ("lightness", 14)] {
                    set(name, Value::Float(signed(data, at)?));
                }
                "gimp:hue-saturation"
            }
        }
        b"blnc" => {
            for (r, range) in ["shadows", "midtones", "highlights"].into_iter().enumerate() {
                for (c, color) in ["cyan-red", "magenta-green", "yellow-blue"].into_iter().enumerate() {
                    set(&format!("{color}-{range}"), Value::Float(signed(data, (r * 3 + c) * 2)?));
                }
            }
            set("preserve-luminosity", Value::Bool(*data.get(18)? != 0));
            "gimp:color-balance"
        }
        // 版本、單色開關,接著每個輸出色版:紅、綠、藍、黑(CMYK 用)、常數,都是百分比。單色時第一組就是灰階。
        b"mixr" => {
            let mono = word(data, 2)? != 0;
            for (o, out) in ["r", "g", "b"].into_iter().enumerate() {
                let at = 4 + if mono { 0 } else { o * 10 };
                for (i, input) in ["r", "g", "b"].into_iter().enumerate() {
                    set(&format!("{out}{input}-gain"), Value::Float(signed(data, at + i * 2)? / 100.0));
                }
                set(&format!("{out}-offset"), Value::Float(signed(data, at + 8)? / 100.0));
            }
            "gimp:psd-channel-mixer"
        }
        b"grdm" => {
            set("colors", Value::List(gradient_colors(data)?));
            "gimp:gradient-map"
        }
        _ => return None,
    };
    Some((procedure, args))
}

/// `grdm`:版本、反向、遞色、(版本 3 起多一個方法代碼)、名稱(UTF-16)、色標。色標是位置(0..4096)、到下一段的中點(百分比)、
/// 色彩模式與四個 16 位元分量;只做 RGB。透明度色標不看。回傳沿漸層取樣的 256 個顏色。
fn gradient_colors(data: &[u8]) -> Option<Vec<Value>> {
    let long = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let reversed = *data.get(2)? != 0;
    let name_at = if word(data, 0)? >= 3 { 8 } else { 4 };
    let mut at = name_at + 4 + long(name_at)? as usize * 2;
    let count = word(data, at)? as usize;
    at += 2;
    let mut stops = Vec::new();
    for _ in 0..count {
        let (location, midpoint) = (long(at)? as f64 / 4096.0, long(at + 4)? as f64 / 100.0);
        if word(data, at + 8)? != 0 {
            return None;
        }
        let color: [f64; 3] = [word(data, at + 10)?, word(data, at + 12)?, word(data, at + 14)?].map(|v| v as f64 / 65535.0);
        stops.push((location, midpoint, color));
        at += 20;
    }
    let (first, last) = (stops.first()?.2, stops.last()?.2);
    let sample = |x: f64| -> [f64; 3] {
        if x <= stops[0].0 {
            return first;
        }
        for w in stops.windows(2) {
            let ((a, _, from), (b, midpoint, to)) = (w[0], w[1]);
            if x <= b {
                let t = (x - a) / (b - a).max(1e-9);
                // 中點移到 0.5。
                let m = midpoint.clamp(0.05, 0.95);
                let t = if t <= m { 0.5 * t / m } else { 0.5 + 0.5 * (t - m) / (1.0 - m) };
                return std::array::from_fn(|c| from[c] + (to[c] - from[c]) * t);
            }
        }
        last
    };
    Some(
        (0..256)
            .map(|i| {
                let x = i as f64 / 255.0;
                let [r, g, b] = sample(if reversed { 1.0 - x } else { x });
                Value::Color(gimp_engine::Rgba { r: r as f32, g: g as f32, b: b as f32, a: 1.0 })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_map_to_filter_parameters() {
        let words = |v: &[u16]| v.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
        let (name, args) = filter(b"nvrt", &[]).unwrap();
        assert_eq!((name, &args["low-output"]), ("gimp:levels", &Value::Float(255.0)));
        // 合成色版有調整、其他色版不動。
        let mut levels = words(&[2, 10, 200, 0, 255, 150]);
        levels.extend(words(&[0, 255, 0, 255, 100]).repeat(3));
        let (_, args) = filter(b"levl", &levels).unwrap();
        assert_eq!((&args["low-input"], &args["gamma"]), (&Value::Float(10.0), &Value::Float(1.5)));
        // 曲線的點是 (輸出, 輸入)。
        let mut curve = vec![0, 0, 1, 0, 0, 0, 2];
        curve.extend(words(&[2, 255, 0, 0, 255]));
        let (_, args) = filter(b"curv", &curve).unwrap();
        assert_eq!((&args["red-x0"], &args["red-y0"]), (&Value::Float(0.0), &Value::Float(1.0)));
        assert!(!args.contains_key("value-n"));
        // 上色:色相轉成 0..360。
        let colorize = [&[0, 2, 1, 0][..], &words(&[0xff8a, 45, 14, 0, 0, 0])].concat();
        let (name, args) = filter(b"hue2", &colorize).unwrap();
        assert_eq!((name, &args["hue"], &args["saturation"]), ("gimp:colorize", &Value::Float(242.0), &Value::Float(45.0)));
        // 色版混合器(單色):第一組套到三個輸出。
        let mixer = words(&[1, 1, 100, 0, 0, 0, 10]);
        let (name, args) = filter(b"mixr", &mixer).unwrap();
        assert_eq!((name, &args["br-gain"], &args["g-offset"]), ("gimp:psd-channel-mixer", &Value::Float(1.0), &Value::Float(0.1)));
        // 漸層對應:黑到白,反向。
        let mut map = vec![0, 1, 1, 0, 0, 0, 0, 0, 0, 2];
        for (location, v) in [(0u32, 0u16), (4096, 0xffff)] {
            map.extend(location.to_be_bytes());
            map.extend(50u32.to_be_bytes());
            map.extend(words(&[0, v, v, v, 0, 0]));
        }
        let (_, args) = filter(b"grdm", &map).unwrap();
        let Value::List(colors) = &args["colors"] else { panic!("colors") };
        assert_eq!((colors.len(), &colors[0]), (256, &Value::Color(gimp_engine::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 })));
        // 舊版亮度:整條曲線往上移。
        let (_, args) = filter(b"brit", &words(&[51, 0, 127, 0])).unwrap();
        assert_eq!((&args["value-y0"], &args["value-y63"]), (&Value::Float(0.2), &Value::Float(1.0)));
    }
}
