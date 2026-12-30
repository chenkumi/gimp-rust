//! 合併圖層、整平影像、把檔案開成圖層。
//!
//! 移植自 GIMP(GPL-3.0-or-later):
//! - `app/core/gimpimage-merge.c` 的 `gimp_image_merge_down`(只取下面第一個**可見**的圖層;下層鎖定、本層隱藏或是浮動選取時
//!   拒絕,訊息同 GIMP)、`gimp_image_flatten`、`gimp_image_merge_layers`:
//!   *Merge Down* 用 `GIMP_EXPAND_AS_NECESSARY`(範圍是兩層的聯集,可超出畫布),結果取下層的名稱、不透明度 100%、Normal、可見,
//!   放在下層的位置;*Flatten* 的範圍是整張畫布,先墊背景色,所有可見圖層合成進去,其餘(含隱藏的)圖層全部丟棄。
//! - `app/core/gimpimage.c` 的 `gimp_image_add_layers` 與 `app/file/file-open.c` 的 `file_open_layers`:
//!   *Open as Layers* 把檔案的圖層當一組,**置中**在影像上(`x + (width - layers_width) / 2 - layers_x`),放在目前圖層的上方。
//!
//! 未對齊:
//! - 合成沿用顯示用的合成器(`flatten_stored`:結果是文件的儲存格式與編碼)。GIMP 是在 GEGL 的浮點管線合成,
//!   8 / 16 位元結果可能與我們差一個色階。
//! - Flatten 的結果沒有「不帶 Alpha 色版」的型態:圖層仍是 RGBA,但因為墊了不透明的背景色,每個像素的 Alpha 都是 255。
//! - *Open as Layers* 的色彩描述檔轉換在呼叫端(`Transaction::import`)做;索引色來源與灰階 / 彩色混合不轉換。
//! - *Merge Visible* 與 *Flatten* 的穿透群組照 `gimp_image_merge_layers` 的 mode node:內容與下方圖層混合(合成用顯示的投影);
//!   *Merge Down* 則與 GIMP 一樣拒絕穿透群組。合併結果的範圍用群組的邊界,GIMP 用 mode node 的 bounding box。

use gimp_engine::command::{LayerPosition, MergeType};
use gimp_engine::{CommandOutcome, DocId, EngineError, LayerId, Point, Rect, Result, Rgba, Size};

use crate::apply::{color_px, fill_layer, intersect, union, Work};
use crate::imgxform::set_pixels;
use crate::state::{Layer, State};

/// 把群組(索引 `idx`)原地換成它合成後的普通圖層(同一個 ID 與屬性),合併時群組當成一個圖層。
/// 穿透群組在這裡也當隔離群組合成(`merge_down` 會先拒絕穿透群組,與 GIMP 相同)。
fn collapse_group(work: &mut Work, idx: usize) {
    let n = work.state.subtree_len(idx);
    let mut merged = work.state.project_group(idx, n, true);
    merged.kind = gimp_engine::LayerKind::Raster;
    merged.parent = work.state.layers[idx].parent;
    merged.generation = crate::state::next_gen();
    merged.blend = if work.state.layers[idx].blend == gimp_engine::BlendMode::PassThrough { gimp_engine::BlendMode::Normal } else { work.state.layers[idx].blend };
    let removed: Vec<Layer> = work.state.layers.drain(idx..idx + n).collect();
    for l in &removed {
        work.mark_dirty(l.doc_rect());
    }
    work.state.layers.insert(idx, merged);
}

/// 把 `ids`(由下到上)合成進 `rect`(文件座標)大小的新圖層;`backdrop` 是墊在最底的不透明顏色。
/// 新圖層取 `name`、位移 `rect` 左上角、不透明度 100%、Normal、可見。
fn compose(st: &State, ids: &[LayerId], rect: Rect, backdrop: Option<Rgba>, name: String, id: LayerId) -> Layer {
    let shift = |mut l: Layer| {
        l.offset = Point { x: l.offset.x - rect.x, y: l.offset.y - rect.y };
        l.visible = true;
        // 「顯示遮罩」只是檢視方式,合併的結果要的是套了遮罩的圖層。
        if let Some(m) = l.mask.as_mut() {
            m.show = false;
        }
        l
    };
    // 暫時的文件:只有要合併的圖層(平移到以 `rect` 為原點),墊底的顏色是一個填滿的圖層。
    let mut tmp = st.clone();
    tmp.size = Size { w: rect.w, h: rect.h };
    tmp.selection = None;
    tmp.layers = ids.iter().rev().filter_map(|i| st.layer(*i).cloned()).map(shift).collect();
    if let Some(c) = backdrop {
        let mut bg = Layer::new(id, "Backdrop".into(), tmp.size).with_format(st.format, st.light());
        let px = color_px(st.format, st.light(), Rgba { a: 1.0, ..c });
        fill_layer(&mut bg, &px, None, st.light());
        tmp.layers.push(bg);
    }
    // 最底下的圖層沒有背景可剪裁,照一般圖層合成(否則結果是空的)。
    if let Some(l) = tmp.layers.last_mut() {
        l.flags.clip_to_backdrop = false;
        l.flags.clip_to_layer = false;
    }
    let flat = crate::flatten_stored(&tmp);
    let mut out = Layer::new(id, name, tmp.size).with_format(st.format, st.light());
    set_pixels(&mut out, tmp.size, &flat.data);
    out.offset = Point { x: rect.x, y: rect.y };
    out
}

/// Layer > Merge Down。
pub fn merge_down(work: &mut Work, doc: DocId, layer: LayerId, out: &mut CommandOutcome) -> Result<()> {
    let st = &work.state;
    let top_idx = st.index_of(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
    let top = &st.layers[top_idx];
    let fail = |m: &str| Err(EngineError::NotAllowed(m.into()));
    if top.floating_of.is_some() {
        return fail("Cannot merge down a floating selection.");
    }
    if top.blend == gimp_engine::BlendMode::PassThrough {
        return fail("Cannot merge down a pass through layer group.");
    }
    if !top.visible {
        return fail("Cannot merge down an invisible layer.");
    }
    // 下面的同層圖層(同一個群組裡、跳過看不見的與整個子樹)。
    let mut j = top_idx + st.subtree_len(top_idx);
    let mut found = None;
    while j < st.layers.len() && st.layers[j].parent == top.parent {
        if st.layers[j].visible {
            found = Some(j);
            break;
        }
        j += st.subtree_len(j);
    }
    let Some(bottom_idx) = found else {
        return fail("There is no visible layer to merge down to.");
    };
    if st.layers[bottom_idx].locked {
        return fail("The layer to merge down to is locked.");
    }
    let (top_id, bottom_id) = (top.id, st.layers[bottom_idx].id);
    // 群組當成一個圖層:先把它們原地換成合成後的圖層(後面的先換,前面的索引不變)。
    for id in [bottom_id, top_id] {
        let idx = work.state.index_of(id).expect("listed");
        if work.state.layers[idx].kind == gimp_engine::LayerKind::Group {
            collapse_group(work, idx);
        }
    }
    let st = &work.state;
    let (top_idx, bottom_idx) = (st.index_of(top_id).expect("kept"), st.index_of(bottom_id).expect("kept"));
    let (top, bottom) = (&st.layers[top_idx], &st.layers[bottom_idx]);
    let rect = union(Some(top.doc_rect()), bottom.doc_rect()).filter(|r| !r.is_empty()).ok_or_else(|| EngineError::NotAllowed("there is nothing to merge".into()))?;
    let (name, parent) = (bottom.name.clone(), bottom.parent);
    let id = work.new_layer_id();
    let mut merged = compose(&work.state, &[bottom_id, top_id], rect, None, name, id);
    merged.parent = parent;
    work.state.layers.remove(top_idx);
    // 上層拿掉後,下層的索引少一。
    work.state.layers[bottom_idx - 1] = merged;
    work.state.active = Some(id);
    out.created_layers.push(id);
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(())
}

/// Image > Merge Visible Layers(`gimp_image_merge_visible_layers`,`merge_active_group` = FALSE:只合併最上層,群組當成一個圖層)。
/// 結果放在最下面那個可見圖層原來的位置(以上方剩下的圖層數決定)。GIMP 以 `n_children - index` 當位置,
/// 在下方還有圖層時看起來會算到更下面;這裡採「原位」,未與 GIMP 實測核對。
pub fn merge_visible(work: &mut Work, merge: MergeType, discard_invisible: bool, active_group_only: bool, out: &mut CommandOutcome) -> Result<()> {
    // 合併的是同一層的圖層:`merge_active_group` 時是作用中圖層所在的群組,否則最上層;群組當成一個圖層。穿透群組的內容會跟下方的圖層混合
    // (GIMP 的 `gimp_image_merge_layers` 取群組的 mode node,連同下方姊妹圖層一起合成),所以合成用投影後的狀態
    // (與顯示相同:穿透群組不隔離),移除的圖層則照原本的最上層可見圖層。
    let st = &work.state;
    let group = if active_group_only { st.active.and_then(|id| st.layer(id)).and_then(|l| l.parent) } else { None };
    let proj = match group {
        Some(g) => st.projected_group(g),
        None => st.projected().into_owned(),
    };
    let visible: Vec<&Layer> = st.layers.iter().rev().filter(|l| l.parent == group && l.visible && l.floating_of.is_none()).collect();
    let Some(bottom) = visible.first() else {
        return Err(EngineError::NotAllowed("There are no visible layers to merge.".into()));
    };
    let composed: Vec<&Layer> = proj.layers.iter().rev().filter(|l| (group.is_some() || l.parent.is_none()) && l.visible && l.floating_of.is_none()).collect();
    let mut all: Option<Rect> = None;
    for l in &composed {
        all = union(all, l.doc_rect());
    }
    let canvas = Rect::new(0, 0, st.size.w, st.size.h);
    let rect = match merge {
        MergeType::ExpandAsNecessary => all,
        MergeType::ClipToImage => all.map(|r| intersect(r, canvas)),
        MergeType::ClipToBottomLayer => Some(bottom.doc_rect()),
    };
    let rect = rect.filter(|r| !r.is_empty()).ok_or_else(|| EngineError::NotAllowed("there is nothing to merge".into()))?;
    let ids: Vec<LayerId> = visible.iter().map(|l| l.id).collect();
    let composed_ids: Vec<LayerId> = composed.iter().map(|l| l.id).collect();
    let (name, bottom_idx) = (bottom.name.clone(), st.index_of(bottom.id).expect("a listed layer"));
    // 要拿掉的圖層:合併的、(要求時)看不見的最上層圖層,以及被拿掉的群組的後代。
    let mut gone: Vec<LayerId> = Vec::new();
    for l in &st.layers {
        let invisible_top = discard_invisible && l.parent == group && !l.visible && l.floating_of.is_none();
        if ids.contains(&l.id) || invisible_top || l.parent.is_some_and(|p| gone.contains(&p)) {
            gone.push(l.id);
        }
    }
    let drops = |l: &Layer| gone.contains(&l.id);
    let above = st.layers[..bottom_idx].iter().filter(|l| !drops(l)).count();
    let id = work.new_layer_id();
    let mut merged = compose(&proj, &composed_ids, rect, None, name, id);
    merged.parent = group;
    let dropped: Vec<Rect> = work.state.layers.iter().filter(|l| drops(l)).map(|l| l.doc_rect()).collect();
    dropped.into_iter().for_each(|r| work.mark_dirty(r));
    work.state.layers.retain(|l| !gone.contains(&l.id));
    work.state.layers.insert(above, merged);
    work.state.active = Some(id);
    out.created_layers.push(id);
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(())
}
/// Layer > New from Visible(`layers_new_from_visible_cmd_callback`):看得到的圖層合成到與影像同大的透明圖層。
pub fn new_from_visible(work: &mut Work, out: &mut CommandOutcome) -> Result<()> {
    let rect = Rect::new(0, 0, work.state.size.w, work.state.size.h);
    let parent = work.state.active.and_then(|a| work.state.layer(a)).and_then(|l| l.parent);
    let id = work.new_layer_id();
    let mut layer = visible_layer(&work.state, id);
    layer.parent = parent;
    let at = work.state.layers.iter().position(|l| l.parent == parent).unwrap_or(0);
    work.state.layers.insert(at, layer);
    work.state.active = Some(id);
    out.created_layers.push(id);
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(())
}

/// 看得到的圖層合成到與影像同大的透明圖層。
pub fn visible_layer(st: &State, id: LayerId) -> Layer {
    let proj = st.projected().into_owned();
    let ids: Vec<LayerId> = proj.layers.iter().rev().filter(|l| l.parent.is_none() && l.visible).map(|l| l.id).collect();
    compose(&proj, &ids, Rect::new(0, 0, st.size.w, st.size.h), None, "Visible".into(), id)
}

/// `gimp_pickable_auto_shrink`:四角有兩個透明就裁透明邊,否則兩個相鄰角同色時裁那個顏色的邊。回傳圖層座標的內容範圍;
/// `None` = 沒有內容、認不出底色或沒有可裁的。比較的是儲存值(GIMP 先轉成 8 位元)。
pub fn content_rect(l: &Layer) -> Option<Rect> {
    let (w, h, bpp) = (l.size.w as i32, l.size.h as i32, l.bpp);
    let row = |y: i32| {
        let mut out = vec![0u8; w as usize * bpp];
        crate::flip::read_run(&l.tiles, 0, y, &mut out, bpp);
        out
    };
    let alpha_bytes = if bpp == 16 { 4 } else if bpp == 8 { 2 } else { 1 };
    let clear = |p: &[u8]| l.has_alpha && p[bpp - alpha_bytes..].iter().all(|&b| b == 0);
    let (top, bottom) = (row(0), row(h - 1));
    let px = |r: &[u8], x: i32| r[x as usize * bpp..(x + 1) as usize * bpp].to_vec();
    let (tl, tr, bl, br) = (px(&top, 0), px(&top, w - 1), px(&bottom, 0), px(&bottom, w - 1));
    let pairs = [(&tl, &tr), (&tl, &bl), (&tr, &br), (&bl, &br)];
    let bg = if pairs.iter().any(|(a, b)| clear(a) && clear(b)) {
        None
    } else if tl == tr || tl == bl {
        Some(tl)
    } else if br == bl || br == tr {
        Some(br)
    } else {
        return None;
    };
    let is_bg = |p: &[u8]| bg.as_ref().map_or_else(|| clear(p), |c| p == &c[..]);
    let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
    for y in 0..h {
        let r = row(y);
        for (x, p) in r.chunks_exact(bpp).enumerate() {
            if !is_bg(p) {
                (x0, x1) = (x0.min(x as i32), x1.max(x as i32 + 1));
                (y0, y1) = (y0.min(y), y1.max(y + 1));
            }
        }
    }
    (x1 > x0 && (x0, y0, x1, y1) != (0, 0, w, h)).then(|| Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// (GIMP 用 `gimp_gegl_apply_flatten`,與圖層不透明度和混合模式無關)。
pub fn remove_alpha(work: &mut Work, doc: DocId, layer: LayerId) -> Result<()> {
    let l = work.state.layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
    if !l.has_alpha {
        return Ok(());
    }
    if l.locked {
        return Err(EngineError::NotAllowed("layer is locked".into()));
    }
    let rect = l.doc_rect();
    let bg = work.background;
    // 暫時的文件:只有這一層(不透明度 100%、Normal、可見),墊背景色。
    let mut tmp = work.state.clone();
    if let Some(t) = tmp.layer_mut(layer) {
        t.opacity = 1.0;
        t.blend = gimp_engine::BlendMode::Normal;
        // 只改原始像素;效果堆疊照舊套在結果上。
        (t.effects, t.effected) = (Vec::new(), None);
    }
    let merged = compose(&tmp, &[layer], rect, Some(bg), String::new(), layer);
    let l = work.state.layer_mut(layer).expect("checked above");
    l.tiles = merged.tiles;
    l.has_alpha = false;
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(())
}

/// Image > Flatten Image。
pub fn flatten_image(work: &mut Work, background: Rgba, out: &mut CommandOutcome) -> Result<()> {
    // 群組先各自合成成一個圖層(整平之後本來就沒有結構了)。
    if work.state.has_groups() {
        let layers = work.state.projected().into_owned().layers;
        work.state.layers = layers;
    }
    let st = &work.state;
    // 由下到上的可見圖層(浮動選取呼叫端已先錨定)。
    let visible: Vec<&Layer> = st.layers.iter().rev().filter(|l| l.visible && l.floating_of.is_none()).collect();
    let Some(bottom) = visible.first() else {
        return Err(EngineError::NotAllowed("Cannot flatten an image without any visible layer.".into()));
    };
    let name = bottom.name.clone();
    let ids: Vec<LayerId> = visible.iter().map(|l| l.id).collect();
    let rect = Rect::new(0, 0, st.size.w, st.size.h);
    let id = work.new_layer_id();
    let flat = compose(&work.state, &ids, rect, Some(background), name, id);
    let mut flat = flat;
    // `gimp_image_flatten`:整平的結果沒有 Alpha 色版。
    flat.has_alpha = false;
    work.state.layers = vec![flat];
    work.state.active = Some(id);
    out.created_layers.push(id);
    work.mark_dirty(rect);
    work.mark_structure();
    Ok(())
}

/// File > Open as Layers:`src` 是剛載入的檔案;它的圖層轉成影像的格式,置中後放在 `at`。
pub(crate) fn convert_layer(l: &Layer, from: &State, to: &State) -> Result<Layer> {
    // 沒改過的連結圖層:快照跟著換,才不會轉完就被當成改過。
    let pristine = l.link.as_ref().is_some_and(|k| k.rendered.len() == l.tiles.len() && l.tiles.iter().all(|(c, t)| k.rendered.get(c).is_some_and(|r| std::sync::Arc::ptr_eq(r, t))));
    let mut out = crate::clipboard::convert(l.clone(), from, to)?;
    if let Some(k) = out.link.clone().filter(|_| pristine) {
        // 內嵌來源跟著轉格式,之後才能繼續從它重算。
        let embedded = k.embedded.as_ref().map(|e| {
            let image = e.image.as_ref().map(|i| convert_layer(i, from, to)).transpose()?;
            Ok::<_, gimp_engine::EngineError>(std::sync::Arc::new(crate::smart::Embedded { data: e.data.clone(), pad: e.pad, image, pending: e.pending }))
        }).transpose()?;
        out.link = Some(std::sync::Arc::new(crate::state::Link { rendered: out.tiles.clone(), embedded, ..(*k).clone() }));
    }
    Ok(out)
}

pub fn import_layers(work: &mut Work, doc: DocId, src: State, at: LayerPosition, out: &mut CommandOutcome) -> Result<()> {
    // `gimp_image_add_layers`:所有圖層的外框置中在影像上。
    let mut bounds: Option<Rect> = None;
    for l in &src.layers {
        bounds = union(bounds, l.doc_rect());
    }
    let b = bounds.ok_or_else(|| EngineError::NotAllowed("the file has no layers".into()))?;
    let (iw, ih) = (work.state.size.w as i32, work.state.size.h as i32);
    let dx = (iw - b.w as i32) / 2 - b.x;
    let dy = (ih - b.h as i32) / 2 - b.y;
    let mut layers = src.layers.iter().map(|l| convert_layer(l, &src, &work.state)).collect::<Result<Vec<_>>>()?;
    let mut renamed = std::collections::HashMap::new();
    for l in &mut layers {
        let id = work.new_layer_id();
        renamed.insert(l.id, id);
        l.id = id;
        l.offset = Point { x: l.offset.x + dx, y: l.offset.y + dy };
        out.created_layers.push(l.id);
        work.mark_dirty(l.doc_rect());
    }
    // 群組連同後代一起放(圖層樹是先序、由上到下):最上層的圖層掛到插入位置的父層,其餘的父層換成新 ID。
    let (idx, parent) = work.state.slot_for(at, doc)?;
    for l in &mut layers {
        l.parent = match l.parent {
            Some(p) => renamed.get(&p).copied(),
            None => parent,
        };
    }
    work.state.active = layers.first().map(|l| l.id);
    work.state.layers.splice(idx..idx, layers);
    work.state.refresh_groups();
    work.mark_structure();
    Ok(())
}
