//! PSD 智慧型物件的讀取:圖層的 `SoLd`、全域的 `lnk2`(內嵌檔案)與 `FEid`(濾鏡遮罩),以及 `filterFX` → 效果堆疊
//! (`psd_editable.rs` 寫出的反向)。重現不了的情況(扭曲、不認得的濾鏡、不是全白的濾鏡遮罩、外部檔案)回傳 `None`,
//! 圖層照原本的點陣讀。GIMP 不讀這些。

use std::collections::HashMap;

use gimp_engine::extension::{Args, LoadedEffect};
use gimp_engine::{BlendMode, Size, Value};

use crate::psd_layerdata::{effect_mode, parse_placed, Data};
use crate::smart::{quad_matrix, Pending};

/// `lnk2` / `lnkD` / `lnk3`:內嵌檔案(`liFD`),依 GUID 查 `(檔名, 內容)`。
pub(crate) fn linked_files<'a>(mut data: &'a [u8], out: &mut HashMap<String, (String, &'a [u8])>) {
    fn entry(body: &[u8]) -> Option<(String, String, &[u8])> {
        let mut t = Take(body);
        if t.bytes(4)? != b"liFD" {
            return None;
        }
        let version = t.u32()?;
        let n = t.u8()? as usize;
        let id = String::from_utf8_lossy(t.bytes(n)?).into_owned();
        let name = t.unicode()?;
        t.bytes(8)?;
        let len = usize::try_from(t.u64()?).ok()?;
        if t.u8()? != 0 {
            // 開檔參數:descriptor 版本與 descriptor。
            t.bytes(4)?;
            t.0 = crate::psd_layerdata::skip_descriptor(t.0)?;
        }
        (version >= 1).then_some(())?;
        Some((id, name, t.bytes(len)?))
    }
    while let Some(len) = data.get(..8).and_then(|b| b.try_into().ok()).map(u64::from_be_bytes) {
        let Some(body) = usize::try_from(len).ok().and_then(|n| data.get(8..n.checked_add(8)?)) else { break };
        if let Some((id, name, file)) = entry(body) {
            out.insert(id, (name, file));
        }
        data = data.get((8 + body.len()).next_multiple_of(4)..).unwrap_or_default();
    }
}

struct Take<'a>(&'a [u8]);

impl<'a> Take<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = tail;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.bytes(2)?.try_into().ok().map(u16::from_be_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)?.try_into().ok().map(u32::from_be_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)?.try_into().ok().map(u64::from_be_bytes)
    }
    fn unicode(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        let units: Vec<u16> = self.bytes(n.checked_mul(2)?)?.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect();
        Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned())
    }
}

/// `FEid` / `FXid`:濾鏡遮罩依 `placed` GUID,記下它是不是全白(全白等於沒有遮罩)。
/// `decode(壓縮方式, 資料, 寬, 高)` 解一個 8 位元平面。
pub(crate) fn filter_masks(data: &[u8], white: &mut HashMap<String, bool>, decode: &dyn Fn(u16, &[u8], usize, usize) -> Option<Vec<u8>>) {
    let mut t = Take(data);
    if !matches!(t.u32(), Some(1..=3)) {
        return;
    }
    while t.0.len() > 8 {
        let Some(body) = t.u64().and_then(|n| t.bytes(usize::try_from(n).ok()?).map(|b| (n, b))) else { return };
        let mask = |body: &[u8]| -> Option<(String, bool)> {
            let mut t = Take(body);
            let n = t.u8()? as usize;
            let id = String::from_utf8_lossy(t.bytes(n)?).into_owned();
            t.bytes(4 + 8 + 16 + 4)?;
            let channels = t.u32()?;
            for _ in 0..channels.min(64) + 2 {
                if t.u32()? != 0 {
                    let n = usize::try_from(t.u64()?).ok()?;
                    t.bytes(n)?;
                }
            }
            if t.u8().unwrap_or(0) == 0 {
                return Some((id, true));
            }
            let [top, left, bottom, right] = [t.u32()?, t.u32()?, t.u32()?, t.u32()?].map(|v| v as i32);
            let (w, h) = (usize::try_from(right - left).ok()?, usize::try_from(bottom - top).ok()?);
            let n = usize::try_from(t.u64()?).ok()?;
            let compression = t.u16()?;
            let plane = decode(compression, t.bytes(n.checked_sub(2)?)?, w, h)?;
            Some((id, plane.iter().all(|&v| v == 255)))
        };
        if let Some((id, all)) = mask(body.1) {
            white.insert(id, all);
        }
        let pad = (4 - (body.0 % 4) as usize) % 4;
        t.bytes(pad.min(t.0.len()));
    }
}

/// 一個圖層的智慧型物件:內嵌檔案的 GUID、擺放方式、濾鏡。
pub(crate) struct Placed {
    pub id: String,
    pub pending: Pending,
    pub filters: Vec<LoadedEffect>,
}

/// 扭曲網格是不是沒扭(格點就在原本的等分位置上)。
fn straight(warp: &Data) -> bool {
    match warp.get("warpStyle").and_then(Data::text) {
        None | Some("warpNone") => true,
        Some("warpCustom") => {
            let value = |key| warp.path(&["bounds", key]).and_then(Data::num);
            let (Some(top), Some(left), Some(bottom), Some(right)) = (value("Top "), value("Left"), value("Btom"), value("Rght")) else { return false };
            let Some(Data::Obj(_, mesh)) = warp.path(&["customEnvelopeWarp", "meshPoints"]) else { return false };
            let axis = |key: &str| mesh.iter().find(|(k, _)| k == key).map(|(_, v)| v.list());
            let (Some(x), Some(y)) = (axis("Hrzn"), axis("Vrtc")) else { return false };
            x.len() == 16 && y.len() == 16 && (0..16).all(|i| {
                let at = |a: f64, b: f64, step: usize| a + (b - a) * step as f64 / 3.0;
                x[i].num().is_some_and(|v| (v - at(left, right, i % 4)).abs() < 0.01) && y[i].num().is_some_and(|v| (v - at(top, bottom, i / 4)).abs() < 0.01)
            })
        }
        _ => false,
    }
}

fn filter(d: &Data, enabled: bool) -> Option<LoadedEffect> {
    let f = d.get("Fltr")?;
    let Data::Obj(class, _) = f else { return None };
    let num = |key: &str| f.get(key).and_then(Data::num);
    let float = |v: f64| Value::Float(v);
    let mut args = Args::new();
    let mut set = |key: &str, v: Value| args.insert(key.to_owned(), v);
    let procedure = match class.as_str() {
        "GsnB" => {
            let r = num("Rds ")?;
            set("std-dev-x", float(r));
            set("std-dev-y", float(r));
            "gimp:gaussian-blur-fir"
        }
        "MtnB" => {
            // 引擎的角度是順時針,Photoshop 是逆時針。
            set("angle", float(-num("Angl")?));
            set("length", float(num("Dstn")?));
            "gimp:motion-blur-linear"
        }
        "UnsM" => {
            set("scale", float(num("Amnt")? / 100.0));
            set("std-dev", float(num("Rds ")?));
            set("threshold", float(num("Thsh")? / 255.0));
            "gimp:unsharp-mask"
        }
        "HghP" => {
            set("std-dev", float(num("Rds ")?));
            set("contrast", float(1.0));
            "gimp:high-pass"
        }
        _ => return None,
    };
    // Photoshop 在文件的感知空間運算。
    set("perceptual", Value::Bool(true));
    let mode = d.path(&["blendOptions", "Md  "]).and_then(Data::text).unwrap_or("Nrml");
    let mode = match effect_mode(mode) {
        Some(BlendMode::Normal) => None,
        found => Some(found?),
    };
    let opacity = d.path(&["blendOptions", "Opct"]).and_then(Data::num).unwrap_or(100.0) as f32 / 100.0;
    let enabled = enabled && d.get("enab").and_then(Data::flag).unwrap_or(true);
    Some(LoadedEffect { procedure: procedure.into(), args, enabled, opacity, mode, mask: None, clip: false })
}

/// 濾鏡畫到內容外的距離。
fn reach(e: &LoadedEffect) -> u32 {
    let value = |key: &str| match e.args.get(key) {
        Some(Value::Float(v)) => v.abs(),
        _ => 0.0,
    };
    (value("std-dev-x").max(value("std-dev")) * 3.0).max(value("length") / 2.0 + 1.0).ceil().min(1024.0) as u32
}

/// `SoLd`。`white` 是各 `placed` GUID 的濾鏡遮罩是否全白。
pub(crate) fn placed(block: &[u8], white: &HashMap<String, bool>) -> Option<Placed> {
    let d = parse_placed(block)?;
    let id = d.get("Idnt")?.text()?.to_owned();
    let size = d.get("Sz  ")?;
    let (w, h) = (size.get("Wdth")?.num()?, size.get("Hght")?.num()?);
    let corners: Vec<f64> = d.get("nonAffineTransform").or_else(|| d.get("Trnf"))?.list().iter().filter_map(Data::num).collect();
    let corners: [f64; 8] = corners.try_into().ok()?;
    if !(1.0..=30000.0).contains(&w) || !(1.0..=30000.0).contains(&h) || !d.get("warp").is_none_or(straight) {
        return None;
    }
    let mut filters = Vec::new();
    if let Some(fx) = d.get("filterFX") {
        let on = fx.get("enab").and_then(Data::flag).unwrap_or(true);
        let masked = fx.get("filterMaskEnable").and_then(Data::flag).unwrap_or(false);
        let mask_is_white = d.get("placed").and_then(Data::text).and_then(|p| white.get(p)).copied().unwrap_or(true);
        if masked && !mask_is_white {
            return None;
        }
        for item in fx.get("filterFXList").map(Data::list).unwrap_or_default() {
            filters.push(filter(item, on)?);
        }
    }
    let margin = filters.iter().map(reach).max().unwrap_or(0);
    let pending = Pending { matrix: quad_matrix(&corners, w, h), size: Size { w: w.round() as u32, h: h.round() as u32 }, margin, filters: filters.len() as u32 };
    Some(Placed { id, pending, filters })
}
