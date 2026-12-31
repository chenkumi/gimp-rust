// SPDX-License-Identifier: GPL-3.0-or-later
//! 匯出選項 `editable-filters`:把濾鏡寫成 Photoshop 認得的可編輯資料。GIMP 沒有這項功能。
//!
//! 能寫的只有三類,一個圖層的整串濾鏡都對得上才寫,否則整層照舊烘入(`psd_export.rs`):
//! - 調整圖層(剪裁到圖層上,群組則放在群組內最上面);
//! - 圖層樣式(`lfx2` / `lfxs`);順序要照 Photoshop 固定的堆疊:調整 → 漸層覆蓋 → 顏色覆蓋 → 內光暈 → 內陰影 → 陰影;
//! - 智慧型濾鏡(整串都是,不能和前兩類混用)。
//!
//! 區塊格式依 Adobe 檔案格式規格與 ag-psd(MIT)的寫出端;`filterFX` 只有 ag-psd 有記載。
//! 兩邊公式不同的種類,Photoshop 重新計算的結果只是接近;引擎在線性光做的模糊、銳利化尤其如此。
//! **還沒有用 Photoshop 驗證過。**

use gimp_engine::command::Value;
use gimp_engine::{BlendMode, EffectInfo};

use crate::psd_descriptor::{self as descriptor, Desc};

/// 一個可寫成調整圖層的濾鏡。
pub(crate) struct Adjustment {
    pub name: &'static str,
    pub key: &'static [u8; 4],
    pub data: Vec<u8>,
    /// 新版亮度 / 對比的 `CgEd`,接在 `brit` 之後。
    pub settings: Option<Vec<u8>>,
}

fn arg<'a>(e: &'a EffectInfo, name: &str) -> Option<&'a Value> {
    e.args.iter().find(|a| a.0 == name).map(|a| &a.1)
}

fn num(e: &EffectInfo, name: &str, default: f64) -> f64 {
    match arg(e, name) {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        _ => default,
    }
}

fn flag(e: &EffectInfo, name: &str, default: bool) -> bool {
    match arg(e, name) {
        Some(Value::Bool(v)) => *v,
        _ => default,
    }
}

fn words(out: &mut Vec<u8>, values: impl IntoIterator<Item = f64>) {
    out.extend(values.into_iter().flat_map(|v| (v.round() as i32 as u16).to_be_bytes()));
}

/// 濾鏡換成調整圖層的區塊;參數對應是 `psd_adjustments.rs` 的反向。
pub(crate) fn adjustment(e: &EffectInfo) -> Option<Adjustment> {
    let (mut data, mut settings) = (Vec::new(), None);
    let (name, key): (&'static str, &'static [u8; 4]) = match e.procedure.as_str() {
        // 可編輯匯出只收非線性整數影像,這時反相就是 255 − v。
        "gimp:invert" => ("Invert", b"nvrt"),
        "gimp:posterize" => {
            let levels = num(e, "levels", 3.0);
            if !(2.0..=255.0).contains(&levels) {
                return None;
            }
            words(&mut data, [levels, 0.0]);
            ("Posterize", b"post")
        }
        "gimp:threshold" => {
            // Photoshop 依亮度分黑白,所以只有 Luminance(5)且上限 255 對得上。
            let low = num(e, "low", 127.0).round();
            if num(e, "channel", 0.0) != 5.0 || num(e, "high", 255.0) < 255.0 || !(1.0..=255.0).contains(&low) {
                return None;
            }
            words(&mut data, [low, 0.0]);
            ("Threshold", b"thrs")
        }
        "gimp:levels" => {
            let (low, high) = (num(e, "low-input", 0.0).round(), num(e, "high-input", 255.0).round());
            let (out_low, out_high) = (num(e, "low-output", 0.0).round(), num(e, "high-output", 255.0).round());
            let gamma = num(e, "gamma", 1.0);
            let byte = |v: f64| (0.0..=255.0).contains(&v);
            if !(0.0..=253.0).contains(&low) || !(2.0..=255.0).contains(&high) || high < low + 2.0 || !byte(out_low) || !byte(out_high) || !(0.1..=9.99).contains(&gamma) {
                return None;
            }
            // 輸入不動、輸出倒過來就是反相。
            if (low, high, out_low, out_high, gamma) == (0.0, 255.0, 255.0, 0.0, 1.0) {
                ("Invert", b"nvrt")
            } else {
                words(&mut data, [2.0]);
                words(&mut data, [low, high, out_low, out_high, gamma * 100.0]);
                for _ in 0..28 {
                    words(&mut data, [0.0, 255.0, 0.0, 255.0, 100.0]);
                }
                ("Levels", b"levl")
            }
        }
        "gimp:curves" => {
            data = curves(e)?;
            ("Curves", b"curv")
        }
        "gimp:psd-brightness-contrast" => {
            let (brightness, contrast) = (num(e, "brightness", 0.0).round(), num(e, "contrast", 0.0).round());
            let legacy = flag(e, "legacy", true);
            let limit = if legacy { 100.0 } else { 150.0 };
            if brightness.abs() > limit || contrast.abs() > 100.0 {
                return None;
            }
            if legacy {
                words(&mut data, [brightness, contrast, 127.0, 0.0]);
            } else {
                // 新版的數值在 `CgEd`,`brit` 歸零。
                words(&mut data, [0.0, 0.0, 127.0, 0.0]);
                let long = |v: f64| Desc::Long(v as i32);
                let items = [("Vrsn", Desc::Long(1)), ("Brgh", long(brightness)), ("Cntr", long(contrast)), ("means", Desc::Long(127)), ("Lab ", Desc::Bool(false)), ("useLegacy", Desc::Bool(false)), ("Auto", Desc::Bool(false))];
                settings = Some(descriptor::block(&[], "null", &items));
            }
            ("Brightness/Contrast", b"brit")
        }
        "gimp:psd-exposure" => {
            words(&mut data, [1.0]);
            for (name, default) in [("exposure", 0.0), ("offset", 0.0), ("gamma", 1.0)] {
                data.extend((num(e, name, default) as f32).to_be_bytes());
            }
            words(&mut data, [0.0]);
            ("Exposure", b"expA")
        }
        "gimp:exposure" => {
            // 黑色階的算法兩邊不同。
            let exposure = num(e, "exposure", 0.0);
            if num(e, "black-level", 0.0) != 0.0 || !(-20.0..=20.0).contains(&exposure) {
                return None;
            }
            words(&mut data, [1.0]);
            for v in [exposure as f32, 0.0, 1.0] {
                data.extend(v.to_be_bytes());
            }
            words(&mut data, [0.0]);
            ("Exposure", b"expA")
        }
        "gimp:hue-saturation" | "gimp:colorize" => {
            let colorize = e.procedure == "gimp:colorize";
            let (hue, saturation, lightness) = if colorize {
                let hue = num(e, "hue", 180.0);
                (if hue > 180.0 { hue - 360.0 } else { hue }, num(e, "saturation", 50.0), num(e, "lightness", 0.0))
            } else {
                (num(e, "hue", 0.0), num(e, "saturation", 0.0), num(e, "lightness", 0.0))
            };
            words(&mut data, [2.0]);
            data.extend([colorize as u8, 0]);
            words(&mut data, if colorize { [hue, saturation, lightness] } else { [0.0, 25.0, 0.0] });
            words(&mut data, if colorize { [0.0; 3] } else { [hue, saturation, lightness] });
            // 六個色相範圍(界線用 Photoshop 的預設值)。Photoshop 沒有 GIMP 的重疊,有分色域調整又開重疊的寫不出來。
            let ranges: [[f64; 3]; 6] = std::array::from_fn(|k| if colorize { [0.0; 3] } else { ["hue", "saturation", "lightness"].map(|n| num(e, &format!("{n}-{}", k + 1), 0.0).round()) });
            if ranges.iter().any(|r| *r != [0.0; 3]) && num(e, "overlap", 0.0) != 0.0 {
                return None;
            }
            for (k, values) in ranges.into_iter().enumerate() {
                words(&mut data, [315.0, 345.0, 15.0, 45.0].map(|v| (v + 60.0 * k as f64) % 360.0));
                words(&mut data, values);
            }
            ("Hue/Saturation", b"hue2")
        }
        "gimp:color-balance" => {
            for range in ["shadows", "midtones", "highlights"] {
                words(&mut data, ["cyan-red", "magenta-green", "yellow-blue"].map(|c| num(e, &format!("{c}-{range}"), 0.0)));
            }
            data.extend([flag(e, "preserve-luminosity", true) as u8, 0]);
            ("Color Balance", b"blnc")
        }
        "gimp:psd-channel-mixer" => {
            words(&mut data, [1.0, 0.0]);
            for (o, out) in ["r", "g", "b"].into_iter().enumerate() {
                let gain = |i: usize| num(e, &format!("{out}{}-gain", ["r", "g", "b"][i]), if o == i { 1.0 } else { 0.0 }) * 100.0;
                let values = [gain(0), gain(1), gain(2), 0.0, num(e, &format!("{out}-offset"), 0.0) * 100.0];
                if values.iter().any(|v| !(-200.0..=200.0).contains(v)) {
                    return None;
                }
                words(&mut data, values);
            }
            // 第四組是單色時的灰階輸出,這裡不用。
            words(&mut data, [0.0; 5]);
            ("Channel Mixer", b"mixr")
        }
        "gimp:psd-black-white" => {
            let mut items: Vec<(&'static str, Desc)> = [("Rd  ", "reds", 40.0), ("Yllw", "yellows", 60.0), ("Grn ", "greens", 40.0), ("Cyn ", "cyans", 60.0), ("Bl  ", "blues", 20.0), ("Mgnt", "magentas", 80.0)]
                .map(|(key, name, default)| (key, Desc::Long(num(e, name, default).round() as i32)))
                .into();
            let color = [("Rd  ", "tint-red", 225.0), ("Grn ", "tint-green", 211.0), ("Bl  ", "tint-blue", 179.0)].map(|(key, name, default)| (key, Desc::Double(num(e, name, default))));
            items.extend([("useTint", Desc::Bool(flag(e, "tint", false))), ("tintColor", Desc::Obj("RGBC", color.into())), ("bwPresetKind", Desc::Long(1))]);
            data = descriptor::block(&[], "null", &items);
            ("Black & White", b"blwh")
        }
        "gimp:psd-color-lookup" => {
            let Some(Value::String(hex)) = arg(e, "block") else { return None };
            data = crate::psd_lut::from_hex(hex).filter(|d| !d.is_empty())?;
            ("Color Lookup", b"clrL")
        }
        _ => return None,
    };
    Some(Adjustment { name, key, data, settings })
}

/// `curv`:只有控制點形式,所以只收平滑曲線(或恆等),每個色版 2 到 16 點。
fn curves(e: &EffectInfo) -> Option<Vec<u8>> {
    let mut channels = Vec::new();
    for (index, name) in ["value", "red", "green", "blue", "alpha"].into_iter().enumerate() {
        let Some(Value::Int(n)) = arg(e, &format!("{name}-n")) else { continue };
        let n = usize::try_from(*n).ok()?;
        let points: Vec<(f64, f64)> = (0..n).map(|i| (num(e, &format!("{name}-x{i}"), 0.0), num(e, &format!("{name}-y{i}"), 0.0))).collect();
        let identity = points.iter().all(|p| (p.0 - p.1).abs() < 1e-6) && points.first()?.0 <= 0.0 && points.last()?.0 >= 1.0;
        if identity {
            continue;
        }
        let corner = (0..n).any(|i| flag(e, &format!("{name}-c{i}"), false));
        let increasing = points.windows(2).all(|w| (w[0].0 * 255.0).round() < (w[1].0 * 255.0).round());
        // Alpha 曲線寫不進去。
        if name == "alpha" || corner || !(2..=16).contains(&n) || !increasing {
            return None;
        }
        channels.push((index, points));
    }
    let bits = channels.iter().fold(0u32, |bits, c| bits | 1 << c.0);
    let body = |out: &mut Vec<u8>, points: &[(f64, f64)]| {
        words(out, [points.len() as f64]);
        // 每個點是 (輸出, 輸入)。
        words(out, points.iter().flat_map(|p| [(p.1.clamp(0.0, 1.0) * 255.0), (p.0.clamp(0.0, 1.0) * 255.0)]));
    };
    let mut out = vec![0, 0, 1];
    out.extend(bits.to_be_bytes());
    channels.iter().for_each(|c| body(&mut out, &c.1));
    // 延伸段(版本 4):同樣的內容,每個色版前面標編號。
    out.extend_from_slice(b"Crv ");
    words(&mut out, [4.0]);
    out.extend((channels.len() as u32).to_be_bytes());
    for (index, points) in &channels {
        words(&mut out, [*index as f64]);
        body(&mut out, points);
    }
    Some(out)
}

// ───────────── 圖層樣式 ─────────────

/// 效果的混合模式在樣式與智慧型濾鏡裡的代碼。
fn mode_code(mode: BlendMode) -> Option<&'static str> {
    use BlendMode as M;
    Some(match mode {
        M::Normal => "Nrml",
        M::Dissolve => "Dslv",
        M::Multiply => "Mltp",
        M::Screen => "Scrn",
        M::Overlay => "Ovrl",
        M::SoftLight => "SftL",
        M::HardLight => "HrdL",
        M::Darken => "Drkn",
        M::Lighten => "Lghn",
        M::Difference => "Dfrn",
        M::LchHue => "H   ",
        M::LchChroma => "Strt",
        M::LchColor => "Clr ",
        M::LchLightness => "Lmns",
        M::Exclusion => "Xclu",
        M::Dodge => "CDdg",
        M::Burn => "CBrn",
        M::LinearBurn => "linearBurn",
        M::Addition => "linearDodge",
        M::VividLight => "vividLight",
        M::LinearLight => "linearLight",
        M::PinLight => "pinLight",
        M::HardMix => "hardMix",
        M::Subtract => "blendSubtraction",
        M::Divide => "blendDivide",
        _ => return None,
    })
}

fn rgb(r: f64, g: f64, b: f64) -> Desc {
    Desc::Obj("RGBC", vec![("Rd  ", Desc::Double(r * 255.0)), ("Grn ", Desc::Double(g * 255.0)), ("Bl  ", Desc::Double(b * 255.0))])
}

fn percent(v: f64) -> Desc {
    Desc::Unit("#Prc", v * 100.0)
}

fn pixels(v: f64) -> Desc {
    Desc::Unit("#Pxl", v)
}

fn color_arg(e: &EffectInfo, name: &str) -> (Desc, f64) {
    match arg(e, name) {
        Some(Value::Color(c)) => (rgb(c.r.into(), c.g.into(), c.b.into()), c.a.into()),
        _ => (rgb(0.0, 0.0, 0.0), 1.0),
    }
}

/// 直線的輪廓曲線。
fn linear_contour() -> Desc {
    let point = |v: f64| Desc::Obj("CrPt", vec![("Hrzn", Desc::Double(v)), ("Vrtc", Desc::Double(v))]);
    Desc::Obj("ShpC", vec![("Nm  ", Desc::Text("Linear".into())), ("Crv ", Desc::List(vec![point(0.0), point(255.0)]))])
}

/// `gimp:gradient-overlay` 的色標(`位置 值… 中點;…`)換成 descriptor 的清單。中點記在右邊的色標上。
fn stops(text: &str, width: usize, make: impl Fn(&[f64]) -> Vec<(&'static str, Desc)>, class: &'static str) -> Option<Vec<Desc>> {
    let mut mid = 0.5;
    text.split(';')
        .filter(|s| !s.trim().is_empty())
        .map(|stop| {
            let v: Vec<f64> = stop.split_whitespace().map(str::parse).collect::<std::result::Result<_, _>>().ok()?;
            if v.len() != width + 2 {
                return None;
            }
            let mut items = make(&v[1..=width]);
            items.push(("Lctn", Desc::Long((v[0] * 4096.0).round() as i32)));
            items.push(("Mdpn", Desc::Long((mid * 100.0_f64).round() as i32)));
            mid = v[width + 1];
            Some(Desc::Obj(class, items))
        })
        .collect()
}

fn gradient(e: &EffectInfo, opacity: f64, mode: &'static str) -> Option<Desc> {
    let text = |name: &str, default: &'static str| match arg(e, name) {
        Some(Value::String(s)) => s.clone(),
        _ => default.to_owned(),
    };
    let colors = stops(&text("colors", "0 0 0 0 0.5;1 1 1 1 0.5"), 3, |v| vec![("Clr ", rgb(v[0], v[1], v[2])), ("Type", Desc::Enum("Clry", "UsrS"))], "Clrt")?;
    let mut alphas = text("alphas", "");
    if alphas.trim().is_empty() {
        alphas = "0 1 0.5;1 1 0.5".to_owned();
    }
    let alphas = stops(&alphas, 1, |v| vec![("Opct", percent(v[0]))], "TrnS")?;
    if colors.len() < 2 || alphas.len() < 2 {
        return None;
    }
    let shape = ["Lnr ", "Rdl ", "Angl", "Rflc", "Dmnd"].get(num(e, "type", 0.0) as usize)?;
    let grad = Desc::Named("Gradient", "Grdn", vec![("Nm  ", Desc::Text("Custom".into())), ("GrdF", Desc::Enum("GrdF", "CstS")), ("Intr", Desc::Double(0.0)), ("Clrs", Desc::List(colors)), ("Trns", Desc::List(alphas))]);
    Some(Desc::Obj("GrFl", vec![
        ("enab", Desc::Bool(e.enabled)),
        ("Md  ", Desc::Enum("BlnM", mode)),
        ("Opct", percent(opacity)),
        ("Grad", grad),
        ("Angl", Desc::Unit("#Ang", num(e, "angle", 90.0))),
        ("Type", Desc::Enum("GrdT", shape)),
        ("Rvrs", Desc::Bool(flag(e, "reverse", false))),
        ("Dthr", Desc::Bool(false)),
        ("Algn", Desc::Bool(true)),
        ("Scl ", Desc::Unit("#Prc", num(e, "scale", 100.0))),
        ("Ofst", Desc::Obj("Pnt ", vec![("Hrzn", Desc::Unit("#Prc", num(e, "offset-x", 0.0))), ("Vrtc", Desc::Unit("#Prc", num(e, "offset-y", 0.0)))])),
    ]))
}

/// 濾鏡換成一個圖層樣式:`(堆疊順位, 鍵, 內容)`。順位小的先套。帶遮罩的濾鏡寫不進樣式。
pub(crate) fn style(e: &EffectInfo) -> Option<(u8, &'static str, Desc)> {
    if e.mask.is_some() {
        return None;
    }
    let opacity = f64::from(e.opacity);
    let normal = matches!(e.mode, None | Some(BlendMode::Normal));
    Some(match e.procedure.as_str() {
        "gimp:color-overlay" => {
            let (color, alpha) = color_arg(e, "value");
            let mode = e.mode.map_or(Some("Nrml"), mode_code)?;
            // Replace 時半透明的顏色會讓圖層變透明,樣式做不到。
            if e.mode.is_none() && alpha < 1.0 {
                return None;
            }
            (2, "SoFi", Desc::Obj("SoFi", vec![("enab", Desc::Bool(e.enabled)), ("Md  ", Desc::Enum("BlnM", mode)), ("Opct", percent(opacity * alpha)), ("Clr ", color)]))
        }
        "gimp:gradient-overlay" => (1, "GrFl", gradient(e, opacity, e.mode.map_or(Some("Nrml"), mode_code)?)?),
        // 漸層填色的陰影(匯入外框時用的)沒有對應。
        "gimp:drop-shadow" if normal && arg(e, "colors").is_none() && num(e, "grow-shape", 1.0) == 1.0 => {
            let (color, alpha) = color_arg(e, "color");
            let (x, y) = (num(e, "x", 20.0), num(e, "y", 20.0));
            let (grow, radius) = (num(e, "grow-radius", 0.0), num(e, "radius", 10.0));
            if grow < 0.0 {
                return None;
            }
            // 讀取端:模糊 = 大小 × 0.4 × (1 − 擴張),實心外擴 = 大小 × 擴張。
            let size = radius / 0.4 + grow;
            let spread = if size > 0.0 { grow / size } else { 0.0 };
            // 角度是光源方向(逆時針,影像的 y 向下)。
            let angle = if x == 0.0 && y == 0.0 { 90.0 } else { y.atan2(-x).to_degrees() };
            (5, "DrSh", Desc::Obj("DrSh", vec![
                ("enab", Desc::Bool(e.enabled)),
                ("Md  ", Desc::Enum("BlnM", "Nrml")),
                ("Clr ", color),
                ("Opct", percent(num(e, "opacity", 0.5) * opacity * alpha)),
                ("uglg", Desc::Bool(false)),
                ("lagl", Desc::Unit("#Ang", angle)),
                ("Dstn", pixels(x.hypot(y))),
                ("Ckmt", pixels(spread * 100.0)),
                ("blur", pixels(size)),
                ("Nose", percent(0.0)),
                ("AntA", Desc::Bool(false)),
                ("TrnS", linear_contour()),
                ("layerConceals", Desc::Bool(true)),
            ]))
        }
        "gimp:inner-glow" if num(e, "grow-shape", 1.0) == 1.0 && num(e, "cover", 60.0) == 60.0 => {
            let (color, alpha) = color_arg(e, "value");
            let mode = mode_code(e.mode?)?;
            let (x, y) = (num(e, "x", 0.0), num(e, "y", 0.0));
            let (grow, radius) = (num(e, "grow-radius", 4.0), num(e, "radius", 7.5));
            let strength = num(e, "opacity", 1.2) * opacity * alpha;
            // Photoshop 的不透明度上限是 100%。
            if strength > 1.0 || radius <= 0.0 {
                return None;
            }
            let size = radius / 0.4;
            let mut items = vec![("enab", Desc::Bool(e.enabled)), ("Md  ", Desc::Enum("BlnM", mode)), ("Clr ", color), ("Opct", percent(strength)), ("blur", pixels(size)), ("Nose", percent(0.0)), ("AntA", Desc::Bool(false)), ("TrnS", linear_contour())];
            if x == 0.0 && y == 0.0 {
                if grow > radius.max(1.0) {
                    return None;
                }
                let choke = if grow <= 1.0 { 0.0 } else { grow / radius * 100.0 };
                items.extend([("GlwT", Desc::Enum("BETE", "SfBL")), ("Ckmt", pixels(choke)), ("ShdN", percent(0.0)), ("glwS", Desc::Enum("IGSr", "SrcE")), ("Inpr", percent(0.5))]);
                (3, "IrGl", Desc::Obj("IrGl", items))
            } else {
                // 讀取端把內陰影的收縮固定讀成 1 像素。
                if grow != 1.0 {
                    return None;
                }
                items.extend([("uglg", Desc::Bool(false)), ("lagl", Desc::Unit("#Ang", y.atan2(-x).to_degrees())), ("Dstn", pixels(x.hypot(y))), ("Ckmt", pixels(0.0))]);
                (4, "IrSh", Desc::Obj("IrSh", items))
            }
        }
        _ => return None,
    })
}

/// `lfx2` / `lfxs` 的內容。成員照 Photoshop 寫檔的順序(陰影在前),讀取端由後往前套。
pub(crate) fn styles_block(mut styles: Vec<(u8, &'static str, Desc)>) -> Vec<u8> {
    styles.sort_by_key(|s| std::cmp::Reverse(s.0));
    let mut items = vec![("Scl ", Desc::Unit("#Prc", 100.0)), ("masterFXSwitch", Desc::Bool(true))];
    // 順序:DrSh、IrSh、IrGl、SoFi、GrFl。
    items.extend(styles.into_iter().map(|s| (s.1, s.2)));
    descriptor::block(&0u32.to_be_bytes(), "null", &items)
}

// ───────────── 智慧型濾鏡 ─────────────

/// 濾鏡換成 `filterFXList` 的一項。帶遮罩的濾鏡不收(一個圖層的智慧型濾鏡共用一個遮罩)。
pub(crate) fn smart_filter(e: &EffectInfo) -> Option<Desc> {
    if e.mask.is_some() {
        return None;
    }
    let mode = e.mode.map_or(Some("Nrml"), mode_code)?;
    let (name, label, class, id, params): (&str, &str, &str, i32, Vec<(&str, Desc)>) = match e.procedure.as_str() {
        "gimp:gaussian-blur" => ("Gaussian Blur...", "Gaussian Blur", "GsnB", 1198747202, vec![("Rds ", pixels(box_sigma(num(e, "radius", 5.0))))]),
        "gimp:gaussian-blur-fir" => {
            let (x, y) = (num(e, "std-dev-x", 1.5), num(e, "std-dev-y", 1.5));
            if x != y {
                return None;
            }
            ("Gaussian Blur...", "Gaussian Blur", "GsnB", 1198747202, vec![("Rds ", pixels(x))])
        }
        "gimp:motion-blur-linear" => {
            // 引擎的角度是順時針(y 向下),Photoshop 是逆時針;線對稱,收到 -90..=90。
            let mut angle = -num(e, "angle", 0.0);
            angle -= (angle / 180.0).round() * 180.0;
            ("Motion Blur...", "Motion Blur", "MtnB", 1299476034, vec![("Angl", Desc::Long(angle.round() as i32)), ("Dstn", pixels(num(e, "length", 10.0).round().max(1.0)))])
        }
        "gimp:unsharp-mask" => ("Unsharp Mask...", "Unsharp Mask", "UnsM", 1433301837, vec![("Amnt", percent(num(e, "scale", 0.5))), ("Rds ", pixels(num(e, "std-dev", 3.0))), ("Thsh", Desc::Long((num(e, "threshold", 0.0) * 255.0).round() as i32))]),
        "gimp:high-pass" if num(e, "contrast", 1.0) == 1.0 => ("High Pass...", "High Pass", "HghP", 1214736464, vec![("Rds ", pixels(num(e, "std-dev", 4.0)))]),
        _ => return None,
    };
    Some(Desc::Obj("filterFX", vec![
        ("Nm  ", Desc::Text(name.into())),
        ("blendOptions", Desc::Obj("blendOptions", vec![("Opct", percent(e.opacity.into())), ("Md  ", Desc::Enum("BlnM", mode))])),
        ("enab", Desc::Bool(e.enabled)),
        ("hasoptions", Desc::Bool(true)),
        ("FrgC", rgb(0.0, 0.0, 0.0)),
        ("BckC", rgb(1.0, 1.0, 1.0)),
        ("Fltr", Desc::Named(label, class, params)),
        ("filterID", Desc::Long(id)),
    ]))
}

/// `gimp:gaussian-blur` 是三次方框模糊,換成等效的高斯標準差(和 `xcf_filters.rs` 相同)。
fn box_sigma(radius: f64) -> f64 {
    let r = if radius > 0.0 { (radius / 3.0).round().max(1.0) } else { 0.0 };
    (r * (r + 1.0)).sqrt()
}

/// 智慧型物件的 `PlLd` 與 `SoLd`。`id` 是內嵌檔案的 GUID,`corners` 是內容四角在畫布上的位置(左上起順時針),
/// `size` 是內容的原始大小。
pub(crate) fn placed_blocks(id: &str, corners: [f64; 8], size: gimp_engine::Size, filters: Vec<Desc>) -> [(&'static [u8; 4], Vec<u8>); 2] {
    let (w, h) = (f64::from(size.w), f64::from(size.h));
    let transform = || Desc::List(corners.iter().map(|&v| Desc::Double(v)).collect());
    let warp = || {
        vec![
            ("warpStyle", Desc::Enum("warpStyle", "warpNone")),
            ("warpValue", Desc::Double(0.0)),
            ("warpPerspective", Desc::Double(0.0)),
            ("warpPerspectiveOther", Desc::Double(0.0)),
            ("warpRotate", Desc::Enum("Ornt", "Hrzn")),
            ("bounds", Desc::Obj("classFloatRect", vec![("Top ", Desc::Double(0.0)), ("Left", Desc::Double(0.0)), ("Btom", Desc::Double(h)), ("Rght", Desc::Double(w))])),
            ("uOrder", Desc::Long(4)),
            ("vOrder", Desc::Long(4)),
        ]
    };
    let mut placed = b"plcL".to_vec();
    placed.extend(3u32.to_be_bytes());
    placed.push(id.len() as u8);
    placed.extend_from_slice(id.as_bytes());
    // 頁碼、總頁數、反鋸齒方式、種類(2 = 點陣)。
    for v in [1u32, 1, 16, 2] {
        placed.extend(v.to_be_bytes());
    }
    placed.extend(corners.iter().flat_map(|v| v.to_be_bytes()));
    placed.extend(0u32.to_be_bytes());
    let placed = descriptor::block(&placed, "warp", &warp());

    let fraction = || Desc::Obj("null", vec![("numerator", Desc::Long(0)), ("denominator", Desc::Long(600))]);
    let mut prefix = b"soLD".to_vec();
    prefix.extend(4u32.to_be_bytes());
    let smart = descriptor::block(&prefix, "null", &[
        ("Idnt", Desc::Text(id.to_owned())),
        ("placed", Desc::Text(id.to_owned())),
        ("PgNm", Desc::Long(1)),
        ("totalPages", Desc::Long(1)),
        ("Crop", Desc::Long(1)),
        ("frameStep", fraction()),
        ("duration", fraction()),
        ("frameCount", Desc::Long(1)),
        ("Annt", Desc::Long(16)),
        ("Type", Desc::Long(2)),
        ("Trnf", transform()),
        ("nonAffineTransform", transform()),
        ("warp", Desc::Obj("warp", warp())),
        ("Sz  ", Desc::Obj("Pnt ", vec![("Wdth", Desc::Double(w)), ("Hght", Desc::Double(h))])),
        ("Rslt", Desc::Unit("#Rsl", 72.0)),
        ("filterFX", Desc::Obj("filterFXStyle", vec![
            ("enab", Desc::Bool(true)),
            ("validAtPosition", Desc::Bool(true)),
            ("filterMaskEnable", Desc::Bool(false)),
            ("filterMaskLinked", Desc::Bool(false)),
            ("filterMaskExtendWithWhite", Desc::Bool(true)),
            ("filterFXList", Desc::List(filters)),
        ])),
        ("comp", Desc::Long(-1)),
        ("compInfo", Desc::Obj("null", vec![("compID", Desc::Long(-1)), ("originalCompID", Desc::Long(-1))])),
    ]);
    [(b"PlLd", placed), (b"SoLd", smart)]
}

/// `lnk2` 的一筆內嵌檔案(`liFD` 版本 7):8 位元組長度、內容,補到 4 的倍數。
pub(crate) fn linked_file(out: &mut Vec<u8>, id: &str, name: &str, file: &[u8]) {
    let mut body = b"liFD".to_vec();
    body.extend(7u32.to_be_bytes());
    body.push(id.len() as u8);
    body.extend_from_slice(id.as_bytes());
    descriptor::unicode(&mut body, name);
    let kind: &[u8; 4] = match name.rsplit('.').next().map(str::to_ascii_lowercase).as_deref() {
        Some("png") => b"png ",
        Some("jpg" | "jpeg") => b"JPEG",
        Some("tif" | "tiff") => b"TIFF",
        Some("psb") => b"8BPB",
        _ => b"8BPS",
    };
    body.extend_from_slice(kind);
    body.extend_from_slice(b"8BIM");
    body.extend((file.len() as u64).to_be_bytes());
    // 沒有開檔參數。
    body.push(0);
    body.extend_from_slice(file);
    // 子文件 ID(空字串)、修改時間、鎖定狀態。
    descriptor::unicode(&mut body, "");
    body.extend(0f64.to_be_bytes());
    body.push(0);
    out.extend((body.len() as u64).to_be_bytes());
    out.extend_from_slice(&body);
    out.resize(out.len().next_multiple_of(4), 0);
}
