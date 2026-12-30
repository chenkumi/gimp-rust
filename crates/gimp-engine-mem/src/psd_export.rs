// SPDX-License-Identifier: GPL-3.0-or-later
//! PSD / PSB 匯出前把非破壞性濾鏡烘進像素。PSD 放不下任意的濾鏡;GIMP 的 PSD 匯出沒有宣告
//! `GIMP_EXPORT_CAN_HANDLE_LAYER_EFFECTS`,libgimp 會先併入(`gimpexportoptions.c` 的 `export_merge_layer_effects`)。
//! 只改匯出用的那一份狀態,開著的文件不變。
//!
//! 和 GIMP 不同:GIMP 只併入非群組圖層,群組上的濾鏡(包括讀 PSD 時由調整圖層轉成的)會遺失。這裡:
//! - 有濾鏡的群組整組寫成一個點陣圖層;
//! - 穿透群組上作用到下方的調整無法只靠那一組表達,連同同一個隔離範圍內它下面的圖層一起寫成一個畫布大小的圖層
//!   (畫布外的像素不保留)。

use gimp_engine::extension::PixelBuffer;
use gimp_engine::{BlendMode, LayerKind, Point, Precision, Size};

use crate::group::adjusts_backdrop;
use crate::state::{Layer, State};

/// 匯出用的狀態:圖層清單裡沒有任何啟用中的濾鏡,像素是套完濾鏡的結果。
pub(crate) fn baked(st: &State) -> State {
    let mut out = st.clone();
    out.layers.clear();
    walk(st, 0, st.layers.len(), &mut out.layers);
    out
}

/// `[from, to)` 是同一層的圖層。
fn walk(st: &State, from: usize, to: usize, out: &mut Vec<Layer>) {
    let mut i = from;
    while i < to {
        let n = st.subtree_len(i);
        let l = &st.layers[i];
        if reaches_backdrop(st, i) {
            out.push(collapsed(st, i, to));
            return;
        }
        if l.kind != LayerKind::Group {
            out.push(layer(l));
        } else if l.has_effects() {
            let mut merged = st.project_group(i, n, true);
            (merged.kind, merged.parent, merged.has_alpha) = (LayerKind::Raster, l.parent, true);
            out.push(merged);
        } else {
            out.push(l.clone());
            walk(st, i + 1, i + n, out);
        }
        i += n;
    }
}

/// 索引 `i` 是看得見的穿透群組,而且它(或經由穿透群組相連的子群組)的濾鏡改得到群組下方的像素。
/// 條件和 `State::project_range` 直接套用在累加結果上的那一支相同。
fn reaches_backdrop(st: &State, i: usize) -> bool {
    let l = &st.layers[i];
    if l.kind != LayerKind::Group || l.blend != BlendMode::PassThrough || !l.visible || l.opacity <= 0.0 {
        return false;
    }
    if l.has_effects() {
        return !st.format.is_float() && l.mask.is_none() && adjusts_backdrop(l);
    }
    let end = i + st.subtree_len(i);
    let mut child = i + 1;
    while child < end {
        if reaches_backdrop(st, child) {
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
