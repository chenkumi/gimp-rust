// SPDX-License-Identifier: GPL-3.0-or-later
//! PSD 的調整圖層換成濾鏡。`gimp-master` 不讀調整圖層,區塊格式依 Adobe 的檔案格式規格,參數對到引擎現有的 GIMP 濾鏡;
//! 兩邊公式不同的種類,結果只是接近。回 `None` 的情況(不支援的種類或選項)整個調整略過。

use gimp_engine::command::Value;
use gimp_engine::extension::Args;

/// 調整圖層的區塊名稱。亮度 / 對比(`brit`、`CgEd`)不在內:GIMP 的公式和 Photoshop 差很多,套了比不套更遠。
pub const KEYS: [&[u8; 4]; 8] = [b"nvrt", b"post", b"thrs", b"levl", b"curv", b"expA", b"hue2", b"blnc"];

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
        b"expA" => {
            // gamma 與位移沒有對應(GIMP 的黑色階和 Photoshop 的位移算法不同)。
            if (float(data, 10)? - 1.0).abs() > 1e-6 || float(data, 6)?.abs() > 1e-6 {
                return None;
            }
            set("exposure", Value::Float(float(data, 2)?));
            "gimp:exposure"
        }
        b"hue2" => {
            // 版本、上色開關、填充、上色的三個值、主色的色相 / 飽和度 / 明度;只支援主色。
            if *data.get(2)? != 0 {
                return None;
            }
            for (name, at) in [("hue", 10), ("saturation", 12), ("lightness", 14)] {
                set(name, Value::Float(signed(data, at)?));
            }
            "gimp:hue-saturation"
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
        _ => return None,
    };
    Some((procedure, args))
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
        assert!(filter(b"hue2", &[0, 2, 1, 0]).is_none(), "colorize is not supported");
    }
}
