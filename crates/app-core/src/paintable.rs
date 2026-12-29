//! 繪圖與填色工具「現在畫得到哪裡」,給前端的游標與加暗用(GIMP 沒有這個提示)。
//!
//! 只標引擎真的不會改到像素的地方:圖層之外、選取範圍之外、群組、鎖定(含上層群組)、鎖透明度時的橡皮擦。
//! 隱藏的圖層照樣畫得上去,不算。

use crate::tool::builtin::{bucket_fill, clone_tool, gradient, mypaint_tool, paint, retouch_tool};
use crate::{Model, OptionValue};

/// 一個工具的提示方式。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Guard {
    /// 游標在畫不到的地方換成「禁止」。漸層可以從範圍外起拖,只加暗。
    pub cursor: bool,
    /// 筆刷半徑(影像像素);圓圈碰得到可畫區域就算畫得到。
    pub radius: f32,
}

/// `[x0, y0, x1, y1]`,影像座標。
pub type Area = [i32; 4];

/// 目前工具需要提示時回傳方式;其他工具沒有。
pub fn guard(model: &Model) -> Option<Guard> {
    let tool = model.tool_id.as_ref()?.0.as_str();
    let radius = match tool {
        paint::PAINTBRUSH | paint::PENCIL | paint::AIRBRUSH | paint::ERASER | paint::INK | clone_tool::CLONE | clone_tool::HEAL | clone_tool::PERSPECTIVE_CLONE | retouch_tool::SMUDGE | retouch_tool::CONVOLVE | retouch_tool::DODGE_BURN => model.brush_size / 2.0,
        // MyPaint 的半徑是自然對數。
        mypaint_tool::MYPAINT => model.tool_options.iter().find(|o| o.name == "radius").map_or(model.brush_size / 2.0, |o| match o.value {
            OptionValue::Float { value, .. } => (value as f32).exp(),
            _ => model.brush_size / 2.0,
        }),
        bucket_fill::BUCKET_FILL | gradient::GRADIENT => 0.0,
        _ => return None,
    };
    Some(Guard { cursor: tool != gradient::GRADIENT, radius })
}

/// 目前的編輯目標佔的矩形;`None` = 整個畫不上去。選取範圍另外算。
pub fn target(model: &Model, canvas: (u32, u32)) -> Option<Area> {
    let whole = [0, 0, canvas.0 as i32, canvas.1 as i32];
    // 通道與快速遮罩和畫布一樣大,不受圖層的限制。
    if model.quick_mask {
        return Some(whole);
    }
    if let Some(c) = model.channels.iter().find(|c| c.active) {
        return (!c.lock_pixels).then_some(whole);
    }
    let layer = model.layers.iter().find(|l| l.active)?;
    let mut next = Some(layer);
    while let Some(l) = next {
        if l.locked {
            return None;
        }
        next = l.parent.and_then(|p| model.layers.iter().find(|x| x.id == p));
    }
    let tool = model.tool_id.as_ref().map(|t| t.0.as_str());
    if !layer.mask_edit {
        if layer.group || (tool == Some(paint::ERASER) && layer.has_alpha && layer.flags.lock_alpha) {
            return None;
        }
    }
    let (x, y) = (layer.offset.x, layer.offset.y);
    Some([x, y, x + layer.size.w as i32, y + layer.size.h as i32])
}

fn distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let d = (b.0 - a.0, b.1 - a.1);
    let len = d.0 * d.0 + d.1 * d.1;
    let t = if len > 0.0 { (((p.0 - a.0) * d.0 + (p.1 - a.1) * d.1) / len).clamp(0.0, 1.0) } else { 0.0 };
    (p.0 - a.0 - d.0 * t).hypot(p.1 - a.1 - d.1 * t)
}

/// 中心在 `at` 的筆刷碰不碰得到可畫區域。`selection` 是選取的外框(沒有選取給空的)。
/// 圖層與選取分開判斷:兩者只在筆刷範圍內的角落錯開時會算成碰得到。
pub fn reaches(area: Option<Area>, selection: &[Vec<gimp_engine::Point>], at: (f32, f32), radius: f32) -> bool {
    let Some([x0, y0, x1, y1]) = area else { return false };
    let (x0, y0, x1, y1) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
    let inside = at.0 >= x0 && at.0 < x1 && at.1 >= y0 && at.1 < y1;
    let off = (x0 - at.0).max(at.0 - x1).max(0.0).hypot((y0 - at.1).max(at.1 - y1).max(0.0));
    if !inside && off >= radius {
        return false;
    }
    if selection.is_empty() {
        return true;
    }
    let edges = || selection.iter().flat_map(|l| l.iter().zip(l.iter().cycle().skip(1))).map(|(a, b)| ((a.x as f32, a.y as f32), (b.x as f32, b.y as f32)));
    // even-odd:往右的射線穿過幾條邊。
    let selected = edges().filter(|(a, b)| (a.1 > at.1) != (b.1 > at.1) && at.0 < a.0 + (at.1 - a.1) / (b.1 - a.1) * (b.0 - a.0)).count() % 2 == 1;
    selected || edges().any(|(a, b)| distance(at, a, b) < radius)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gimp_engine::Point;

    #[test]
    fn reaching_counts_the_brush_radius_and_the_selection() {
        let area = Some([10, 10, 30, 30]);
        assert!(reaches(area, &[], (20.0, 20.0), 0.0));
        assert!(!reaches(area, &[], (35.0, 20.0), 0.0));
        assert!(reaches(area, &[], (35.0, 20.0), 6.0));
        assert!(!reaches(None, &[], (20.0, 20.0), 50.0));
        let square = vec![[(12, 12), (12, 18), (18, 18), (18, 12)].map(|(x, y)| Point { x, y }).to_vec()];
        assert!(reaches(area, &square, (15.0, 15.0), 0.0));
        assert!(!reaches(area, &square, (25.0, 25.0), 2.0));
        assert!(reaches(area, &square, (21.0, 15.0), 4.0));
    }
}
