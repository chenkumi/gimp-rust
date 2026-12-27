//! 向量圖層(GPL-3.0-or-later)。行為依 `app/path/gimpvectorlayer.c`:`gimp_vector_layer_render`(圖層大小 = 路徑外框加線寬、
//! 位置往外半個線寬、先填色再描邊、不受選取範圍限制)、`_translate`(移動圖層就移動路徑)。
//!
//! 圖層記著畫出像素時用的筆劃、位置與分塊;每個命令之後 [`sync`] 比對:路徑改了就重畫、圖層被移動就移動路徑、像素被其他
//! 命令改過(畫筆、濾鏡……)就點陣化成一般圖層。
//!
//! 未對齊:GIMP 不讓未點陣化的向量圖層被繪製(要先點陣化),這裡直接點陣化(可復原);只有純色,沒有圖樣填色;
//! 只變換圖層(不含路徑)也是點陣化,GIMP 會變換路徑。

use std::collections::HashMap;
use std::sync::Arc;

use gimp_engine::{LayerKind, PathInfo, PathStroke, PixelFormat, Point, Rgba, Size, TileCoord, VectorParams};

use crate::linear::Light;
use crate::state::{Layer, STORE_TILE, State, TileData};

pub struct Vector {
    pub params: Arc<VectorParams>,
    strokes: Vec<PathStroke>,
    rendered: HashMap<TileCoord, TileData>,
    offset: Point,
}

impl Vector {
    fn pixels_kept(&self, tiles: &HashMap<TileCoord, TileData>) -> bool {
        tiles.len() == self.rendered.len() && self.rendered.iter().all(|(k, t)| tiles.get(k).is_some_and(|u| Arc::ptr_eq(t, u)))
    }
}

/// 記下圖層目前的像素是由 `strokes` 畫出的。
pub(crate) fn attach(layer: &mut Layer, params: Arc<VectorParams>, strokes: Vec<PathStroke>) {
    layer.kind = LayerKind::Vector;
    layer.vector = Some(Arc::new(Vector { params, strokes, rendered: layer.tiles.clone(), offset: layer.offset }));
}

/// `gimp_vector_layer_render`。
pub(crate) fn render(layer: &mut Layer, params: Arc<VectorParams>, strokes: Vec<PathStroke>, canvas: Size, format: PixelFormat, light: Light) {
    let width = params.stroke.as_ref().map_or(0.0, |s| s.width.max(0.0));
    let points = strokes.iter().flat_map(PathStroke::flatten);
    let bounds = points.fold(None, |b: Option<(f32, f32, f32, f32)>, p| {
        Some(b.map_or((p.0, p.1, p.0, p.1), |b| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))))
    });
    // 空路徑(或退化成一直線且不描邊)用整張影像大小。
    let (offset, size) = match bounds {
        Some((x0, y0, x1, y1)) if x1 - x0 + width > 0.0 && y1 - y0 + width > 0.0 => {
            let offset = Point { x: (x0 - width / 2.0).floor() as i32, y: (y0 - width / 2.0).floor() as i32 };
            let edge = |far: f32, at: i32| ((far + width / 2.0).ceil() as i32 - at).max(1) as u32;
            (offset, Size { w: edge(x1, offset.x), h: edge(y1, offset.y) })
        }
        _ => (Point { x: 0, y: 0 }, canvas),
    };
    let mut local = strokes.clone();
    for n in local.iter_mut().flat_map(|s| &mut s.nodes) {
        for p in [&mut n.pos, &mut n.handle_in, &mut n.handle_out] {
            *p = (p.0 - offset.x as f32, p.1 - offset.y as f32);
        }
    }
    let fill = params.fill.and_then(|c| Some((c, crate::path::to_selection(size, &local)?)));
    let stroke = params.stroke.as_ref().filter(|s| s.width > 0.0).and_then(|s| Some((s.color, crate::path::stroke_mask(size, &local, s.width, &s.style)?)));
    (layer.offset, layer.size) = (offset, size);
    layer.tiles.clear();
    let bpp = layer.bpp;
    for y in 0..size.h as i32 {
        for x in 0..size.w as i32 {
            // 描邊疊在填色上(非預乘 source-over)。
            let mut acc = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
            let patterns = [params.fill_pattern.as_deref(), params.stroke.as_ref().and_then(|s| s.style.pattern.as_deref())];
            let parts = fill.iter().zip([patterns[0]]).chain(stroke.iter().zip([patterns[1]]));
            for ((c, mask), pattern) in parts {
                // 圖樣對齊影像原點平鋪。
                let c = pattern.map_or(*c, |p| {
                    let [r, g, b, a] = p.at((x + offset.x).rem_euclid(p.w as i32), (y + offset.y).rem_euclid(p.h as i32)).map(|v| v as f32 / 255.0);
                    Rgba { r, g, b, a }
                });
                let a = c.a * mask.get(x, y) as f32 / 255.0;
                if a <= 0.0 {
                    continue;
                }
                let out = a + acc.a * (1.0 - a);
                let mix = |s: f32, d: f32| (s * a + d * acc.a * (1.0 - a)) / out;
                acc = Rgba { r: mix(c.r, acc.r), g: mix(c.g, acc.g), b: mix(c.b, acc.b), a: out };
            }
            if acc.a <= 0.0 {
                continue;
            }
            let px = crate::apply::color_px(format, light, acc);
            let t = STORE_TILE as i32;
            let at = ((y % t) * t + x % t) as usize * bpp;
            layer.tile_for_write(TileCoord { tx: x / t, ty: y / t })[at..at + bpp].copy_from_slice(&px);
        }
    }
    attach(layer, params, strokes);
}

fn find(paths: &[PathInfo], params: &VectorParams) -> Option<usize> {
    paths.iter().position(|p| p.id == params.path)
}

/// 命令之後讓向量圖層和路徑一致;有改動時回傳改動前後的矩形。
pub(crate) fn sync(state: &mut State) -> Vec<gimp_engine::Rect> {
    // 先處理被移動的圖層:把它的路徑移過去,之後同一路徑的圖層一起重畫。
    for i in 0..state.layers.len() {
        let l = &state.layers[i];
        let Some(v) = l.vector.clone() else { continue };
        let Some(p) = find(&state.paths, &v.params) else { continue };
        if l.offset == v.offset || state.paths[p].strokes != v.strokes || !v.pixels_kept(&l.tiles) {
            continue;
        }
        let (dx, dy) = ((l.offset.x - v.offset.x) as f32, (l.offset.y - v.offset.y) as f32);
        crate::path::map_all(&mut state.paths[p..=p], |q| (q.0 + dx, q.1 + dy));
        let strokes = state.paths[p].strokes.clone();
        state.layers[i].vector = Some(Arc::new(Vector { params: v.params.clone(), strokes, rendered: v.rendered.clone(), offset: state.layers[i].offset }));
    }
    let mut dirty = Vec::new();
    let (canvas, format, light) = (state.size, state.format, state.light());
    for i in 0..state.layers.len() {
        let l = &state.layers[i];
        let Some(v) = l.vector.clone() else { continue };
        let strokes = find(&state.paths, &v.params).map(|p| state.paths[p].strokes.clone());
        match strokes {
            Some(s) if s != v.strokes => {
                let l = &mut state.layers[i];
                dirty.push(l.doc_rect());
                l.generation = crate::state::next_gen();
                render(l, v.params.clone(), s, canvas, format, light);
                dirty.push(l.doc_rect());
            }
            Some(_) if v.pixels_kept(&l.tiles) => {}
            // 路徑刪掉了,或像素被改過。
            _ => {
                let l = &mut state.layers[i];
                (l.kind, l.vector) = (LayerKind::Raster, None);
                dirty.push(l.doc_rect());
            }
        }
    }
    dirty
}
