//! `apply_inner` 的一部分:填色與筆劃。

use super::*;

pub(super) fn apply(work: &mut Work, cmd: Command, env: &Env<'_>) -> Result<()> {
    match cmd {
        Command::BucketFill { layer, at, also, color, opacity, options, mode, border, .. } => {
            work.layer(layer, env.doc)?;
            let mut px = color_px(work.state.format, work.state.light(), color);
            // alpha 是每像素最後的 1 個(8 位元)或 2 個(16 位元)位元組。
            let opacity = opacity.clamp(0.0, 1.0);
            if px.len() == 16 {
                let a = f32::from_le_bytes([px[12], px[13], px[14], px[15]]) * opacity;
                px[12..16].copy_from_slice(&a.to_le_bytes());
            } else if px.len() == 8 {
                let a = (u16::from_le_bytes([px[6], px[7]]) as f32 * opacity + 0.5) as u16;
                px[6..8].copy_from_slice(&a.to_le_bytes());
            } else {
                px[3] = (px[3] as f32 * opacity + 0.5) as u8;
            }
            let stroked = stroked_fill(work, env, layer, at, &also, Some(&px), &options, border)?;
            if let Some(changed) = crate::bucket::fill_with(&mut work.state, layer, at, &also, crate::bucket::Source::Color(&px), &options, mode, stroked)? {
                work.mark_dirty(changed);
            }
        }
        Command::PatternFill { layer, at, also, pattern, opacity, options, mode, border, .. } => {
            let bpp = work.layer(layer, env.doc)?.bpp;
            let (format, light) = (work.state.format, work.state.light());
            let mut table = Vec::with_capacity(pattern.w as usize * pattern.h as usize * bpp);
            for p in pattern.rgba.chunks_exact(4) {
                let c = Rgba { r: p[0] as f32 / 255.0, g: p[1] as f32 / 255.0, b: p[2] as f32 / 255.0, a: p[3] as f32 / 255.0 * opacity.clamp(0.0, 1.0) };
                table.extend(color_px(format, light, c));
            }
            let source = crate::bucket::Source::Pattern { w: pattern.w, h: pattern.h, table: &table };
            let stroked = stroked_fill(work, env, layer, at, &also, None, &options, border)?;
            if let Some(changed) = crate::bucket::fill_with(&mut work.state, layer, at, &also, source, &options, mode, stroked)? {
                work.mark_dirty(changed);
            }
        }
        Command::Gradient { layer, gradient, start, end, options, fg, bg, opacity, mode, .. } => {
            work.layer(layer, env.doc)?;
            if let Some(changed) = crate::gradient::gradient_fill(&mut work.state, layer, &gradient, start, end, &options, fg, bg, opacity, mode)? {
                work.mark_dirty(changed);
            }
        }
        // `gimp_selection_fill`:填的是選取邊界圍住的區域(門檻一半,同 `gimp_channel_boundary`),填色期間選取暫停
        // (`gimp_selection_suspend`),所以半透明的選取邊緣不影響結果。未對齊:只有單色,沒有圖樣與填色對話框。
        Command::FillSelectionOutline { layer, color, doc } => {
            let old = work.state.selection.clone();
            let Some(outline) = old.as_deref().and_then(|s| s.sharpen()) else {
                return Err(EngineError::NotAllowed("there is no selection to fill".into()));
            };
            work.state.selection = Some(std::sync::Arc::new(outline));
            let fill = Command::BucketFill { doc, layer, at: None, also: Vec::new(), color, opacity: 1.0, options: Default::default(), mode: Default::default(), border: None };
            let filled = apply_command(work, fill, env);
            work.state.selection = old;
            filled?;
        }
        Command::Fill { layer, color, .. } => {
            let rect = {
                let l = work.layer(layer, env.doc)?;
                if l.locked {
                    return Err(EngineError::NotAllowed("layer is locked".into()));
                }
                l.doc_rect()
            };
            let sel = work.state.selection.clone();
            let light = work.state.light();
            let px = color_px(work.state.format, work.state.light(), color);
            fill_layer(work.state.layer_mut(layer).expect("checked"), &px, sel.as_deref(), light);
            work.mark_dirty(rect);
        }
        // GIMP 沿選取邊界向量描線(`gimp_drawable_stroke_boundary`,cairo)。這裡取 `Selection::outline` 的封閉迴圈,
        // 與 Stroke Path 共用 `stroke_mask` 的線型(端點、轉角、斜接上限、虛線);邊界貼齊像素邊緣、不做 `gimp_boundary_simplify`,
        // 一律抗鋸齒,不裁在選取範圍內(兩側都畫)。
        Command::StrokeSelection { layer, width, color, style, .. } => {
            let rect = {
                let l = work.layer(layer, env.doc)?;
                if l.locked {
                    return Err(EngineError::NotAllowed("layer is locked".into()));
                }
                l.doc_rect()
            };
            let sel = work.state.selection.clone().ok_or_else(|| EngineError::NotAllowed("there is no selection to stroke".into()))?;
            let strokes: Vec<gimp_engine::PathStroke> = sel
                .outline()
                .iter()
                .map(|l| gimp_engine::PathStroke { nodes: l.iter().map(|p| gimp_engine::PathNode::corner((p.x as f32, p.y as f32))).collect(), closed: true })
                .collect();
            if let Some(band) = crate::path::stroke_mask(work.state.size, &strokes, width as f32, &style) {
                let light = work.state.light();
                let format = work.state.format;
                match &style.pattern {
                    Some(p) => {
                        let table = pattern_table(p, format, light);
                        fill_layer_tiled(work.state.layer_mut(layer).expect("checked"), &table, (p.w, p.h), Some(&band), light);
                    }
                    None => fill_layer(work.state.layer_mut(layer).expect("checked"), &color_px(format, light, color), Some(&band), light),
                }
                work.mark_dirty(rect);
            }
        }
        Command::StrokeBegin { layer, mut brush, .. } => {
            let l = work.layer(layer, env.doc)?;
            let target_channel = work.state.active_channel.and_then(|id| work.state.channels.iter().find(|c| c.id == id));
            if l.locked && target_channel.is_none() {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            if target_channel.is_some_and(|c| c.lock_pixels) {
                return Err(EngineError::NotAllowed("the channel's pixels are locked".into()));
            }
            let channel = target_channel.map(|c| c.id);
            // 編輯目標是遮罩或通道:畫的是灰階值(顏色的亮度 × 顏色的 Alpha),橡皮擦畫黑(0),都用 Normal。
            let stand_in = match target_channel {
                Some(c) => Some(crate::channel::stand_in(work.state.size, c)),
                None => l.mask.as_ref().filter(|m| m.edit).and_then(|_| layermask::stand_in(l)),
            };
            if stand_in.is_some() {
                if brush.erase {
                    brush.color = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
                }
                brush.erase = false;
            }
            // `gimp_eraser_get_paint_params`:沒有 Alpha 色版的圖層上,橡皮擦等於用背景色畫(Normal)。
            else if brush.erase && !l.has_alpha {
                brush.erase = false;
                brush.color = work.background;
            }
            let source = env
                .brushes
                .get(&brush.brush)
                .ok_or_else(|| EngineError::InvalidArgument { name: "brush".into(), reason: format!("unknown brush '{}'", brush.brush) })?;
            let pipe = match &source {
                BrushSource::Pipe(p) => Some((p.clone(), p.new_state(), None)),
                _ => None,
            };
            // Expand layers:只有直接畫在圖層上時(遮罩與通道的替身不擴展)。
            let expand = match brush.expand.filter(|_| stand_in.is_none() && channel.is_none()) {
                Some(rule) => {
                    let original = work.state.layer(layer).expect("checked").doc_rect();
                    let canvas = Rect::new(0, 0, work.state.size.w, work.state.size.h);
                    let (x0, y0) = (original.x.min(0), original.y.min(0));
                    let x1 = (original.x + original.w as i32).max(canvas.w as i32);
                    let y1 = (original.y + original.h as i32).max(canvas.h as i32);
                    resize_to(work, env.doc, layer, Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32), rule.mask_white)?;
                    Some(Expanding { original, wanted: original, canvas, rule })
                }
                None => None,
            };
            work.stroke = Some(Stroke { layer, channel, stand_in, brush, source, interp: None, motion: None, tiles: HashMap::new(), stamps: Default::default(), pipe, clone: None, retouch: None, mypaint: None, ink: None, flow: 1.0, anti: false, last_sample: None, expand, velocity_over: None });
        }
        Command::AirbrushBegin { layer, mut brush, flow, .. } => {
            brush.incremental = false;
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.flow = flow.clamp(0.0, 1.0);
            }
        }
        Command::MyPaintBegin { layer, mut brush, mypaint, .. } => {
            let l = work.layer(layer, env.doc)?;
            if work.state.active_channel.is_some() || l.mask.as_ref().is_some_and(|m| m.edit) {
                return Err(EngineError::NotAllowed("cannot paint a MyPaint brush onto a mask or a channel".into()));
            }
            let has_alpha = l.has_alpha;
            let stroke = crate::mypaint::MyStroke::new(&mypaint, &brush, has_alpha);
            brush.erase = false;
            brush.brush = "round".into();
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.mypaint = Some(Box::new(stroke));
            }
        }
        Command::InkBegin { layer, mut brush, ink, .. } => {
            brush.erase = false;
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.ink = Some(crate::ink::Ink::new(ink));
            }
        }
        Command::AntiEraseBegin { layer, mut brush, .. } => {
            brush.erase = false;
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.brush.erase = true;
                s.anti = true;
            }
        }
        Command::CloneBegin { layer, mut brush, source, external, .. } => {
            let l = work.layer(layer, env.doc)?;
            // 編輯目標是遮罩或通道時,「取自目前圖層」指的是那個遮罩 / 通道。
            let edited = match work.state.active_channel.and_then(|id| work.state.channels.iter().find(|c| c.id == id)) {
                Some(c) => Some(crate::channel::stand_in(work.state.size, c)),
                None => l.mask.as_ref().filter(|m| m.edit).and_then(|_| layermask::stand_in(l)),
            };
            let gray = edited.is_some();
            // 在下筆前取得來源,畫在自己身上時不會取到剛畫的像素。
            let pixels = match external {
                Some(gimp_engine::command::ExternalSource::Pattern(p)) if p.w > 0 && p.h > 0 => crate::clone::Pixels::Pattern(p, l.offset),
                Some(gimp_engine::command::ExternalSource::Pattern(_)) => return Err(EngineError::NotAllowed("the pattern is empty".into())),
                Some(gimp_engine::command::ExternalSource::Image { pixels, origin }) => crate::clone::Pixels::Image(pixels, origin),
                None if source.sample_merged => crate::clone::Pixels::Merged(crate::flatten(&work.state)),
                None => match edited.filter(|_| source.layer == layer) {
                    Some(stand) => crate::clone::Pixels::Layer(Box::new(stand)),
                    None => crate::clone::Pixels::Layer(Box::new(work.layer(source.layer, env.doc)?.clone())),
                },
            };
            brush.erase = false;
            brush.incremental = matches!(source.map, gimp_engine::command::SourceMap::Fixed(..));
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.clone = Some(Arc::new(crate::clone::Sampler { pixels, spec: source, gray }));
            }
        }
        Command::RetouchBegin { layer, mut brush, effect, .. } => {
            let l = work.layer(layer, env.doc)?;
            if work.state.active_channel.is_some() || l.mask.as_ref().is_some_and(|m| m.edit) {
                return Err(EngineError::NotAllowed("cannot retouch a mask or a channel".into()));
            }
            brush.erase = false;
            apply_inner(work, Command::StrokeBegin { doc: env.doc, layer, brush }, env)?;
            if let Some(s) = work.stroke.as_mut() {
                s.retouch = Some(crate::retouch::Retouch::new(effect));
            }
        }
        // 用繪圖工具描(`gimp_drawable_stroke_boundary` / `gimp_drawable_stroke_vectors` 的 PAINT_METHOD):沿折線的頂點送出
        // 筆劃樣本,間距、動態由筆刷決定;每條輪廓一筆。壓力固定 1,開了 *Emulate brush dynamics* 才模擬(見 `emulate_pressure`)。
        Command::StrokeWithBrush { layer, source, brush, emulate_dynamics, .. } => {
            let lines: Vec<Vec<(f32, f32)>> = match source {
                gimp_engine::StrokeSource::Selection => {
                    let sel = work.state.selection.clone().ok_or_else(|| EngineError::NotAllowed("there is no selection to stroke".into()))?;
                    sel.outline().iter().map(|l| l.iter().map(|p| (p.x as f32, p.y as f32)).chain(std::iter::once((l[0].x as f32, l[0].y as f32))).collect()).collect()
                }
                gimp_engine::StrokeSource::Path(id) => find_path_mut(&mut work.state, id)?
                    .strokes
                    .iter()
                    .map(|s| {
                        let mut pts = s.flatten();
                        if s.closed {
                            pts.extend(pts.first().copied());
                        }
                        pts
                    })
                    .collect(),
            };
            let lines: Vec<_> = lines.into_iter().filter(|l| !l.is_empty()).collect();
            if lines.is_empty() {
                return Err(EngineError::NotAllowed("nothing to stroke".into()));
            }
            stroke_lines(work, env, layer, lines, &brush, emulate_dynamics)?;
        }
        Command::StrokeSegment { samples, .. } => stroke_segment(work, &samples, env.doc, false)?,
        Command::StrokeStamp { .. } => {
            let last = work.stroke.as_ref().ok_or_else(|| EngineError::NotAllowed("no stroke in progress".into()))?.last_sample;
            if let Some(last) = last {
                stroke_segment(work, &[last], env.doc, true)?;
            }
        }
        Command::RetouchSetEffect { effect, .. } => {
            let retouch = work.stroke.as_mut().and_then(|s| s.retouch.as_mut()).ok_or_else(|| EngineError::NotAllowed("no retouch stroke in progress".into()))?;
            retouch.effect = effect;
        }
        Command::StrokeEnd { .. } => {
            if let Some(stroke) = work.stroke.take()
                && let Some(e) = stroke.expand
                && work.state.layer(stroke.layer).is_some_and(|l| l.doc_rect() != e.original || e.wanted != e.original)
            {
                resize_to(work, env.doc, stroke.layer, e.wanted, e.rule.mask_white)?;
            }
        }
        other => unreachable!("not a paint command: {other:?}"),
    }
    Ok(())
}
