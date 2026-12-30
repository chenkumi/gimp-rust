//! `apply_inner` 的一部分:圖層的增刪、搬移、屬性、合併、浮動選取。

use super::*;

pub(super) fn apply(work: &mut Work, cmd: Command, env: &Env<'_>, out: &mut CommandOutcome) -> Result<()> {
    match cmd {
        Command::WaveletDecompose { doc, layer, scales, create_group, create_masks } => {
            let source = work.layer(layer, doc)?;
            if source.kind == LayerKind::Group || source.bpp != 4 || source.raw {
                return Err(EngineError::NotAllowed("wavelet decompose needs an 8-bit non-group layer".into()));
            }
            let (size, offset) = (source.size, source.offset);
            let (w, h) = (size.w as usize, size.h as usize);
            let mut current = crate::layer_pixels(source).data;
            let mut details = Vec::new();
            for level in 0..scales.clamp(1, 7) {
                let blurred = crate::wavelet::blur(&current, w, h, 1 << level);
                details.push(crate::wavelet::extract(&current, &blurred));
                current = blurred;
            }
            let at = if create_group {
                let group = apply_inner(work, Command::AddLayer { doc, name: "Decomposition".into(), kind: LayerKind::Group, at: LayerPosition::Above(layer) }, env)?.created_layers[0];
                out.created_layers.push(group);
                LayerPosition::IntoGroup(group)
            } else {
                LayerPosition::Above(layer)
            };
            // 由下往上建:剩餘層、最粗的細節 … 最細的細節。
            let count = details.len();
            let mut previous = None;
            for (index, pixels) in std::iter::once(current).chain(details.into_iter().rev()).enumerate() {
                let name = if index == 0 { "Residual".to_owned() } else { format!("Scale {}", count + 1 - index) };
                let at = match previous {
                    Some(below) if !create_group => LayerPosition::Above(below),
                    _ => at,
                };
                let id = apply_inner(work, Command::AddLayer { doc, name, kind: LayerKind::Raster, at }, env)?.created_layers[0];
                let new = work.state.layer_mut(id).ok_or(EngineError::LayerNotFound(doc, id))?;
                crate::imgxform::set_pixels(new, size, &pixels);
                new.offset = offset;
                if index > 0 {
                    new.blend = gimp_engine::BlendMode::LegacyGrainMerge;
                    if create_masks {
                        apply_inner(work, Command::SetLayerMask { doc, layer: id, mask: Some(gimp_engine::command::MaskInit::White), invert: false }, env)?;
                    }
                }
                previous = Some(id);
                out.created_layers.push(id);
            }
            work.mark_dirty(Rect::new(offset.x, offset.y, size.w, size.h));
            work.mark_structure();
        }
        Command::ReplacePixels { doc, layer, size, rgba, keep_alpha } => {
            let source = work.layer(layer, doc)?;
            if source.size != size || source.bpp != 4 || source.raw || rgba.len() != size.w as usize * size.h as usize * 4 {
                return Err(EngineError::NotAllowed("the source layer has changed since it was decomposed".into()));
            }
            let mut data = rgba.as_ref().clone();
            if keep_alpha {
                for (new, old) in data.chunks_exact_mut(4).zip(crate::layer_pixels(source).data.chunks_exact(4)) {
                    new[3] = old[3];
                }
            }
            let offset = source.offset;
            let target = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
            crate::imgxform::set_pixels(target, size, &data);
            work.mark_dirty(Rect::new(offset.x, offset.y, size.w, size.h));
        }
        Command::AddLayer { name, kind, at, .. } => {
            if !matches!(kind, LayerKind::Raster | LayerKind::Group) {
                return Err(EngineError::NotAllowed("only raster layers and layer groups can be added this way".into()));
            }
            let mut layer = Layer::new(work.new_layer_id(), name, work.state.size).with_format(work.state.format, work.state.light());
            if kind == LayerKind::Group {
                layer.kind = LayerKind::Group;
                layer.size = Size { w: 0, h: 0 };
            }
            out.created_layers.push(layer.id);
            work.state.active = Some(layer.id);
            work.insert_at(layer, at, env.doc)?;
            work.mark_structure();
        }
        Command::NewLayer { name, at, size, offset, opacity, blend, fill, .. } => {
            if size.w < 1 || size.h < 1 || size.w > 262_144 || size.h > 262_144 {
                return Err(EngineError::NotAllowed("the layer size is out of range".into()));
            }
            let (format, light) = (work.state.format, work.state.light());
            let mut layer = Layer::new(work.new_layer_id(), name, size).with_format(format, light);
            (layer.offset, layer.opacity, layer.blend) = (offset, opacity.clamp(0.0, 1.0), blend);
            if let Some(color) = fill {
                layer.fill_solid(&color_px(format, light, color), false);
            }
            out.created_layers.push(layer.id);
            work.state.active = Some(layer.id);
            let area = layer.doc_rect();
            work.insert_at(layer, at, env.doc)?;
            work.mark_dirty(area);
            work.mark_structure();
        }
        Command::RemoveLayer { layer, .. } => {
            crate::group::remove_layer(work, layer, env.doc)?;
            work.mark_structure();
        }
        Command::DuplicateLayer { layer, .. } => {
            crate::group::duplicate_layer(work, layer, env.doc, out)?;
            work.mark_structure();
        }
        Command::MoveLayer { layer, to, .. } => {
            crate::group::move_layer(work, layer, to, env.doc)?;
            work.mark_structure();
        }
        Command::MergeGroup { layer, .. } => {
            crate::group::merge_group(work, layer, env.doc, out)?;
            work.mark_structure();
        }
        Command::AlignLayers { layers, guides, paths, kind, reference, anchor, contents, .. } => {
            use crate::align::Item;
            let items: Vec<Item> = layers.into_iter().map(Item::Layer).chain(guides.into_iter().map(Item::Guide)).chain(paths.into_iter().map(Item::Path)).collect();
            for (item, dx, dy) in crate::align::translations(&work.state, env.doc, &items, kind, reference, anchor, contents)? {
                match item {
                    Item::Layer(layer) => {
                        let o = work.state.layer(layer).expect("measured above").offset;
                        let patch = gimp_engine::command::LayerPatch { offset: Some(Point { x: o.x + dx, y: o.y + dy }), ..Default::default() };
                        apply_inner(work, Command::SetLayer { doc: env.doc, layer, patch }, env)?;
                    }
                    Item::Guide(guide) => {
                        let g = work.state.guides.iter().find(|g| g.id == guide).expect("measured above");
                        let position = g.position + if g.orientation == Orientation::Vertical { dx } else { dy };
                        apply_inner(work, Command::MoveGuide { doc: env.doc, guide, position }, env)?;
                    }
                    Item::Path(id) => {
                        let path = find_path_mut(&mut work.state, id)?;
                        if path.locks.position {
                            return Err(EngineError::NotAllowed("the path is locked".into()));
                        }
                        for n in path.strokes.iter_mut().flat_map(|s| &mut s.nodes) {
                            for p in [&mut n.pos, &mut n.handle_in, &mut n.handle_out] {
                                *p = (p.0 + dx as f32, p.1 + dy as f32);
                            }
                        }
                        work.mark_structure();
                    }
                }
            }
        }
        Command::SetLayer { layer, mut patch, .. } => {
            // 群組的位置由子層決定:移動群組 = 把所有後代平移同樣的距離。
            let group = work.state.layer(layer).filter(|l| l.kind == LayerKind::Group).map(|l| l.offset);
            if let (Some(from), Some(to)) = (group, patch.offset.filter(|_| group.is_some())) {
                patch.offset = None;
                let idx = work.state.index_of(layer).expect("found above");
                let n = work.state.subtree_len(idx);
                let (dx, dy) = (to.x - from.x, to.y - from.y);
                for i in idx + 1..idx + n {
                    let id = work.state.layers[i].id;
                    let before = work.state.layers[i].doc_rect();
                    let l = work.state.layer_mut(id).expect("listed");
                    l.offset = Point { x: l.offset.x + dx, y: l.offset.y + dy };
                    let after = l.doc_rect();
                    work.mark_dirty(before);
                    work.mark_dirty(after);
                }
            }
            let name = patch.name.map(|n| unique_name(work.state.layers.iter().filter(|l| l.id != layer).map(|l| l.name.as_str()), &n, "Layer"));
            // `gimp_item_set_visible` / `gimp_item_is_position_locked`。
            let pinned = patch.offset.is_some() && locked_in(&work.state, layer, |l| l.flags.lock_position);
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if pinned {
                return Err(EngineError::NotAllowed("layer position is locked".into()));
            }
            if l.flags.lock_visibility && patch.visible.is_some_and(|v| v != l.visible) {
                return Err(EngineError::NotAllowed("layer visibility is locked".into()));
            }
            let before = l.doc_rect();
            if let Some(v) = patch.lock_position {
                l.flags.lock_position = v;
            }
            if let Some(v) = patch.lock_alpha {
                l.flags.lock_alpha = v;
            }
            if let Some(v) = patch.lock_visibility {
                l.flags.lock_visibility = v;
            }
            if let Some(v) = patch.color_tag {
                l.flags.color_tag = v.min(8);
            }
            if let Some(v) = patch.blend_space {
                l.flags.blend_space = v;
            }
            if let Some(v) = patch.composite_space {
                l.flags.composite_space = v;
            }
            // 指定合成模式(含回到 Auto)會取代檔案帶來的 union。
            if patch.clip_to_backdrop.is_some() || patch.clip_to_layer.is_some() {
                l.flags.union = false;
            }
            if let Some(v) = patch.clip_to_backdrop {
                l.flags.clip_to_backdrop = v;
            }
            if let Some(v) = patch.clip_to_layer {
                l.flags.clip_to_layer = v;
            }
            if let Some(v) = patch.blend_if {
                l.flags.blend_if = v;
            }
            if let Some(v) = patch.clip_fill {
                l.flags.clip_fill = v;
            }
            if let Some(v) = patch.mask_before_effects {
                l.flags.mask_before_effects = v;
            }
            if let Some(v) = patch.knockout {
                l.flags.knockout = v;
            }
            if let Some(v) = patch.composite_union {
                l.flags.union = v;
            }
            if let Some(v) = name {
                l.name = v;
            }
            if let Some(v) = patch.visible {
                l.visible = v;
            }
            if let Some(v) = patch.locked {
                l.locked = v;
            }
            if let Some(v) = patch.opacity {
                l.opacity = v.clamp(0.0, 1.0);
            }
            if let Some(v) = patch.blend {
                if v == gimp_engine::BlendMode::PassThrough && l.kind != LayerKind::Group {
                    return Err(EngineError::NotAllowed("only a layer group can use the pass through mode".into()));
                }
                l.blend = v;
            }
            if let Some(v) = patch.offset {
                l.offset = v;
            }
            let after = l.doc_rect();
            work.mark_dirty(before);
            work.mark_dirty(after);
            work.mark_structure();
        }
        Command::SetActiveLayer { layer, .. } => {
            work.layer(layer, env.doc)?;
            // 有浮動選取時它一直是作用中圖層(`gimp_image_set_selected_layers` 默默忽略)。
            if work.state.layers.iter().any(|l| l.floating_of.is_some() && l.id != layer) {
                return Ok(());
            }
            work.state.active = Some(layer);
            work.state.active_channel = None;
            work.mark_structure();
        }
        Command::MergeDown { layer, .. } => crate::merge::merge_down(work, env.doc, layer, out)?,
        Command::MergeVisibleLayers { merge, discard_invisible, active_group_only, .. } => {
            anchor_floating(work, env)?;
            crate::merge::merge_visible(work, merge, discard_invisible, active_group_only, out)?;
        }
        Command::AddAlphaChannel { layer, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            l.has_alpha = true;
            work.mark_structure();
        }
        Command::RemoveAlphaChannel { layer, .. } => crate::merge::remove_alpha(work, env.doc, layer)?,
        Command::FlattenImage { background, .. } => {
            anchor_floating(work, env)?;
            crate::merge::flatten_image(work, background, out)?;
        }
        Command::NewLayerFromVisible { .. } => {
            anchor_floating(work, env)?;
            crate::merge::new_from_visible(work, out)?;
        }
        Command::MoveSelectedPixels { layer, offset, copy, .. } => {
            if work.state.selection.is_none() {
                return Err(EngineError::NotAllowed("there is no selection".into()));
            }
            let id = float_selection(work, env, layer, !copy)?;
            let floated = work.state.layer_mut(id).expect("just floated");
            let from = floated.doc_rect();
            floated.offset = Point { x: floated.offset.x + offset.x, y: floated.offset.y + offset.y };
            let to = floated.doc_rect();
            work.mark_dirty(from);
            work.mark_dirty(to);
            out.created_layers.push(id);
        }
        Command::CopyFloatSelection { layer, .. } => {
            let id = float_selection(work, env, layer, false)?;
            out.created_layers.push(id);
        }
        Command::FloatSelection { layer, .. } => {
            let id = float_selection(work, env, layer, true)?;
            out.created_layers.push(id);
        }
        Command::AnchorFloating { .. } => {
            if !anchor_floating(work, env)? {
                return Err(EngineError::NotAllowed("there is no floating selection".into()));
            }
        }
        Command::CancelFloating { .. } => {
            let rect = crate::float::cancel(&mut work.state, env.doc)?;
            work.selection_changed = true;
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::FloatingToLayer { .. } => {
            let rect = crate::float::to_layer(&mut work.state)?;
            work.mark_dirty(rect);
            work.mark_structure();
        }
        other => unreachable!("not a layers command: {other:?}"),
    }
    Ok(())
}
