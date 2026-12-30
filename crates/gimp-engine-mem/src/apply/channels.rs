//! `apply_inner` 的一部分:色版、快速遮罩、圖層遮罩與選取扭曲。

use super::*;

pub(super) fn apply(work: &mut Work, cmd: Command, env: &Env<'_>, out: &mut CommandOutcome) -> Result<()> {
    match cmd {
        Command::SetActiveChannel { channel, .. } => {
            if let Some(id) = channel {
                find_channel(&work.state, id)?;
            }
            work.state.active_channel = channel;
            work.mark_structure();
        }
        Command::SetChannelProps { channel, visible, color, show_masked, .. } => {
            let c = work.state.channels.iter_mut().find(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let before = c.visible;
            c.visible = visible.unwrap_or(c.visible);
            c.color = color.unwrap_or(c.color);
            c.show_masked = show_masked.unwrap_or(c.show_masked);
            if before || c.visible {
                let full = Rect::new(0, 0, work.state.size.w, work.state.size.h);
                work.mark_dirty(full);
            }
            work.mark_structure();
        }
        Command::SetChannelLock { channel, pixels, position, .. } => {
            let c = work.state.channels.iter_mut().find(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            c.lock_pixels = pixels.unwrap_or(c.lock_pixels);
            c.lock_position = position.unwrap_or(c.lock_position);
            work.mark_structure();
        }
        Command::FillChannel { channel, value, .. } => {
            if find_channel(&work.state, channel)?.lock_pixels {
                return Err(EngineError::NotAllowed("the channel's pixels are locked".into()));
            }
            let size = work.state.size;
            let sel = work.state.selection.clone();
            let filled = crate::channel::filled(size, find_channel(&work.state, channel)?, value, sel.as_deref());
            let c = work.state.channels.iter_mut().find(|c| c.id == channel).expect("found above");
            c.mask = filled;
            if c.visible {
                work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            }
            work.mark_structure();
        }
        Command::SetQuickMask { enabled, .. } => set_quick_mask(work, enabled)?,
        Command::SetQuickMaskColor { color, .. } => {
            work.state.quick_mask_color = color;
            if let Some(c) = work.state.channels.iter_mut().find(|c| c.name == crate::channel::QUICK_MASK_NAME) {
                c.color = color;
            }
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::SetQuickMaskStyle { color, grayscale, .. } => {
            if let Some(c) = work.state.channels.iter_mut().find(|c| c.name == crate::channel::QUICK_MASK_NAME) {
                (c.color, c.grayscale) = (color, grayscale);
            }
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::SetQuickMaskInverted { inverted, .. } => {
            if work.state.quick_mask && inverted != work.state.quick_mask_inverted {
                // 通道當場反相,畫面上標記的區域才會對調(`gimp_image_quick_mask_invert`)。
                if let Some(c) = work.state.channels.iter_mut().find(|c| c.name == crate::channel::QUICK_MASK_NAME) {
                    c.mask = c.mask.as_deref().map_or_else(|| Some(Selection::all(work.state.size)), Selection::invert).map(std::sync::Arc::new);
                }
                let size = work.state.size;
                work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            }
            work.state.quick_mask_inverted = inverted;
            work.mark_structure();
        }
        Command::SaveSelectionToChannel { .. } => {
            let id = crate::channel::next_id(&work.state.channels);
            // GIMP 的名稱是 "Selection Mask copy"(`gimp_selection_save`)。
            let mask = work.state.selection.clone();
            work.state.channels.push(crate::channel::Channel::saved(id, "Selection Mask copy".into(), mask));
            out.created_channels.push(id);
            work.mark_structure();
        }
        Command::RenameChannel { channel, name, .. } => {
            if name.trim().is_empty() {
                return Err(EngineError::NotAllowed("a channel needs a name".into()));
            }
            let c = work.state.channels.iter_mut().find(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            c.name = name;
            work.mark_structure();
        }
        Command::DuplicateChannel { channel, .. } => {
            let at = work.state.channels.iter().position(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let mut copy = work.state.channels[at].clone();
            copy.id = crate::channel::next_id(&work.state.channels);
            copy.name = format!("{} copy", copy.name);
            work.state.channels.insert(at + 1, copy);
            work.mark_structure();
        }
        Command::LayerFromChannel { channel, .. } => {
            let c = work.state.channels.iter().find(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let (name, mask) = (format!("{} copy", c.name), c.mask.clone());
            let (size, format, light) = (work.state.size, work.state.format, work.state.light());
            let mut values = vec![0u8; size.w as usize * size.h as usize];
            if let Some(m) = &mask {
                m.fill_mask(Rect::new(0, 0, size.w, size.h), &mut values);
            }
            let grey: Vec<Vec<u8>> = (0..=255u8).map(|v| f32::from(v) / 255.0).map(|v| color_px(format, light, Rgba { r: v, g: v, b: v, a: 1.0 })).collect();
            let data: Vec<u8> = values.iter().flat_map(|&v| grey[v as usize].iter().copied()).collect();
            let mut layer = Layer::new(work.new_layer_id(), name, size).with_format(format, light);
            crate::imgxform::set_pixels(&mut layer, size, &data);
            out.created_layers.push(layer.id);
            work.state.active = Some(layer.id);
            work.state.active_channel = None;
            work.insert_at(layer, gimp_engine::command::LayerPosition::Top, env.doc)?;
            work.mark_structure();
        }
        Command::DeleteChannel { channel, .. } => {
            let at = work.state.channels.iter().position(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let gone = work.state.channels.remove(at);
            if work.state.active_channel == Some(channel) {
                work.state.active_channel = None;
            }
            // 刪掉 Quick Mask 通道就等於關掉 Quick Mask(選取範圍維持目前的樣子)。
            if gone.name == crate::channel::QUICK_MASK_NAME {
                work.state.quick_mask = false;
            }
            if gone.visible {
                let size = work.state.size;
                work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            }
            work.mark_structure();
        }
        Command::NewChannel { .. } => {
            let id = crate::channel::next_id(&work.state.channels);
            let name = unique_name(work.state.channels.iter().map(|c| c.name.as_str()), "Channel", "Channel");
            let color = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.5 };
            work.state.channels.insert(0, crate::channel::Channel { id, name, mask: None, color, visible: true, show_masked: false, color_tag: 0, lock_pixels: false, lock_position: false, fine: None, grayscale: false });
            work.state.active_channel = Some(id);
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::MoveChannel { channel, by, .. } => {
            let at = work.state.channels.iter().position(|c| c.id == channel).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?;
            let to = at.saturating_add_signed(by as isize).min(work.state.channels.len() - 1);
            let c = work.state.channels.remove(at);
            work.state.channels.insert(to, c);
            // 疊色的上下順序跟著清單。
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::DistortSelection { threshold, spread, granularity, smooth, smooth_h, smooth_v, seed, .. } => {
            distort_selection(work, env, threshold, spread, granularity.max(1), smooth, smooth_h, smooth_v, seed)?;
        }
        Command::SetLayerMask { layer, mask, invert, .. } => {
            let sel = match mask {
                Some(gimp_engine::command::MaskInit::Channel(id)) => work.state.channels.iter().find(|c| c.id == id).ok_or_else(|| EngineError::NotAllowed("no such channel".into()))?.mask.clone(),
                _ => work.state.selection.clone(),
            };
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            match mask {
                Some(init) => {
                    if l.mask.is_some() {
                        return Err(EngineError::NotAllowed("the layer already has a mask".into()));
                    }
                    let transfer = init == gimp_engine::command::MaskInit::AlphaTransfer;
                    if transfer && l.locked {
                        return Err(EngineError::NotAllowed("layer is locked".into()));
                    }
                    let mut mask = layermask::create(l, init, sel.as_deref());
                    if invert {
                        layermask::invert(&mut mask, l.local_rect(), layermask::bytes(l));
                    }
                    if transfer {
                        layermask::clear_alpha(l);
                    }
                    l.mask = Some(mask);
                }
                None => {
                    if l.mask.take().is_none() {
                        return Err(EngineError::NotAllowed("the layer has no mask".into()));
                    }
                }
            }
            let rect = l.doc_rect();
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::SetVectorMask { layer, path, feather, .. } => {
            let strokes = work.state.paths.iter().find(|p| p.id == path).ok_or_else(|| EngineError::NotAllowed("no such path".into()))?.strokes.clone();
            let canvas = work.state.size;
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if l.mask.as_ref().is_some_and(|m| m.vector.is_none()) {
                return Err(EngineError::NotAllowed("the layer already has a mask".into()));
            }
            let mut mask = layermask::from_path(canvas, l, path, feather.clamp(0.0, 500.0), &strokes).ok_or_else(|| EngineError::NotAllowed("the path encloses no area".into()))?;
            if let Some(old) = &l.mask {
                (mask.show, mask.apply) = (old.show, old.apply);
            }
            l.mask = Some(mask);
            l.generation = crate::state::next_gen();
            let rect = l.doc_rect();
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::ApplyLayerMask { layer, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if l.mask.is_none() {
                return Err(EngineError::NotAllowed("the layer has no mask".into()));
            }
            if l.locked {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            layermask::apply_to_alpha(l);
            let rect = l.doc_rect();
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::SetMaskState { layer, show, edit, apply, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let m = l.mask.as_mut().ok_or_else(|| EngineError::NotAllowed("the layer has no mask".into()))?;
            m.show = show.unwrap_or(m.show);
            m.edit = edit.unwrap_or(m.edit);
            m.apply = apply.unwrap_or(m.apply);
            let rect = l.doc_rect();
            work.mark_dirty(rect);
            work.mark_structure();
        }
        Command::FillMask { layer, value, .. } => {
            let sel = work.state.selection.clone();
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let rect = layermask::fill(l, value, sel.as_deref())?;
            work.mark_dirty(rect);
        }
        other => unreachable!("not a channels command: {other:?}"),
    }
    Ok(())
}
