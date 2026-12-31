// SPDX-License-Identifier: GPL-3.0-or-later
//! PSD / PSB 匯出前把非破壞性濾鏡烘進像素。PSD 放不下任意的濾鏡;GIMP 的 PSD 匯出沒有宣告
//! `GIMP_EXPORT_CAN_HANDLE_LAYER_EFFECTS`,libgimp 會先併入(`gimpexportoptions.c` 的 `export_merge_layer_effects`)。
//! 只改匯出用的那一份狀態,開著的文件不變。
//!
//! 和 GIMP 不同:GIMP 只併入非群組圖層,群組上的濾鏡(包括讀 PSD 時由調整圖層轉成的)會遺失。這裡:
//! - 有濾鏡的群組整組寫成一個點陣圖層;
//! - 穿透群組上作用到下方的調整無法只靠那一組表達,連同同一個隔離範圍內它下面的圖層一起寫成一個畫布大小的圖層
//!   (畫布外的像素不保留)。
//!
//! 匯出選項 `editable-filters` 開啟時,整串濾鏡都對得上的圖層與群組不烘入,改寫成可編輯資料(`psd_editable.rs`)。

use std::collections::HashMap;

use gimp_engine::extension::{ExtraBlock, PixelBuffer};
use gimp_engine::{BlendMode, EffectInfo, LayerId, LayerInfo, LayerKind, Point, Precision, Rect, Size};

use crate::group::adjusts_backdrop;
use crate::psd_editable::{self as editable, Adjustment};
use crate::state::{Layer, State};

/// 交給寫出器的附加資料(`SaveInput::extra`)的鍵:`psd-export:<圖層 id>` 與全域區塊。
pub(crate) const LAYER_KEY: &str = "psd-export:";
pub(crate) const GLOBAL_KEY: &str = "psd-export:global";

/// 匯出用的資料。
pub(crate) struct Plan {
    /// 像素來源:烘入的圖層沒有濾鏡;寫成可編輯的圖層是套濾鏡前(智慧型濾鏡是套完後)的像素。
    pub state: State,
    /// 圖層清單,多了調整圖層。
    pub layers: Vec<LayerInfo>,
    /// 調整圖層的遮罩。
    pub masks: HashMap<LayerId, PixelBuffer>,
    pub extra: Vec<ExtraBlock>,
}

/// `LAYER_KEY` 的內容:是否為調整圖層、調整圖層遮罩的範圍、要附在圖層紀錄上的區塊。
#[derive(Default, Clone)]
pub(crate) struct LayerData {
    pub adjustment: bool,
    pub mask: Rect,
    pub blocks: Vec<u8>,
}

impl LayerData {
    fn pack(&self) -> Vec<u8> {
        let mut out = vec![self.adjustment as u8];
        for v in [self.mask.x, self.mask.y, self.mask.w as i32, self.mask.h as i32] {
            out.extend(v.to_be_bytes());
        }
        out.extend_from_slice(&self.blocks);
        out
    }

    pub(crate) fn unpack(data: &[u8]) -> Option<Self> {
        let v = |i: usize| Some(i32::from_be_bytes(data.get(1 + i * 4..5 + i * 4)?.try_into().ok()?));
        Some(Self { adjustment: *data.first()? != 0, mask: Rect::new(v(0)?, v(1)?, v(2)? as u32, v(3)? as u32), blocks: data.get(17..)?.to_vec() })
    }
}

/// 圖層紀錄上的一個區塊;長度補到 4 的倍數。
fn push_block(out: &mut Vec<u8>, key: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(b"8BIM");
    out.extend_from_slice(key);
    let len = body.len().next_multiple_of(4);
    out.extend((len as u32).to_be_bytes());
    out.extend_from_slice(body);
    out.resize(out.len() + len - body.len(), 0);
}

/// 一個圖層的濾鏡寫成什麼。
enum Editable {
    /// 由下到上的調整圖層,加上樣式區塊。
    Layers(Vec<(EffectInfo, Adjustment)>, Option<Vec<u8>>),
    /// 智慧型濾鏡。
    Smart(Vec<crate::psd_descriptor::Desc>),
    /// 智慧型物件圖層:寫回內嵌的來源,附智慧型濾鏡或圖層樣式。
    Object(Vec<crate::psd_descriptor::Desc>, Option<Vec<u8>>),
}

/// 整串濾鏡都對得上才回 `Some`。
fn classify(l: &Layer) -> Option<Editable> {
    if !l.has_effects() && l.effects.is_empty() {
        return None;
    }
    let group = l.kind == LayerKind::Group;
    let pass = group && l.blend == BlendMode::PassThrough;
    // 智慧型濾鏡之後才套遮罩,和「遮罩先於效果」的順序不同。
    let masked_first = crate::layermask::masking_effects(l).is_some();
    if !group && !masked_first && let Some(filters) = l.effects.iter().map(editable::smart_filter).collect::<Option<Vec<_>>>() {
        return Some(Editable::Smart(filters));
    }
    let (mut adjustments, mut styles, mut rank) = (Vec::new(), Vec::new(), 0);
    for e in &l.effects {
        // 剪裁中的圖層上再剪裁,作用的是整串剪裁,不是這一層。
        let adjustment = editable::adjustment(e).filter(|_| styles.is_empty() && (group || !l.flags.clip_to_backdrop) && e.mode != Some(BlendMode::PassThrough) && e.mode.is_none_or(crate::psd_format::writes_mode));
        if let Some(a) = adjustment {
            adjustments.push((e.clone(), a));
            continue;
        }
        let style = editable::style(e)?;
        if style.0 <= rank {
            return None;
        }
        rank = style.0;
        styles.push(style);
    }
    // 穿透群組只有引擎也直接套在下方累加結果上的那一種,意思才相同。
    if pass && (!styles.is_empty() || l.mask.is_some() || !adjusts_backdrop(l)) {
        return None;
    }
    let styles = (!styles.is_empty()).then(|| editable::styles_block(styles));
    Some(Editable::Layers(adjustments, styles))
}

/// 像素沒改過的智慧型物件才寫得回去。濾鏡和樣式同時有時不寫(圖層像素要是套完濾鏡、沒套樣式的結果,引擎沒有)。
fn smart_object(l: &Layer, editable: bool) -> Option<Editable> {
    let link = l.link.as_ref()?;
    if link.embedded.is_none() || link.modified(&l.tiles) {
        return None;
    }
    if l.effects.is_empty() {
        return Some(Editable::Object(Vec::new(), None));
    }
    if !editable {
        return None;
    }
    if crate::layermask::masking_effects(l).is_none() && let Some(filters) = l.effects.iter().map(editable::smart_filter).collect() {
        return Some(Editable::Object(filters, None));
    }
    let mut rank = 0;
    let styles = l.effects.iter().map(|e| editable::style(e).filter(|s| std::mem::replace(&mut rank, s.0) < s.0)).collect::<Option<Vec<_>>>()?;
    Some(Editable::Object(Vec::new(), Some(editable::styles_block(styles))))
}

/// 可編輯資料表達得了這份文件:非線性的整數像素(調整與模糊的公式才接近)、不是 CMYK。
fn can_edit(st: &State, cmyk: bool) -> bool {
    !cmyk && !st.format.is_float() && !st.light().raw()
}

fn push_styles(blocks: &mut Vec<u8>, l: &Layer, styles: &[u8]) {
    push_block(blocks, if l.kind == LayerKind::Group { b"lfxs" } else { b"lfx2" }, styles);
    // Photoshop 預設依遮罩後的形狀算樣式;沒開「遮罩先於效果」時要寫「圖層遮色片隱藏效果」。
    if l.mask.is_some() && !l.flags.mask_before_effects {
        push_block(blocks, b"lmgm", &[1, 0, 0, 0]);
    }
}

/// 匯出用的資料。`editable` 是匯出選項;`smart_source` 把一個圖層的原始像素寫成內嵌的 PSD。
pub(crate) fn plan(st: &State, editable: bool, cmyk: bool, smart_source: &dyn Fn(&State, &Layer) -> gimp_engine::Result<Vec<u8>>) -> gimp_engine::Result<Plan> {
    let mut chosen = HashMap::new();
    let editable = editable && can_edit(st, cmyk);
    for l in &st.layers {
        // 智慧型物件沒有濾鏡與樣式時,不論匯出選項都寫回來源。
        if let Some(e) = smart_object(l, editable).or_else(|| classify(l).filter(|_| editable)) {
            chosen.insert(l.id, e);
        }
    }
    let mut state = st.clone();
    state.layers.clear();
    let keep: Vec<LayerId> = chosen.keys().copied().collect();
    walk(st, 0, st.layers.len(), &keep, &mut state.layers);

    let (mut adjustments, mut masks, mut extra) = (HashMap::new(), HashMap::new(), Vec::new());
    let mut linked = Vec::new();
    // 同一份內嵌來源只寫一次。
    let mut sources: HashMap<*const Vec<u8>, String> = HashMap::new();
    let mut next_id = u64::MAX;
    for l in &st.layers {
        let Some(found) = chosen.remove(&l.id) else { continue };
        // 併進下方整疊的圖層不在清單裡。
        let Some(i) = state.layers.iter().position(|o| o.id == l.id) else { continue };
        let mut data = LayerData::default();
        match found {
            Editable::Layers(list, styles) => {
                if let Some(styles) = styles {
                    push_styles(&mut data.blocks, l, &styles);
                }
                // 本身就是調整圖層(沒有子圖層的穿透群組、單一濾鏡):直接寫成那一筆,不再包群組。
                let alone = st.index_of(l.id).is_some_and(|at| is_adjustment_layer(st, at)) && list.len() == 1 && {
                    let e = &list[0].0;
                    e.enabled && e.opacity >= 1.0 && e.mode.is_none()
                };
                let mut above = Vec::new();
                for (effect, a) in list {
                    next_id -= 1;
                    let id = if alone { l.id } else { LayerId(next_id) };
                    let mut own = LayerData { adjustment: true, ..Default::default() };
                    push_block(&mut own.blocks, a.key, &a.data);
                    if let Some(settings) = &a.settings {
                        push_block(&mut own.blocks, b"CgEd", settings);
                    }
                    if let Some(mask) = &effect.mask {
                        own.mask = Rect::new(l.offset.x, l.offset.y, mask.size.w, mask.size.h);
                        masks.insert(id, (**mask).clone());
                    }
                    if alone {
                        data = own.clone();
                        above.push((id, a.name, effect));
                        continue;
                    }
                    extra.push(ExtraBlock { key: format!("{LAYER_KEY}{}", id.0), data: own.pack() });
                    above.push((id, a.name, effect));
                }
                adjustments.insert(l.id, above);
            }
            Editable::Smart(filters) => {
                // 停用的濾鏡不影響像素;圖層像素是套完濾鏡的結果,內嵌的是原始像素。
                let source = smart_source(st, l)?;
                let guid = format!("{:08x}-7069-4d65-8000-{:012x}", l.generation as u32, l.id.0 & 0xffff_ffff_ffff);
                editable::linked_file(&mut linked, &guid, &format!("{}.psd", l.name), &source);
                let (r, size) = (l.doc_rect(), l.size);
                let (x0, y0, x1, y1) = (f64::from(r.x), f64::from(r.y), f64::from(r.x) + f64::from(r.w), f64::from(r.y) + f64::from(r.h));
                for (key, body) in editable::placed_blocks(&guid, [x0, y0, x1, y0, x1, y1, x0, y1], size, filters) {
                    push_block(&mut data.blocks, key, &body);
                }
                state.layers[i] = layer(l);
                state.layers[i].effected = None;
            }
            Editable::Object(filters, styles) => {
                let link = l.link.as_ref().expect("a smart object is a link layer");
                let embedded = link.embedded.as_ref().expect("embedded");
                let guid = sources
                    .entry(std::sync::Arc::as_ptr(&embedded.data))
                    .or_insert_with(|| {
                        let guid = format!("{:08x}-7069-4d65-8000-{:012x}", l.generation as u32, l.id.0 & 0xffff_ffff_ffff);
                        editable::linked_file(&mut linked, &guid, &link.path.to_string_lossy(), &embedded.data);
                        guid
                    })
                    .clone();
                let m = crate::linked::placed(link, l.offset);
                let pad = f64::from(embedded.pad);
                let (right, bottom) = (f64::from(link.source.w) - pad, f64::from(link.source.h) - pad);
                let corners = [(pad, pad), (right, pad), (right, bottom), (pad, bottom)].map(|(x, y)| crate::smart::map(&m, x, y));
                let corners = std::array::from_fn(|i| if i % 2 == 0 { corners[i / 2].0 } else { corners[i / 2].1 });
                let size = Size { w: link.source.w - 2 * embedded.pad, h: link.source.h - 2 * embedded.pad };
                if !filters.is_empty() {
                    state.layers[i] = layer(l);
                }
                if let Some(styles) = styles {
                    push_styles(&mut data.blocks, l, &styles);
                }
                for (key, body) in editable::placed_blocks(&guid, corners, size, filters) {
                    push_block(&mut data.blocks, key, &body);
                }
            }
        }
        if !data.blocks.is_empty() {
            extra.push(ExtraBlock { key: format!("{LAYER_KEY}{}", l.id.0), data: data.pack() });
        }
    }
    if !linked.is_empty() {
        extra.push(ExtraBlock { key: GLOBAL_KEY.to_owned(), data: linked });
    }
    let mut layers = state.layer_tree();
    insert_adjustments(&mut layers, &adjustments);
    Ok(Plan { state, layers, masks, extra })
}

/// 沒有子圖層的穿透群組,沒有自己的遮罩。
fn is_adjustment_layer(st: &State, i: usize) -> bool {
    let l = &st.layers[i];
    l.kind == LayerKind::Group && st.subtree_len(i) == 1 && l.blend == BlendMode::PassThrough && l.mask.is_none()
}

/// 清單由上到下:群組的調整放在子圖層最上面,一般圖層的放在它上面並剪裁。
fn insert_adjustments(list: &mut Vec<LayerInfo>, found: &HashMap<LayerId, Vec<(LayerId, &'static str, EffectInfo)>>) {
    let mut i = 0;
    while i < list.len() {
        insert_adjustments(&mut list[i].children, found);
        let Some(above) = found.get(&list[i].id) else {
            i += 1;
            continue;
        };
        if let [(id, _, e)] = &above[..]
            && *id == list[i].id
        {
            let info = &mut list[i];
            (info.kind, info.blend) = (LayerKind::Raster, BlendMode::Normal);
            (info.has_mask, info.mask_apply) = (e.mask.is_some(), true);
            info.flags.clip_to_backdrop = false;
            info.effects.clear();
            i += 1;
            continue;
        }
        let group = list[i].kind == LayerKind::Group;
        let new: Vec<LayerInfo> = above
            .iter()
            .rev()
            .map(|(id, name, e)| {
                let mut info = list[i].clone();
                (info.id, info.name, info.kind, info.children) = (*id, (*name).to_owned(), LayerKind::Raster, Vec::new());
                (info.visible, info.opacity, info.blend) = (e.enabled, e.opacity, e.mode.unwrap_or(BlendMode::Normal));
                info.flags.clip_to_backdrop = !group;
                (info.has_mask, info.mask_apply) = (e.mask.is_some(), true);
                info.effects.clear();
                info
            })
            .collect();
        let count = new.len();
        if group {
            list[i].children.splice(0..0, new);
            i += 1;
        } else {
            list.splice(i..i, new);
            i += count + 1;
        }
    }
}


/// `[from, to)` 是同一層的圖層。`keep` 裡的圖層寫成可編輯資料:像素不套濾鏡。
fn walk(st: &State, from: usize, to: usize, keep: &[LayerId], out: &mut Vec<Layer>) {
    let mut i = from;
    while i < to {
        let n = st.subtree_len(i);
        let l = &st.layers[i];
        if reaches_backdrop(st, i, keep) {
            out.push(collapsed(st, i, to));
            return;
        }
        let editable = keep.contains(&l.id);
        if l.kind == LayerKind::Group && l.has_effects() && !editable {
            let mut merged = st.project_group(i, n, true);
            (merged.kind, merged.parent, merged.has_alpha) = (LayerKind::Raster, l.parent, true);
            out.push(merged);
        } else if editable {
            let mut plain = l.clone();
            plain.effects.clear();
            plain.effected = None;
            out.push(plain);
            if l.kind == LayerKind::Group {
                walk(st, i + 1, i + n, keep, out);
            }
        } else if l.kind != LayerKind::Group {
            out.push(layer(l));
        } else {
            out.push(l.clone());
            walk(st, i + 1, i + n, keep, out);
        }
        i += n;
    }
}

/// 索引 `i` 是看得見的穿透群組,而且它(或經由穿透群組相連的子群組)的濾鏡改得到群組下方的像素。
/// 條件和 `State::project_range` 直接套用在累加結果上的那一支相同。
fn reaches_backdrop(st: &State, i: usize, keep: &[LayerId]) -> bool {
    let l = &st.layers[i];
    if l.kind != LayerKind::Group || l.blend != BlendMode::PassThrough || !l.visible || l.opacity <= 0.0 {
        return false;
    }
    if l.has_effects() && !keep.contains(&l.id) {
        return !st.format.is_float() && l.mask.is_none() && adjusts_backdrop(l);
    }
    let end = i + st.subtree_len(i);
    let mut child = i + 1;
    while child < end {
        if reaches_backdrop(st, child, keep) {
            return true;
        }
        child += st.subtree_len(child);
    }
    false
}

/// `[from, to)` 合成成一個畫布大小的圖層。
fn collapsed(st: &State, from: usize, to: usize) -> Layer {
    let top = &st.layers[from];
    let mut alone = st.clone();
    (alone.selection, alone.quick_mask) = (None, false);
    alone.channels.clear();
    alone.layers = st.layers[from..to].to_vec();
    for l in &mut alone.layers {
        if l.parent == top.parent {
            l.parent = None;
        }
    }
    let flat = crate::flatten_stored(&alone);
    let mut out = Layer::new(top.id, top.name.clone(), st.size).with_format(st.format, st.light());
    crate::imgxform::set_pixels(&mut out, st.size, &flat.data);
    out.parent = top.parent;
    out
}

/// 一般圖層:換成套完濾鏡的像素。不裁切的濾鏡會讓圖層長大(有遮罩的圖層不會長,見 `apply::effect_steps`)。
fn layer(l: &Layer) -> Layer {
    let mut out = l.clone();
    let effected = out.effected.take();
    out.effects.clear();
    let Some(e) = effected else { return out };
    let rect = e.grow.around(l.doc_rect());
    out.tiles = e.tiles.clone();
    out.has_alpha = true;
    if e.mask.is_some() {
        out.mask = None;
    }
    (out.offset, out.size) = (Point { x: rect.x, y: rect.y }, Size { w: rect.w, h: rect.h });
    out.generation = crate::state::next_gen();
    out
}

/// 線性精度的整數像素(RGBA8 / RGBA16,小端)換成 sRGB 編碼值;PSD 的圖層一律當編碼值讀。Alpha 不變。
pub(crate) fn encode_linear(mut p: PixelBuffer) -> PixelBuffer {
    let encode = |v: f32| crate::fcomp::encode(v).clamp(0.0, 1.0);
    match p.format.precision {
        Precision::U8 => {
            for px in p.data.chunks_exact_mut(4) {
                for v in &mut px[..3] {
                    *v = (encode(*v as f32 / 255.0) * 255.0 + 0.5) as u8;
                }
            }
        }
        Precision::U16 => {
            for px in p.data.chunks_exact_mut(8) {
                for v in px[..6].chunks_exact_mut(2) {
                    let e = encode(u16::from_le_bytes([v[0], v[1]]) as f32 / 65535.0);
                    v.copy_from_slice(&((e * 65535.0 + 0.5) as u16).to_le_bytes());
                }
            }
        }
        _ => {}
    }
    p
}
