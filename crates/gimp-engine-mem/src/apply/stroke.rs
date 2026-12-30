//! 筆劃的一段:依間距蓋印章(一般、修復、塗抹 / 模糊 / 加深、彩色像素圖)。

use super::*;

/// `again` = 不是新的指標事件,只在目前位置再蓋一個印章(噴槍)。
pub(super) fn stroke_segment(work: &mut Work, samples: &[StrokeSample], doc: DocId, again: bool) -> Result<()> {
    let Some(mut stroke) = work.stroke.take() else {
        return Err(EngineError::NotAllowed("no stroke in progress".into()));
    };
    let sel = work.state.selection.clone();
    let light_doc = work.state.light();
    let format = work.state.format;
    let mut stand_in = stroke.stand_in.take();
    let on_mask = stand_in.is_some();
    // 塗抹的合併取樣要看得到這一筆已經畫上去的部分:留一份狀態,每個印章後把目前圖層同步過去。
    // 合併取樣的修復也一樣:目的地是「目前」的合成(`gimpheal.c` 的 `dest_pickable` = 影像投影)。
    let live = stroke.retouch.as_ref().is_some_and(|r| matches!(r.effect, gimp_engine::command::RetouchEffect::Smudge { sample_merged: true, .. }))
        || stroke.clone.as_ref().is_some_and(|c| c.spec.heal && matches!(c.pixels, crate::clone::Pixels::Merged(_)));
    let mut merged_state = live.then(|| work.state.clone());
    let result = (|| -> Result<()> {
        let layer = match stand_in.as_mut() {
            Some(l) => l,
            None => work.state.layer_mut(stroke.layer).ok_or(EngineError::LayerNotFound(doc, stroke.layer))?,
        };
        let off = layer.offset;
        let mut dirty: Option<Rect> = None;
        // 一個顏色在各種精度下的值:(8 位元, 16 位元, 32 位元浮點, 感知值)。
        let colors = |color: Rgba| {
            let rgba = if on_mask { layermask::gray_u8(color) } else { color_u8_in(format, light_doc, color) };
            let px = color_px(format, light_doc, color);
            let rgba16: [u16; 4] = std::array::from_fn(|c| px.get(c * 2..c * 2 + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]])));
            let rgbaf: [f32; 4] = std::array::from_fn(|c| px.get(c * 4..c * 4 + 4).map_or(0.0, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            (rgba, rgba16, rgbaf, [color.r, color.g, color.b, color.a])
        };
        let base_colors = colors(stroke.brush.color);
        let light = if on_mask { Light::Off } else { light_doc };
        for s in samples {
            let (x, y) = (s.pos.0 - off.x as f32, s.pos.1 - off.y as f32);
            let pressure = s.pressure.clamp(0.0, 1.0);
            if let Some(my) = stroke.mypaint.as_mut() {
                dirty = union(dirty, my.motion(layer, (x, y), s, sel.as_deref()));
                continue;
            }
            if let Some(ink) = stroke.ink.as_mut() {
                dirty = union(dirty, ink.motion(layer, &mut stroke.tiles, (x, y), s, &stroke.brush, sel.as_deref(), light));
                continue;
            }
            // 筆刷管線:每個動作事件選一支筆刷(`gimp_brush_core_pre_paint`);原地不動而管線有「angular」維時不畫。
            if let Some((pipe, state, last)) = stroke.pipe.as_mut() {
                let mut cur = PipeCoords { x: x as f64, y: y as f64, pressure: pressure as f64, ..Default::default() };
                let prev = last.unwrap_or(cur);
                cur.direction = coords_direction(&prev, &cur);
                *last = Some(cur);
                if prev.x == cur.x && prev.y == cur.y && !pipe.wants_null_motion() {
                    continue;
                }
                let before = state.current;
                pipe.select_brush(state, &cur);
                if state.current != before {
                    stroke.stamps = Default::default();
                }
            }
            let motion = match stroke.motion {
                None => crate::dynamics::Motion::begin((x, y), s.time_ms, pressure, s.tilt),
                Some(m) => m.next((x, y), s.time_ms, pressure, s.tilt),
            };
            let mut motion = motion;
            motion.zoom = stroke.brush.view_zoom;
            motion.fade = stroke.brush.fade;
            if let Some(length) = stroke.velocity_over {
                motion.velocity = (motion.distance / length).min(1.0);
            }
            let last = stroke.motion.replace(motion).unwrap_or(motion);
            let dynamics = stroke.brush.dynamics;
            // 動態縮放大小,至少 1 px。
            let size_of = |f: crate::dynamics::Factors| (stroke.brush.size * f.size).max(1.0);
            let spacing = stroke.brush.spacing.max(0.01) as f64;
            // 取點:第一個位置蓋一個印章;之後依 GIMP 的取點算法決定位置(見 `interpolate.rs`)。
            stroke.last_sample = Some(*s);
            let dabs: Vec<((f64, f64), crate::dynamics::Motion)> = match stroke.interp.as_mut() {
                Some(_) if again => vec![((x as f64, y as f64), motion)],
                None => {
                    stroke.interp = Some(Interpolator::begin((x as f64, y as f64)));
                    vec![((x as f64, y as f64), motion)]
                }
                Some(interp) => {
                    let (ax, ay) = stroke.source.axes();
                    let axes = BrushAxes {
                        x: ax,
                        y: ay,
                        scale: size_of(crate::dynamics::factors(dynamics, &motion)) as f64 / stroke.source.max_side() as f64,
                        turns: -(stroke.brush.angle as f64) / 360.0,
                    };
                    let spacing = crate::dynamics::spacing(spacing, &crate::dynamics::factors(dynamics, &motion));
                    let amount = stroke.brush.jitter;
                    let half = (ax.0.hypot(ax.1) * axes.scale, ay.0.hypot(ay.1) * axes.scale);
                    interp.interpolate((x as f64, y as f64), spacing, axes).into_iter().map(|d| {
                        let p = last.lerp(&motion, d.progress as f32);
                        if amount <= 0.0 {
                            return (d.pos, p);
                        }
                        let (dx, dy) = crate::dynamics::jitter(amount, &crate::dynamics::factors(dynamics, &p), &p, half);
                        ((d.pos.0 + dx, d.pos.1 + dy), p)
                    }).collect()
                }
            };
            // 對稱繪畫(`gimp_mirror_update_strokes` / `gimp_mirror_get_transform`):每個印章依序複製到
            // 原位置、水平、垂直、中心對稱的位置;後三個的筆刷變形是 (180°, 反射)、(0°, 反射)、(180°, 不反射)。
            let m = stroke.brush.mirror;
            let (axis_x, axis_y) = (m.x - off.x as f64, m.y - off.y as f64);
            for ((dx, dy), p) in dabs {
                let copies = m.copies((dx, dy), (axis_x, axis_y), (layer.size.w as f64, layer.size.h as f64));
                // 鏡射的編號固定是 0..4(關掉的軸留空)。
                if stroke.stamps.len() < copies.len().max(4) {
                    stroke.stamps.resize_with(copies.len().max(4), || None);
                }
                let f = crate::dynamics::factors(dynamics, &p);
                let (size, turn) = (size_of(f), f.angle * 360.0);
                let hardness = stroke.brush.hardness * f.hardness;
                // `gimpbrushcore.c`:長寬比是 0 時動態用整個範圍的一半(±10),否則當倍數。
                let base_aspect = stroke.brush.aspect_ratio;
                let aspect = f.aspect.map_or(base_aspect, |v| if base_aspect == 0.0 { 10.0 * v } else { base_aspect * v });
                // 顏色輸出:每個印章取漸層上的一色(`gimp_paintbrush_paint`)。
                let (rgba, rgba16, rgbaf, rgbaf_perceptual) = match (f.color, &stroke.brush.ramp) {
                    (Some(v), Some(ramp)) if !ramp.is_empty() => colors(ramp[(v.clamp(0.0, 1.0) * (ramp.len() - 1) as f32).round() as usize]),
                    _ => base_colors,
                };
                let force = f.force.unwrap_or(stroke.brush.force);
                // 力道是遮罩值的倍數(0.5 = 原遮罩);硬邊遮罩不受影響。
                let push = if stroke.brush.hard { 1.0 } else { 2.0 * force };
                for &(slot, (cx, cy), sym) in &copies {
                    if let Some(e) = stroke.expand.as_mut() {
                        let half = size as f64 / 2.0;
                        let (x1, y1) = ((cx + off.x as f64 - half).floor() as i32, (cy + off.y as f64 - half).floor() as i32);
                        e.dab(x1, y1, x1 + size.ceil() as i32 + 1, y1 + size.ceil() as i32 + 1);
                    }
                    // 視圖反射的筆刷:對稱的角度要反向(`gimp_brush_core_get_angle`)。
                    let sym = if stroke.brush.reflect { (-sym.0, !sym.1) } else { sym };
                    let mut cache = match stroke.stamps[slot].take() {
                        Some((k, b)) if k == (size, turn, hardness, aspect) => (k, b),
                        _ => {
                            let b = &stroke.brush;
                            match &stroke.pipe {
                                // 縮放比用整條管線的長邊,遮罩取目前選到的那支。
                                Some((pipe, state, _)) => {
                                    let current = BrushSource::Bitmap(pipe.brushes[state.current].clone());
                                    ((size, turn, hardness, aspect), StampBrush::with_scale(&current, size as f64 / stroke.source.max_side() as f64, aspect, b.angle - turn, hardness, sym))
                                }
                                None => ((size, turn, hardness, aspect), StampBrush::with_scale(&stroke.source, size as f64 / stroke.source.max_side() as f64, aspect, b.angle - turn, hardness, sym)),
                            }
                        }
                    };
                    let tiles = &mut stroke.tiles;
                    // 仿製的來源:複本跟著鏡射(`disable-transformation` 時只搬位置)。
                    let mirrored = !m.disable_transform && m.tiling.is_none() && m.mandala.is_none();
                    let flip = (mirrored && (slot == 2 || slot == 3), mirrored && (slot == 1 || slot == 3));
                    let doc_at = |x: f64, y: f64| (x as f32 + off.x as f32, y as f32 + off.y as f32);
                    let clone = stroke.clone.as_deref().map(|s| (s, s.map(doc_at(cx, cy), doc_at(dx, dy), flip)));
                    if let Some(r) = stroke.retouch.as_mut() {
                        r.rate_scale = f.rate;
                    }
                    let from_gradient = f.color.is_some() && stroke.brush.ramp.as_ref().is_some_and(|r| !r.is_empty());
                    let done = stroke.retouch.as_mut().map(|r| retouch_stamp(layer, tiles, cx as f32, cy as f32, &mut cache.1, &stroke.brush, sel.as_deref(), rgbaf_perceptual, from_gradient, merged_state.as_ref(), r, slot, f.opacity, push));
                    dirty = union(dirty, match clone {
                        _ if done.is_some() => done.flatten(),
                        Some((s, map)) if s.spec.heal => heal_stamp(layer, cx as f32, cy as f32, &mut cache.1, &stroke.brush, sel.as_deref(), light, s, map, push, merged_state.as_ref()),
                        _ => stamp(layer, tiles, cx as f32, cy as f32, &mut cache.1, &stroke.brush, rgba, rgba16, rgbaf, sel.as_deref(), light, clone, stroke.flow * f.flow, f.opacity, stroke.anti, push),
                    });
                    if let Some(m) = merged_state.as_mut()
                        && let Some(l) = m.layer_mut(stroke.layer) {
                            *l = layer.clone();
                        }
                    stroke.stamps[slot] = Some(cache);
                }
            }
        }
        if let Some(r) = dirty {
            if on_mask {
                let stand = stand_in.as_ref().expect("on_mask");
                if let Some(id) = stroke.channel {
                    let size = work.state.size;
                    let c = work.state.channels.iter_mut().find(|c| c.id == id).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
                    crate::channel::sync(size, c, stand, r);
                } else {
                    let l = work.state.layer_mut(stroke.layer).ok_or(EngineError::LayerNotFound(doc, stroke.layer))?;
                    layermask::sync_tiles(l, stand, r);
                }
            }
            work.mark_dirty(Rect::new(r.x + off.x, r.y + off.y, r.w, r.h));
        }
        Ok(())
    })();
    stroke.stand_in = stand_in;
    work.stroke = Some(stroke);
    result
}

/// 一個修復印章(圖層座標):硬邊遮罩內解方程,軟邊遮罩貼回(`gimp_heal_motion`)。
#[allow(clippy::too_many_arguments)]
fn heal_stamp(
    layer: &mut Layer,
    cx: f32,
    cy: f32,
    brush_mask: &mut StampBrush,
    brush: &BrushSettings,
    sel: Option<&Selection>,
    light: Light,
    sampler: &crate::clone::Sampler,
    map: crate::clone::Map,
    force: f32,
    merged: Option<&crate::state::State>,
) -> Option<Rect> {
    let off = layer.offset;
    let origin = |m: &BrushMask| (cx.floor() as i32 - (m.w >> 1) as i32, cy.floor() as i32 - (m.h >> 1) as i32);
    let soft = brush_mask.mask_at(cx, cy, brush.hard);
    let ((sx, sy), sw, sh, soft) = (origin(soft), soft.w, soft.h, soft.data.clone());
    let area = intersect(Rect::new(sx, sy, sw as u32, sh as u32), layer.local_rect());
    if area.is_empty() {
        return None;
    }
    let hard = brush_mask.mask_at(cx, cy, true);
    let (hx, hy) = origin(hard);
    let inside = |x: i32, y: i32| {
        let (i, j) = (x - hx, y - hy);
        i >= 0 && j >= 0 && (i as usize) < hard.w && (j as usize) < hard.h && hard.data[j as usize * hard.w + i as usize] > 0.0
    };
    let opacity = brush.opacity.clamp(0.0, 1.0);
    let cover = |x: i32, y: i32| (soft[(y - sy) as usize * sw + (x - sx) as usize] * force).min(1.0) * opacity * sel.map_or(255, |s| s.get(x + off.x, y + off.y)) as f32 / 255.0;
    let merged = merged.map(|st| crate::merged_linear(st, Rect::new(area.x + off.x, area.y + off.y, area.w, area.h)));
    crate::clone::heal_dab(layer, sampler, area, map, inside, cover, light, merged.as_deref()).then_some(area)
}

/// 塗抹 / 模糊 / 加深之類的一個印章(圖層座標),見 `retouch.rs`。
#[allow(clippy::too_many_arguments)]
fn retouch_stamp(
    layer: &mut Layer,
    tiles: &mut HashMap<TileCoord, StrokeTile>,
    cx: f32,
    cy: f32,
    brush_mask: &mut StampBrush,
    brush: &BrushSettings,
    sel: Option<&Selection>,
    color: [f32; 4],
    // `color` 來自漸層(色彩動態);否則彩色筆刷用自己的像素圖。
    from_gradient: bool,
    merged: Option<&crate::state::State>,
    state: &mut crate::retouch::Retouch,
    // 對稱的第幾個複本(塗抹的累積緩衝各自獨立)與動態的不透明度倍數。
    slot: usize,
    dynamic_opacity: f32,
    force: f32,
) -> Option<Rect> {
    use gimp_engine::command::RetouchEffect;
    let off = layer.offset;
    let mask = brush_mask.mask_at(cx, cy, brush.hard);
    let (mx, my, mw, data) = (cx.floor() as i32 - (mask.w >> 1) as i32, cy.floor() as i32 - (mask.h >> 1) as i32, mask.w, mask.data.clone());
    let area = intersect(Rect::new(mx, my, mw as u32, mask.h as u32), layer.local_rect());
    if area.is_empty() {
        return None;
    }
    let cover = |x: i32, y: i32| (data[(y - my) as usize * mw + (x - mx) as usize] * force).min(1.0) * sel.map_or(255, |s| s.get(x + off.x, y + off.y)) as f32 / 255.0;
    // 只有加深 / 加亮有 constant 模式(`gimp_dodge_burn_motion` 依 `application_mode` 選來源)。
    let constant = !brush.incremental && matches!(state.effect, RetouchEffect::Dodge { .. } | RetouchEffect::Burn { .. });
    let merged = merged.map(|st| crate::merged_linear(st, Rect::new(area.x + off.x, area.y + off.y, area.w, area.h)));
    // 塗抹的 flow 混入什麼顏色(`gimp_smudge_motion`):漸層色、彩色筆刷的像素圖、前景色,依序。
    let pixmap = (!from_gradient && matches!(state.effect, RetouchEffect::Smudge { .. })).then(|| brush_mask.pixmap()).flatten();
    let ul = pixmap.as_ref().map(|p| pixmap_origin(p, cx, cy));
    let paint = |x: i32, y: i32| match (&pixmap, ul) {
        (Some(p), Some(ul)) => pixmap_at(p, ul, x, y),
        _ => color,
    };
    crate::retouch::dab(layer, state, slot, area, (cx, cy), brush.size, paint, merged.as_deref(), (brush.opacity * dynamic_opacity).clamp(0.0, 1.0), cover, constant.then_some(tiles));
    Some(area)
}

/// 彩色像素圖的左上角(`gimp_brush_core_color_area_with_pixmap`)。
fn pixmap_origin(p: &MaskU8, cx: f32, cy: f32) -> (i32, i32) {
    let adjust = |n: usize, c: f32| if n.is_multiple_of(2) { (c + 0.5) as i32 - c.floor() as i32 } else { 0 };
    (cx.floor() as i32 - (p.w >> 1) as i32 + adjust(p.w, cx), cy.floor() as i32 - (p.h >> 1) as i32 + adjust(p.h, cy))
}

/// 像素圖在 `(x, y)` 的顏色(感知值,不透明);超出處取最近的邊緣像素。
fn pixmap_at(p: &MaskU8, (ux, uy): (i32, i32), x: i32, y: i32) -> [f32; 4] {
    let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
    let o = (py * p.w + px) * 3;
    let v = |c: usize| p.data[o + c] as f32 / 255.0;
    [v(0), v(1), v(2), 1.0]
}

/// 蓋一個印章(圖層座標),回傳受影響的矩形(圖層座標)。
///
/// 位置 = `floor(座標) − 遮罩寬 / 2`(`gimp_brush_core_paste_canvas`),遮罩是依座標小數部分取樣的
/// 子像素版本(鉛筆則是硬邊版本)。
#[allow(clippy::too_many_arguments)]
fn stamp(
    layer: &mut Layer,
    tiles: &mut HashMap<TileCoord, StrokeTile>,
    cx: f32,
    cy: f32,
    brush_mask: &mut StampBrush,
    brush: &BrushSettings,
    rgba: [u8; 4],
    rgba16: [u16; 4],
    rgbaf: [f32; 4],
    sel: Option<&Selection>,
    light: Light,
    clone: Option<(&crate::clone::Sampler, crate::clone::Map)>,
    flow: f32,
    // 動態不透明度:constant 模式下是覆蓋率的上限(`combine_paint_mask_to_canvas_mask`)。
    dyn_opacity: f32,
    anti: bool,
    // 力道:遮罩值的倍數(結果限制在 1)。
    force: f32,
) -> Option<Rect> {
    let off = layer.offset;
    let bpp = layer.bpp;
    let deep = layer.bpp == 8;
    let float = layer.bpp == 16;
    // 彩色筆刷:顏色取自變形後的像素圖(`gimp_brush_core_color_area_with_pixmap`),左上角是 `floor(座標) − 寬 / 2`,
    // 偶數邊長再加 `ROUND(座標) − floor(座標)`。遮罩之外、像素圖之外的地方 GIMP 不複製(沿用緩衝的舊內容),
    // 這裡取最近的邊緣像素。像素圖一律用 incremental(`gimp_paintbrush_real_get_paint_params`)。
    let pixmap = brush_mask.pixmap();
    let ul = pixmap.as_ref().map(|p| pixmap_origin(p, cx, cy));
    let mask: &BrushMask = brush_mask.mask_at(cx, cy, brush.hard);
    let (mx, my) = (cx.floor() as i32 - (mask.w >> 1) as i32, cy.floor() as i32 - (mask.h >> 1) as i32);
    let bounds = intersect(Rect::new(mx, my, mask.w as u32, mask.h as u32), layer.local_rect());
    if bounds.is_empty() {
        return None;
    }
    // 整筆的不透明度(前景色本身的 alpha 也算在內;彩色筆刷沒有前景色)。
    let color_alpha = if float { rgbaf[3] } else if deep { rgba16[3] as f32 / 65535.0 } else { rgba[3] as f32 / 255.0 };
    let opacity = brush.opacity.clamp(0.0, 1.0) * if pixmap.is_some() || clone.is_some() { 1.0 } else { color_alpha };
    let incremental = brush.incremental || (pixmap.is_some() && clone.is_none());
    for coord in Layer::coords_in(bounds) {
        let tr = Layer::tile_rect(coord);
        let part = intersect(bounds, tr);
        // 第一次碰到這個分塊時,在寫入前留下原始內容。
        let stroke_tile = tiles.entry(coord).or_insert_with(|| StrokeTile {
            original: layer.tiles.get(&coord).cloned(),
            mask: vec![0; (STORE_TILE * STORE_TILE) as usize],
        });
        let tile = layer.tile_for_write(coord);
        let mut dice = crate::blend::Dice::default();
        for y in part.y..part.y + part.h as i32 {
            for x in part.x..part.x + part.w as i32 {
                let cov = (mask.data[(y - my) as usize * mask.w + (x - mx) as usize] * force).min(1.0) * flow;
                if cov <= 0.0 {
                    continue;
                }
                // 選取遮罩限制整筆的結果(0 = 完全不畫),不是每個印章的覆蓋率。
                let m = sel.map_or(255, |s| s.get(x + off.x, y + off.y));
                if m == 0 {
                    continue;
                }
                // 仿製:超出來源的像素不畫,也不累積覆蓋率。來源的 Alpha 乘進覆蓋率。
                let cloned = match clone {
                    Some((s, map)) => match s.get_mapped(map, x + off.x, y + off.y, bpp, light) {
                        Some(px) => Some(px),
                        None => continue,
                    },
                    None => None,
                };
                let k = ((y - tr.y) * STORE_TILE as i32 + (x - tr.x)) as usize;
                // 繪圖模式:三種深度同一條路(`mode.rs`)。覆蓋率的累積方式與下面相同。
                if brush.mode != PaintMode::Normal && !brush.erase {
                    let px = |t: &[u8]| crate::mode::read(light, &t[k * bpp..k * bpp + bpp]);
                    let (covered, old) = if incremental {
                        (cov * dyn_opacity, px(tile))
                    } else {
                        let before = stroke_tile.mask[k] as f32 / 65535.0;
                        let covered = accumulate(before, cov, dyn_opacity);
                        stroke_tile.mask[k] = (covered * 65535.0 + 0.5) as u16;
                        (covered, stroke_tile.original.as_ref().map_or([0.0; 4], |t| px(t)))
                    };
                    let src = match (cloned.as_ref(), &pixmap, ul) {
                        (Some(px), ..) => crate::mode::read(light, &px[..bpp]),
                        (None, Some(p), Some((ux, uy))) => {
                            let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
                            let o = (py * p.w + px) * 3;
                            let v = |c: usize| if light.on() { crate::fcomp::decode(p.data[o + c] as f32 / 255.0) } else { p.data[o + c] as f32 / 255.0 };
                            [v(0), v(1), v(2), 1.0]
                        }
                        _ if float => rgbaf,
                        _ if deep => crate::mode::read(light, &rgba16.map(u16::to_le_bytes).concat()),
                        _ => crate::mode::read(light, &rgba),
                    };
                    let a = covered * opacity * (m as f32 / 255.0) * cloned.as_ref().map_or(1.0, |_| src[3]);
                    let roll = brush.mode.blend().map_or(0, |m| dice.roll(m, x, y));
                    crate::mode::paint(brush.mode, light, &mut tile[k * bpp..k * bpp + bpp], old, src, a, roll);
                    continue;
                }
                if float {
                    // 32 位元浮點:同一套算式,線性、非預乘的 f32(只在線性光合成,`NewDocument` 保證)。
                    let rd = |t: &[u8]| -> [f32; 4] { std::array::from_fn(|c| f32::from_le_bytes([t[k * 16 + c * 4], t[k * 16 + c * 4 + 1], t[k * 16 + c * 4 + 2], t[k * 16 + c * 4 + 3]])) };
                    let (covered, old) = if incremental {
                        (cov * dyn_opacity, rd(tile))
                    } else {
                        let before = stroke_tile.mask[k] as f32 / 65535.0;
                        let covered = accumulate(before, cov, dyn_opacity);
                        stroke_tile.mask[k] = (covered * 65535.0 + 0.5) as u16;
                        (covered, stroke_tile.original.as_ref().map_or([0.0; 4], |t| rd(t)))
                    };
                    let f = |px: &[u8; 16], c: usize| f32::from_le_bytes([px[c * 4], px[c * 4 + 1], px[c * 4 + 2], px[c * 4 + 3]]);
                    let a = covered * opacity * (m as f32 / 255.0) * cloned.as_ref().map_or(1.0, |px| f(px, 3));
                    let da = old[3];
                    let src: [f32; 4] = match (&pixmap, ul) {
                        _ if cloned.is_some() => std::array::from_fn(|c| f(cloned.as_ref().unwrap(), c)),
                        (Some(p), Some((ux, uy))) => {
                            let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
                            let o = (py * p.w + px) * 3;
                            [0, 1, 2].map(|c| crate::fcomp::decode(p.data[o + c] as f32 / 255.0)).into_iter().chain([1.0]).collect::<Vec<_>>().try_into().unwrap()
                        }
                        _ => rgbaf,
                    };
                    let mut out = old;
                    if brush.erase {
                        out[3] = if anti { da + (1.0 - da) * a } else { da * (1.0 - a) };
                    } else if a > 0.0 {
                        let oa = a + da * (1.0 - a);
                        for c in 0..3 {
                            out[c] = (src[c] * a + old[c] * da * (1.0 - a)) / oa.max(1e-6);
                        }
                        out[3] = oa;
                    }
                    for c in 0..4 {
                        tile[k * 16 + c * 4..k * 16 + c * 4 + 4].copy_from_slice(&out[c].to_le_bytes());
                    }
                    continue;
                }
                if deep {
                    // 16 位元:同一套算式,顏色與 alpha 用 16 位元;只在線性光合成(`NewDocument` 保證)。
                    let rd = |t: &[u8]| -> [u16; 4] { std::array::from_fn(|c| u16::from_le_bytes([t[k * 8 + c * 2], t[k * 8 + c * 2 + 1]])) };
                    let (covered, old) = if incremental {
                        (cov * dyn_opacity, rd(tile))
                    } else {
                        let before = stroke_tile.mask[k] as f32 / 65535.0;
                        let covered = accumulate(before, cov, dyn_opacity);
                        stroke_tile.mask[k] = (covered * 65535.0 + 0.5) as u16;
                        (covered, stroke_tile.original.as_ref().map_or([0; 4], |t| rd(t)))
                    };
                    let w = |px: &[u8; 16], c: usize| u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]);
                    let a = covered * opacity * (m as f32 / 255.0) * cloned.as_ref().map_or(1.0, |px| w(px, 3) as f32 / 65535.0);
                    let da = old[3] as f32 / 65535.0;
                    let src: [u16; 4] = match (&pixmap, ul) {
                        _ if cloned.is_some() => std::array::from_fn(|c| w(cloned.as_ref().unwrap(), c)),
                        (Some(p), Some((ux, uy))) => {
                            let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
                            let o = (py * p.w + px) * 3;
                            [linear::stored16(light, p.data[o]), linear::stored16(light, p.data[o + 1]), linear::stored16(light, p.data[o + 2]), 65535]
                        }
                        _ => rgba16,
                    };
                    let mut out = old;
                    if brush.erase {
                        out[3] = ((if anti { da + (1.0 - da) * a } else { da * (1.0 - a) }) * 65535.0 + 0.5) as u16;
                    } else if a > 0.0 {
                        let oa = a + da * (1.0 - a);
                        for c in 0..3 {
                            out[c] = linear::over_straight16(light, old[c], src[c], a, da, oa);
                        }
                        out[3] = (oa * 65535.0 + 0.5) as u16;
                    }
                    for c in 0..4 {
                        tile[k * 8 + c * 2..k * 8 + c * 2 + 2].copy_from_slice(&out[c].to_le_bytes());
                    }
                    continue;
                }
                let i = k * 4;
                // constant:累積覆蓋率後蓋回下筆前的像素;incremental:直接疊在目前的像素上。
                let (covered, old): (f32, [u8; 4]) = if incremental {
                    (cov * dyn_opacity, [tile[i], tile[i + 1], tile[i + 2], tile[i + 3]])
                } else {
                    let before = stroke_tile.mask[k] as f32 / 65535.0;
                    let covered = accumulate(before, cov, dyn_opacity);
                    stroke_tile.mask[k] = (covered * 65535.0 + 0.5) as u16;
                    (covered, stroke_tile.original.as_ref().map_or([0; 4], |t| [t[i], t[i + 1], t[i + 2], t[i + 3]]))
                };
                let a = covered * opacity * (m as f32 / 255.0) * cloned.as_ref().map_or(1.0, |px| px[3] as f32 / 255.0);
                let da = old[3] as f32 / 255.0;
                let rgba = match (&pixmap, ul) {
                    _ if cloned.is_some() => cloned.as_ref().map(|px| [px[0], px[1], px[2], px[3]]).unwrap(),
                    (Some(p), Some((ux, uy))) => {
                        let (px, py) = ((x - ux).clamp(0, p.w as i32 - 1) as usize, (y - uy).clamp(0, p.h as i32 - 1) as usize);
                        let o = (py * p.w + px) * 3;
                        [linear::stored8(light, p.data[o]), linear::stored8(light, p.data[o + 1]), linear::stored8(light, p.data[o + 2]), 255]
                    }
                    _ => rgba,
                };
                if brush.erase {
                    tile[i + 3] = ((if anti { da + (1.0 - da) * a } else { da * (1.0 - a) }) * 255.0 + 0.5) as u8;
                } else if a > 0.0 {
                    let oa = a + da * (1.0 - a);
                    for c in 0..3 {
                        let dc = old[c] as f32;
                        let sc = rgba[c] as f32;
                        tile[i + c] = if light.on() {
                            linear::over_straight(light, old[c], rgba[c], a, da, oa)
                        } else {
                            ((sc * a + dc * da * (1.0 - a)) / oa.max(1e-6) + 0.5) as u8
                        };
                    }
                    tile[i + 3] = (oa * 255.0 + 0.5) as u8;
                }
            }
        }
    }
    let _ = tile_mut; // 與 state 共用的輔助函式,此處僅確認匯入
    Some(bounds)
}
