//! `apply_inner` 的一部分:效果堆疊與濾鏡。

use super::*;

pub(super) fn apply(work: &mut Work, cmd: Command, env: &Env<'_>, out: &mut CommandOutcome) -> Result<()> {
    match cmd {
        // ── 非破壞性濾鏡堆疊(`gimpdrawablefilter.c`)──
        // 加入時的選取範圍存成濾鏡的遮罩;不透明度與混合模式用 `SetEffectBlend` 改。
        Command::AddEffect { layer, filter, at, .. } => {
            let proc = env.registry.get(&filter.name).ok_or_else(|| EngineError::UnknownProcedure(filter.name.clone()))?;
            if !proc.info().effect_capable {
                return Err(EngineError::NotAllowed("this filter cannot be used non-destructively".into()));
            }
            // 堆疊裡的參數一律完整:沒給的填程序的預設值(存成 XCF 時 GIMP 的預設不一定和我們相同)。
            let mut filter = filter;
            for p in &proc.info().params {
                if let Some(default) = &p.default
                    && !filter.args.iter().any(|(k, _)| *k == p.name) {
                        filter.args.push((p.name.clone(), default.clone()));
                    }
            }
            let id = next_effect_id();
            let selection = work.state.selection.clone();
            // 空的穿透群組是調整圖層:範圍是整張畫布,這時群組本身還是 0×0。
            let empty_pass = work.state.index_of(layer).filter(|&i| {
                let l = &work.state.layers[i];
                l.kind == LayerKind::Group && l.blend == gimp_engine::BlendMode::PassThrough && work.state.subtree_len(i) == 1
            });
            let canvas = empty_pass.map(|_| work.state.size);
            let l = effect_layer(work, layer, env.doc)?;
            let at = at.unwrap_or(l.effects.len()).min(l.effects.len());
            // 對話框的 Blending Options:`filter-opacity`(0..100)與 `filter-mode`(`BlendMode::LIST` 的序號)是
            // 效果本身的屬性,不是濾鏡參數。
            let (opacity, mode) = filter_blend(&filter);
            // `filter-clip` = 0:輸出可超出圖層(對話框的 Clip to layer);沒給就看濾鏡種類。
            let clip = filter_clip(&filter.args).unwrap_or_else(|| clips_by_default(env.registry, &filter.name));
            let args = filter.args.into_iter().filter(|(k, _)| !matches!(k.as_str(), "layer" | "filter-opacity" | "filter-mode" | "filter-clip")).collect();
            // 有選取範圍時,它就是這個濾鏡的遮罩(`gimp_drawable_filter` 的 mask)。
            let mask = selection.and_then(|s| {
                let (size, offset) = canvas.map_or((l.size, l.offset), |c| (c, Point { x: 0, y: 0 }));
                let mut masked = Layer::new(l.id, "mask".into(), size);
                masked.mask = Some(crate::layermask::clip_to(&s, offset, size, crate::layermask::bytes(l)));
                // 濾鏡遮罩是 8 位元。
                crate::layermask::pixels(&masked).map(|p| std::sync::Arc::new(gimp_engine::extension::PixelBuffer { size: p.size, format: gimp_engine::PixelFormat::GRAY8, data: crate::layermask::gray8(&p) }))
            });
            l.effects.insert(at, gimp_engine::EffectInfo { id, procedure: filter.name, args, enabled: true, opacity, mode, mask, clip });
            out.created_effects.push(id);
        }
        Command::SetEffect { layer, effect, args, enabled, .. } => {
            let l = effect_layer(work, layer, env.doc)?;
            let i = effect_index(l, effect)?;
            if let Some(mut args) = args {
                if let Some(clip) = filter_clip(&args) {
                    l.effects[i].clip = clip;
                    args.retain(|(k, _)| k != "filter-clip");
                }
                l.effects[i].args = args;
            }
            if let Some(enabled) = enabled {
                l.effects[i].enabled = enabled;
            }
        }
        Command::SetEffectBlend { layer, effect, opacity, mode, .. } => {
            if !(0.0..=1.0).contains(&opacity) || mode == Some(gimp_engine::BlendMode::PassThrough) {
                return Err(EngineError::InvalidArgument { name: "opacity".into(), reason: "the filter opacity or mode is out of range".into() });
            }
            let l = effect_layer(work, layer, env.doc)?;
            let i = effect_index(l, effect)?;
            (l.effects[i].opacity, l.effects[i].mode) = (opacity, mode);
        }
        Command::RemoveEffect { layer, effect, .. } => {
            let l = effect_layer(work, layer, env.doc)?;
            let i = effect_index(l, effect)?;
            l.effects.remove(i);
        }
        Command::MoveEffect { layer, effect, to, .. } => {
            let l = effect_layer(work, layer, env.doc)?;
            let i = effect_index(l, effect)?;
            let e = l.effects.remove(i);
            l.effects.insert(to.min(l.effects.len()), e);
        }
        // `gimp_drawable_merge_filter`:指定一個就只烘焙它(停用的也照做);全部時只烘焙啟用的,停用的丟掉。
        Command::MergeEffects { layer, effect, .. } => {
            let l = effect_layer(work, layer, env.doc)?;
            if l.kind == LayerKind::Group {
                return Err(EngineError::NotAllowed("a layer group has no pixels of its own".into()));
            }
            let chosen: Vec<_> = match effect {
                Some(e) => vec![l.effects.remove(effect_index(l, e)?)],
                None => std::mem::take(&mut l.effects).into_iter().filter(|e| e.enabled).collect(),
            };
            if chosen.iter().any(|e| needs_alpha(env, &e.procedure)) {
                work.state.layer_mut(layer).expect("checked").has_alpha = true;
            }
            let mut source = work.state.layer(layer).expect("checked").clone();
            // 效果依遮罩後的形狀算時,併入後遮罩已經在像素裡。
            let baked = crate::layermask::masking_effects(&source).is_some();
            if baked {
                crate::layermask::bake_mask(&mut source);
            }
            // 不裁切的濾鏡併入時,圖層跟著長大。
            let (steps, grow) = effect_steps(env, &source, &chosen);
            let r = grow.around(source.doc_rect());
            let (offset, size) = (Point { x: r.x, y: r.y }, Size { w: r.w, h: r.h });
            if grow != Pad::default() {
                work.mark_dirty(Rect::new(offset.x, offset.y, size.w, size.h));
            }
            let tiles = run_effects(work, env, source, &chosen, &[], &steps)?;
            let l = work.state.layer_mut(layer).expect("checked");
            (l.tiles, l.offset, l.size) = (tiles, offset, size);
            if baked {
                l.mask = None;
            }
            if grow != Pad::default() {
                l.has_alpha = true;
            }
            if l.text.take().is_some() {
                l.kind = LayerKind::Raster;
            }
        }
        Command::ApplyFilter { layer, filter, region, .. } if filter.args.iter().any(|(k, _)| matches!(k.as_str(), "filter-opacity" | "filter-mode" | "filter-clip")) => {
            // 帶混合選項的套用 = 加上效果再併入(`ApplyFilter` 的定義)。`region`(分割預覽)限在效果的遮罩裡。
            let effect = apply_inner(work, Command::AddEffect { doc: env.doc, layer, filter, at: None }, env)?.created_effects[0];
            if let Some(r) = region {
                let l = effect_layer(work, layer, env.doc)?;
                let (size, offset) = (l.size, l.offset);
                let i = effect_index(l, effect)?;
                let mut data = l.effects[i].mask.as_ref().map_or_else(|| vec![255; (size.w * size.h) as usize], |m| m.data.clone());
                for (n, v) in data.iter_mut().enumerate() {
                    let (x, y) = (offset.x + (n as u32 % size.w) as i32, offset.y + (n as u32 / size.w) as i32);
                    if x < r.x || y < r.y || x >= r.x + r.w as i32 || y >= r.y + r.h as i32 {
                        *v = 0;
                    }
                }
                l.effects[i].mask = Some(std::sync::Arc::new(gimp_engine::extension::PixelBuffer { size, format: gimp_engine::PixelFormat::GRAY8, data }));
            }
            // 直接套用濾鏡不可以把遮罩併進像素:這一次當作沒開「遮罩先於效果」。
            let flag = |work: &mut Work, on: bool| work.state.layer_mut(layer).map(|l| std::mem::replace(&mut l.flags.mask_before_effects, on));
            let was = flag(work, false).unwrap_or_default();
            *out = apply_inner(work, Command::MergeEffects { doc: env.doc, layer, effect: Some(effect) }, env)?;
            flag(work, was);
        }
        Command::ApplyFilter { layer, filter, region, .. } => {
            if needs_alpha(env, &filter.name)
                && let Some(l) = work.state.layer_mut(layer) {
                    l.has_alpha = true;
                }
            run_procedure(work, env, &filter, Some(layer), region)?;
        }
        Command::Call(call) => {
            let layer = call.args.iter().find_map(|(k, v)| match (k.as_str(), v) {
                ("layer", Value::Layer(id)) => Some(*id),
                _ => None,
            });
            let layer = layer.or(work.state.active);
            out.returns = run_procedure(work, env, &call, layer, None)?;
        }
        other => unreachable!("not an effects command: {other:?}"),
    }
    Ok(())
}
