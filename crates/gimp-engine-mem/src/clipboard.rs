//! 剪貼簿:Edit > Copy / Paste / Paste In Place / Paste as New Layer / Paste as New Image。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimp-edit.c` 的 `gimp_edit_copy`(用 `gimp_selection_extract`
//! 取出選取的像素,沒有選取時整層;結果是帶 Alpha 的新圖層)、`gimp_edit_paste`(貼成浮動選取或新圖層)、
//! `gimp_edit_paste_as_new_image`(新影像,圖層名稱 "Pasted Layer")。
//!
//! 剪貼簿是行程內共用的一個單圖層 `State`(像素格式與色彩空間跟來源文件一致),圖層偏移保留來源位置,
//! 所以「貼在原位」與「貼成新影像」都不必另存資料。
//!
//! 未對齊(GIMP 有、這裡沒有):
//! - 沒有 Copy Visible(合成後的影像)與 Named Copy;
//! - 剪貼簿不進系統剪貼簿(不能與其他程式交換),也不存 PNG;
//! - 貼上置中於整張影像(GIMP 優先置中於檢視視窗);貼上後不把選取範圍設成貼上的形狀;
//! - 貼上的格式必須與目標文件相同(與 Open as Layers 同一限制,不轉換)。

use std::sync::Arc;

use gimp_engine::{DocId, EngineError, LayerId, Point, Result};

use crate::apply::Work;
use crate::state::{Layer, State};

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

fn check_format(clip: &State, dest: &State) -> Result<()> {
    if clip.format != dest.format || clip.light().raw() != dest.light().raw() {
        return Err(EngineError::NotAllowed("the clipboard's pixel format or color space differs from the image's; converting is not implemented".into()));
    }
    Ok(())
}

/// 貼上:`floating` = 浮動選取(附著在作用中圖層),否則新圖層;`in_place` = 保留來源位置,否則置中。
/// `into` = 「Paste Into Selection」(`GIMP_PASTE_TYPE_FLOATING_INTO`):保留選取、置中於選取外框、只在選取內顯示;
/// 一般的浮動貼上則清除選取(`gimp_edit_paste`)。未對齊:貼入後改變選取,裁切範圍不跟著變。
pub fn paste(work: &mut Work, doc: DocId, clip: &State, floating: bool, in_place: bool, into: bool) -> Result<LayerId> {
    check_format(clip, &work.state)?;
    let mut l: Layer = clip.layers.first().cloned().ok_or_else(|| EngineError::NotAllowed("the clipboard is empty".into()))?;
    l.id = work.new_layer_id();
    l.generation = crate::state::next_gen();
    if !in_place {
        l.offset = Point { x: (work.state.size.w as i32 - l.size.w as i32) / 2, y: (work.state.size.h as i32 - l.size.h as i32) / 2 };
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
            l.mask = Some(crate::layermask::clip_to(s, l.offset, l.size));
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
