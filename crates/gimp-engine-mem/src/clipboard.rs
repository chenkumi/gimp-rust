//! 剪貼簿:Edit > Copy / Paste / Paste In Place / Paste as New Layer / Paste as New Image。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimp-edit.c` 的 `gimp_edit_copy`(用 `gimp_selection_extract`
//! 取出選取的像素,沒有選取時整層;結果是帶 Alpha 的新圖層)、`gimp_edit_paste`(貼成浮動選取或新圖層)、
//! `gimp_edit_paste_as_new_image`(新影像,圖層名稱 "Pasted Layer")。
//!
//! 剪貼簿是行程內共用的一個單圖層 `State`(像素格式與色彩空間跟來源文件一致),圖層偏移保留來源位置,
//! 所以「貼在原位」與「貼成新影像」都不必另存資料。
//!
//! 系統剪貼簿由前端交換(`clipboard_png` / `set_clipboard_png`,PNG)。
//!
//! 未對齊(GIMP 有、這裡沒有):
//! - 系統剪貼簿只交換 8 位元以上的 PNG,不保留圖層位置;
//! - 貼進選取範圍時不考慮檢視視窗(置中於選取)。

use std::sync::Arc;

use gimp_engine::{DocId, EngineError, LayerId, Point, Precision, Result, Rgba};

use crate::apply::Work;
use crate::state::{Layer, State, TileData};

/// 取出 `layer` 上選取的像素(沒有選取時整層)。
pub fn copy(state: &State, doc: DocId, layer: LayerId) -> Result<State> {
    let mut tmp = state.clone();
    // 浮動選取本身也能複製:先解除附著,才能再「浮動」一次。
    for l in &mut tmp.layers {
        l.floating_of = None;
    }
    let id = LayerId(u64::MAX);
    crate::float::float_selection(&mut tmp, doc, layer, id, state.selection.as_ref(), state.light(), true)?;
    let at = tmp.index_of(id).expect("just floated");
    let mut l = tmp.layers.remove(at);
    l.floating_of = None;
    l.float_origin = None;
    l.name = "Pasted Layer".into();
    l.has_alpha = true;
    tmp.active = Some(l.id);
    tmp.layers = vec![l];
    tmp.selection = None;
    tmp.guides.clear();
    Ok(tmp)
}

/// Edit > Copy Visible:可見圖層合成後,再照 `copy` 取選取部分。
pub fn copy_visible(state: &State, doc: DocId) -> Result<State> {
    let mut tmp = state.clone();
    let layer = crate::merge::visible_layer(state, LayerId(u64::MAX - 1));
    tmp.layers = vec![layer];
    copy(&tmp, doc, LayerId(u64::MAX - 1))
}

/// 貼上或匯入前把圖層轉成目標文件的儲存方式(精度、線性 / 編碼、灰階)。索引色影像不做量化,拒絕。
/// 未對齊:不做描述檔之間的色彩轉換。
pub(crate) fn convert(mut l: Layer, from: &State, dest: &State) -> Result<Layer> {
    let (src_raw, dst_raw) = (from.light().raw(), dest.light().raw());
    if from.format == dest.format && src_raw == dst_raw {
        return Ok(l);
    }
    if dest.colormap.is_some() {
        return Err(EngineError::NotAllowed("converting to indexed colors is not implemented".into()));
    }
    let bpp = match dest.format.precision {
        Precision::U8 => 4,
        Precision::U16 => 8,
        _ => 16,
    };
    let (from_bpp, gray, half) = (l.bpp, dest.format.is_gray(), dest.format.precision == Precision::F16);
    // 一個像素讀成線性值,再寫成目標的儲存位元組。
    let pixel = |p: &[u8], out: &mut [u8]| {
        let [r, g, b, a] = std::array::from_fn(|c| match from_bpp {
            4 => p[c] as f32 / 255.0,
            8 => u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]) as f32 / 65535.0,
            _ => f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]),
        });
        let mut v = [r, g, b];
        if from_bpp != 16 && !src_raw {
            v = v.map(crate::fcomp::decode);
        }
        if gray {
            let e = v.map(crate::fcomp::encode_ext);
            v = [crate::fcomp::decode_ext(crate::apply::gray_of(Rgba { r: e[0], g: e[1], b: e[2], a: 1.0 }).r); 3];
        }
        if bpp != 16 && !dst_raw {
            v = v.map(crate::fcomp::encode);
        }
        for (c, x) in [v[0], v[1], v[2], a].into_iter().enumerate() {
            match bpp {
                4 => out[c] = (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                8 => out[c * 2..c * 2 + 2].copy_from_slice(&((x.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes()),
                _ => out[c * 4..c * 4 + 4].copy_from_slice(&if half { crate::fcomp::quantize_half(x) } else { x }.to_le_bytes()),
            }
        }
    };
    l.tiles = l
        .tiles
        .iter()
        .map(|(&coord, tile)| {
            let mut out = vec![0u8; tile.len() / from_bpp * bpp];
            tile.chunks_exact(from_bpp).zip(out.chunks_exact_mut(bpp)).for_each(|(p, o)| pixel(p, o));
            (coord, TileData::from(out))
        })
        .collect();
    (l.bpp, l.raw) = (bpp, dst_raw);
    Ok(l)
}

/// 貼上:`floating` = 浮動選取(附著在作用中圖層),否則新圖層;`in_place` = 保留來源位置,否則置中。
/// `into` = 「Paste Into Selection」(`GIMP_PASTE_TYPE_FLOATING_INTO`):保留選取、置中於選取外框、只在選取內顯示;
/// 一般的浮動貼上則清除選取(`gimp_edit_paste`)。未對齊:貼入後改變選取,裁切範圍不跟著變。
pub fn paste(work: &mut Work, doc: DocId, clip: &State, floating: bool, in_place: bool, into: bool, view: Option<gimp_engine::Rect>) -> Result<LayerId> {
    let l = clip.layers.first().cloned().ok_or_else(|| EngineError::NotAllowed("the clipboard is empty".into()))?;
    let mut l = convert(l, clip, &work.state)?;
    l.id = work.new_layer_id();
    l.generation = crate::state::next_gen();
    if !in_place {
        let (iw, ih, w, h) = (work.state.size.w as i32, work.state.size.h as i32, l.size.w as i32, l.size.h as i32);
        l.offset = match view {
            // 貼上的比影像小才置中於檢視範圍,並盡量留在影像內;否則置中於影像。
            Some(v) if v.w > 0 && v.h > 0 && (w < iw || h < ih) && !(v.x == 0 && v.y == 0 && v.w as i32 == iw && v.h as i32 == ih) => Point {
                x: (v.x + (v.w as i32 - w) / 2).min(iw - w).max(0),
                y: (v.y + (v.h as i32 - h) / 2).min(ih - h).max(0),
            },
            _ => Point { x: (iw - w) / 2, y: (ih - h) / 2 },
        };
    }
    let selection = work.state.selection.clone().filter(|_| into);
    if let (false, Some(s)) = (in_place, &selection) {
        let b = s.bounds();
        l.offset = Point { x: b.x + (b.w as i32 - l.size.w as i32) / 2, y: b.y + (b.h as i32 - l.size.h as i32) / 2 };
    }
    let target = work.state.active.and_then(|id| work.state.layer(id).map(|t| t.id));
    let at = match target {
        Some(t) => gimp_engine::command::LayerPosition::Above(t),
        None => gimp_engine::command::LayerPosition::Top,
    };
    if floating {
        if crate::float::has_floating(&work.state) {
            return Err(EngineError::NotAllowed("a floating selection already exists".into()));
        }
        l.floating_of = Some(target.ok_or_else(|| EngineError::NotAllowed("there is no layer to paste into".into()))?);
        if let Some(s) = &selection {
            l.mask = Some(crate::layermask::clip_to(s, l.offset, l.size, crate::layermask::bytes(&l)));
        } else if !into && work.state.selection.take().is_some() {
            work.selection_changed = true;
        }
    }
    let (id, rect) = (l.id, l.doc_rect());
    work.insert_at(l, at, doc)?;
    work.state.active = Some(id);
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(id)
}

/// 剪貼簿變成新影像(圖層移到原點,影像大小 = 圖層大小)。
pub fn as_new_image(clip: &State) -> Result<State> {
    let mut st = clip.clone();
    let l = st.layers.first_mut().ok_or_else(|| EngineError::NotAllowed("the clipboard is empty".into()))?;
    l.id = LayerId(1);
    l.offset = Point { x: 0, y: 0 };
    st.size = l.size;
    st.active = Some(l.id);
    st.name = "Clipboard".into();
    Ok(st)
}

/// 整個行程共用一份(每個文件各有自己的引擎,所以不能放在引擎裡),像系統剪貼簿。
pub static CLIPBOARD: std::sync::Mutex<Option<Arc<State>>> = std::sync::Mutex::new(None);

/// 剪貼簿內容的寬高;空的回傳 `None`。
pub fn clipboard_size() -> Option<(u32, u32)> {
    CLIPBOARD.lock().unwrap().as_ref().and_then(|c| c.layers.first()).map(|l| (l.size.w, l.size.h))
}

/// 具名緩衝區(GIMP 的 `gimp->named_buffers`),依建立順序;和剪貼簿一樣整個行程共用,結束就消失。
static BUFFERS: std::sync::Mutex<Vec<(String, Arc<State>)>> = std::sync::Mutex::new(Vec::new());

/// 重名時加上 ` #1`、` #2`…(`gimpcontainer` 的唯一名稱規則);回傳實際用的名稱。
pub fn add_buffer(name: &str, content: State) -> String {
    let mut buffers = BUFFERS.lock().unwrap();
    let name = if name.trim().is_empty() { "(Unnamed Buffer)" } else { name.trim() };
    let mut unique = name.to_owned();
    let mut n = 0;
    while buffers.iter().any(|(b, _)| *b == unique) {
        n += 1;
        unique = format!("{name} #{n}");
    }
    buffers.push((unique.clone(), Arc::new(content)));
    unique
}

pub fn buffer_names() -> Vec<String> {
    BUFFERS.lock().unwrap().iter().map(|(n, _)| n.clone()).collect()
}

pub fn buffer(name: &str) -> Option<Arc<State>> {
    BUFFERS.lock().unwrap().iter().find(|(n, _)| n == name).map(|(_, s)| s.clone())
}

pub fn delete_buffer(name: &str) {
    BUFFERS.lock().unwrap().retain(|(n, _)| n != name);
}
