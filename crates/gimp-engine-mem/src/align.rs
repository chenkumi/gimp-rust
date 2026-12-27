//! 圖層的對齊與分散。
//!
//! 移植自 GIMP(GPL-3.0-or-later):`app/core/gimpimage-arrange.c` 的 `gimp_image_arrange_objects`、`compute_offset`,
//! 以及 `app/core/gimppickable-auto-shrink.c` 的 `gimp_pickable_auto_shrink` / `gimp_pickable_guess_bgcolor`
//! (「以內容範圍對齊」)。
//!
//! 參考線與路徑也可以是被移動的物件(路徑用錨點的外框)。未對齊:圖層群組用群組的外框,不再往內縮。

use gimp_engine::command::{AlignKind, AlignReference};
use gimp_engine::{DocId, EngineError, GuideId, LayerId, LayerKind, Orientation, PathId, Rect, Result};

use crate::clone::{perceptual, read};
use crate::state::{Layer, State};

/// `R'G'B'A u8` 的像素。
fn pixel(layer: &Layer, x: i32, y: i32) -> [u8; 4] {
    let mut raw = [0; 16];
    read(layer, x, y, &mut raw[..layer.bpp]);
    perceptual(&raw[..layer.bpp], layer.raw).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// 去掉四周透明(或與角落同色)的部分後的範圍(圖層座標);縮不了或整張都是背景時回傳整個圖層。
fn auto_shrink(layer: &Layer) -> Rect {
    let full = layer.local_rect();
    if full.is_empty() {
        return full;
    }
    let (r, b) = (full.w as i32 - 1, full.h as i32 - 1);
    let corners = [pixel(layer, 0, 0), pixel(layer, 0, b), pixel(layer, r, 0), pixel(layer, r, b)];
    let [c0, c1, c2, c3] = corners;
    let clear = |p: [u8; 4]| p[3] == 0;
    // 兩個相鄰的角落透明 → 縮掉透明;否則兩個角落同色 → 縮掉那個顏色。
    let background = if (clear(c0) && clear(c1)) || (clear(c0) && clear(c2)) || (clear(c1) && clear(c3)) || (clear(c2) && clear(c3)) {
        None
    } else if c0 == c1 || c0 == c2 {
        Some(c0)
    } else if c3 == c2 || c3 == c1 {
        Some(c3)
    } else {
        return full;
    };
    let content = |x: i32, y: i32| {
        let p = pixel(layer, x, y);
        background.map_or(!clear(p), |bg| p != bg)
    };
    let row = |y: i32| (0..full.w as i32).any(|x| content(x, y));
    let Some(top) = (0..full.h as i32).find(|&y| row(y)) else { return full };
    let bottom = (top..full.h as i32).rev().find(|&y| row(y)).unwrap_or(top);
    let column = |x: i32| (top..=bottom).any(|y| content(x, y));
    let left = (0..full.w as i32).find(|&x| column(x)).unwrap_or(0);
    let right = (left..full.w as i32).rev().find(|&x| column(x)).unwrap_or(left);
    Rect::new(left, top, (right - left + 1) as u32, (bottom - top + 1) as u32)
}

/// 文件座標的範圍。
fn bounds(st: &State, doc: DocId, id: LayerId, contents: bool) -> Result<Rect> {
    let layer = st.layer(id).ok_or(EngineError::LayerNotFound(doc, id))?;
    let outer = layer.doc_rect();
    if !contents || layer.kind == LayerKind::Group {
        return Ok(outer);
    }
    let inner = auto_shrink(layer);
    Ok(Rect::new(outer.x + inner.x, outer.y + inner.y, inner.w, inner.h))
}

/// 要對齊或分散的物件。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Item {
    Layer(LayerId),
    Guide(GuideId),
    Path(PathId),
}

fn item_bounds(st: &State, doc: DocId, item: Item, contents: bool) -> Result<Rect> {
    match item {
        Item::Layer(id) => bounds(st, doc, id, contents),
        Item::Guide(id) => {
            let g = st.guides.iter().find(|g| g.id == id).ok_or_else(|| EngineError::NotAllowed("there is no such guide".into()))?;
            Ok(match g.orientation {
                Orientation::Vertical => Rect::new(g.position, 0, 0, 0),
                Orientation::Horizontal => Rect::new(0, g.position, 0, 0),
            })
        }
        Item::Path(id) => {
            let path = st.paths.iter().find(|p| p.id == id).ok_or_else(|| EngineError::NotAllowed("the path does not exist".into()))?;
            let points = || path.strokes.iter().flat_map(|s| &s.nodes).map(|n| n.pos);
            let min = |f: fn((f32, f32)) -> f32| points().map(f).fold(f32::MAX, f32::min).floor() as i32;
            let max = |f: fn((f32, f32)) -> f32| points().map(f).fold(f32::MIN, f32::max).ceil() as i32;
            if points().next().is_none() {
                return Err(EngineError::NotAllowed("the path is empty".into()));
            }
            let (x, y) = (min(|p| p.0), min(|p| p.1));
            Ok(Rect::new(x, y, (max(|p| p.0) - x).max(0) as u32, (max(|p| p.1) - y).max(0) as u32))
        }
    }
}

/// 每個要移動的物件與它的位移。
pub(crate) fn translations(
    st: &State,
    doc: DocId,
    wanted: &[Item],
    kind: AlignKind,
    reference: AlignReference,
    anchor: (f32, f32),
    contents: bool,
) -> Result<Vec<(Item, i32, i32)>> {
    use AlignKind as K;
    // 祖先也在清單裡的圖層不另外移動(跟著群組走)。
    let inside_listed = |id: LayerId| {
        let mut up = st.layer(id).and_then(|l| l.parent);
        while let Some(p) = up {
            if wanted.contains(&Item::Layer(p)) {
                return true;
            }
            up = st.layer(p).and_then(|l| l.parent);
        }
        false
    };
    let mut ids: Vec<Item> = Vec::new();
    for &item in wanted {
        if !ids.contains(&item) && !matches!(item, Item::Layer(id) if inside_listed(id)) {
            ids.push(item);
        }
    }
    ids.reverse();
    let horizontal = matches!(kind, K::Left | K::HCenter | K::Right | K::DistributeHorizontally | K::HorizontalGap);
    let distribute = matches!(kind, K::DistributeHorizontally | K::DistributeVertically | K::HorizontalGap | K::VerticalGap);
    let gap = matches!(kind, K::HorizontalGap | K::VerticalGap);
        // 等間距分散不看錨點。
    let anchor = if gap { (0.0, 0.0) } else { anchor };
    let along = |r: Rect, (ax, ay): (f32, f32)| {
        if horizontal { (r.x as f64 + r.w as f64 * ax as f64) as i32 } else { (r.y as f64 + r.h as f64 * ay as f64) as i32 }
    };
    let length = |r: Rect| if horizontal { r.w as i32 } else { r.h as i32 };
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        // 參考線只沿自己的方向移動。
        if let Item::Guide(g) = id
            && st.guides.iter().any(|o| o.id == g && (o.orientation == Orientation::Vertical) != horizontal)
        {
            continue;
        }
        let r = item_bounds(st, doc, id, contents)?;
        items.push((id, along(r, anchor), length(r)));
    }
    items.sort_by_key(|i| i.1);
    if (distribute && items.len() <= 2) || items.is_empty() {
        return Ok(Vec::new());
    }
    let round = |v: f64| (v + 0.5).floor() as i32;
    let by = |id: Item, d: i32| if horizontal { (id, d, 0) } else { (id, 0, d) };

    let mut out = Vec::new();
    if distribute {
        let (first, last) = (items[0], items[items.len() - 1]);
        let mut span = (last.1 - first.1) as f64;
        let mut z = first.1 as f64;
        if gap {
            span -= items[..items.len() - 1].iter().map(|i| i.2 as f64).sum::<f64>();
            z += first.2 as f64;
        }
        let step = span / (items.len() - 1) as f64;
        for (n, &(id, z1, len)) in items[1..items.len() - 1].iter().enumerate() {
            if gap {
                out.push(by(id, round(z + step - z1 as f64)));
                z += step + len as f64;
            } else {
                out.push(by(id, round(z - z1 as f64 + (n + 1) as f64 * step)));
            }
        }
    } else {
        let canvas = Rect::new(0, 0, st.size.w, st.size.h);
        let edge = match kind {
            K::Left | K::Top => 0.0,
            K::HCenter | K::VCenter => 0.5,
            _ => 1.0,
        };
        let target = match reference {
            AlignReference::Guide(id) => {
                let vertical = st.guides.iter().find(|g| g.id == id).map(|g| (g.orientation == Orientation::Vertical, g.position));
                let Some((vertical, position)) = vertical else { return Err(EngineError::NotAllowed("there is no such guide".into())) };
                if vertical != horizontal {
                    return Ok(Vec::new());
                }
                Rect::new(position, position, 0, 0)
            }
            AlignReference::Image => canvas,
            AlignReference::Selection => st.selection.as_ref().map_or(canvas, |s| s.bounds()),
            AlignReference::Layer(id) => bounds(st, doc, id, contents)?,
        };
        let z0 = along(target, (edge, edge));
        out.extend(items.iter().map(|&(id, z1, _)| by(id, z0 - z1)));
    }
    out.retain(|&(_, x, y)| x != 0 || y != 0);
    Ok(out)
}
