//! `apply_inner` 的一部分:變形、翻轉旋轉、縮放與裁切。

use super::*;

pub(super) fn apply(work: &mut Work, cmd: Command, env: &Env<'_>, out: &mut CommandOutcome) -> Result<()> {
    match cmd {
        // 有選取時先剪成浮動選取,變形與翻轉都作用在浮動圖層上(GIMP 的 `gimp_drawable_transform_paste`)。
        // 編輯目標是通道或圖層遮罩時只變形它(一律裁在原本的大小內)。未對齊:有選取時 GIMP 只變形選取的部分。
        Command::Transform { layer, matrix, interpolation, .. } if gray_target(work, layer).is_some() => {
            transform_gray(work, env.doc, layer, GrayTransform::Matrix(matrix, interpolation))?;
        }
        Command::Flip { layer, horizontal, .. } if gray_target(work, layer).is_some() => {
            transform_gray(work, env.doc, layer, GrayTransform::Flip(horizontal))?;
        }
        Command::Transform { layer, matrix, interpolation, resize, .. } => {
            let layer = float_if_selected(work, env, layer, out)?;
            let light = work.state.light();
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let m = crate::transform::widen(matrix);
            let changed = layermask::both(l, |lay, is_mask| {
                crate::transform::transform_layer(lay, None, &m, interpolation, if is_mask { Light::Off } else { light }, None, resize).map(|r| r.0)
            })?;
            if !changed.is_empty() {
                // 圖層大小與位置可能改變。
                work.structure_changed = true;
                work.mark_dirty(changed);
            }
        }
        // Warp 是 `GimpDrawableFilter`:不浮動,結果依選取值與原圖層混合。
        Command::Warp { layer, map, interpolation, .. } => {
            let light = work.state.light();
            let selection = work.state.selection.clone();
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let (ox, oy) = (l.offset.x, l.offset.y);
            let sel_mask = selection.as_deref().map(|s| move |x: i32, y: i32| s.get(x + ox, y + oy));
            let sel_mask = sel_mask.as_ref().map(|m| m as crate::warp::MaskFn);
            // 圖層遮罩在編輯中時,被變形的繪圖物件是遮罩(GIMP 的 Warp 作用在目前的 drawable)。
            let changed = match l.mask.as_ref().filter(|m| m.edit).and_then(|_| layermask::stand_in(l)) {
                Some(mut stand) => {
                    let r = crate::warp::warp_layer(&mut stand, &*map, interpolation, crate::linear::Light::Off, sel_mask, None)?;
                    if !r.is_empty() {
                        layermask::sync_tiles(l, &stand, stand.local_rect());
                    }
                    r
                }
                None => crate::warp::warp_layer(l, &*map, interpolation, light, sel_mask, None)?,
            };
            if !changed.is_empty() {
                work.mark_dirty(changed);
            }
        }
        Command::Flip { layer, horizontal, .. } => {
            let layer = float_if_selected(work, env, layer, out)?;
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let changed = layermask::both(l, |lay, _| crate::flip::flip_layer(lay, horizontal))?;
            work.mark_dirty(changed);
        }
        Command::FlipImage { horizontal, .. } => {
            anchor_floating(work, env)?;
            crate::imgxform::transform_image(work, crate::imgxform::ImageOp::from_flip(horizontal))?;
        }
        Command::RotateImage { rotation, .. } => {
            anchor_floating(work, env)?;
            crate::imgxform::transform_image(work, crate::imgxform::ImageOp::Rot(rotation))?;
        }
        Command::TransformImage { matrix, interpolation, resize, .. } => {
            anchor_floating(work, env)?;
            crate::imgxform::transform_image_by(work, &crate::transform::widen(matrix), interpolation, resize)?;
        }
        Command::RotateImageBy { degrees, interpolation, .. } => {
            anchor_floating(work, env)?;
            crate::imgxform::rotate_image_by(work, degrees, interpolation)?;
        }
        Command::FlipLayer { layer, horizontal, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let changed = layermask::both(l, |lay, _| crate::imgxform::flip_whole_layer(lay, horizontal))?;
            work.mark_dirty(changed);
        }
        Command::RotateLayer { layer, rotation, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let changed = layermask::both(l, |lay, _| crate::imgxform::rotate_whole_layer(lay, rotation))?;
            work.structure_changed = true;
            work.mark_dirty(changed);
        }
        Command::ResizeLayer { layer, size, offset, fill: new_area, .. } => {
            if size.w < 1 || size.h < 1 || size.w > 262_144 || size.h > 262_144 {
                return Err(EngineError::NotAllowed("the layer size is out of range".into()));
            }
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if l.locked {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            let before = l.doc_rect();
            let (has_alpha, size_before) = (l.has_alpha, l.size);
            let fill = (!has_alpha).then(|| color_px(work.state.format, work.state.light(), Rgba { a: 1.0, ..work.background }));
            let new_area = new_area.map(|c| color_px(work.state.format, work.state.light(), c));
            let old = Rect::new(offset.x, offset.y, size_before.w, size_before.h);
            let l = work.state.layer_mut(layer).expect("checked above");
            // 保留區(舊圖層座標):新圖層左上角對到舊圖層的 `-offset`。
            let keep = Rect::new(offset.x.saturating_neg(), offset.y.saturating_neg(), size.w, size.h);
            layermask::both(l, |lay, _| {
                crate::crop::resize_layer(lay, keep);
                Ok(())
            })?;
            if let Some(px) = new_area {
                crate::crop::fill_outside(l, old, &px);
            }
            if let Some(px) = fill {
                crate::crop::make_opaque(l, &px);
            }
            let after = l.doc_rect();
            work.mark_dirty(before);
            work.mark_dirty(after);
            work.mark_structure();
        }
        Command::ScaleImage { size, interpolation, .. } => {
            anchor_floating(work, env)?;
            crate::scale::scale_image(work, size, interpolation)?;
        }
        Command::ScaleLayer { layer, size, interpolation, .. } => crate::scale::scale_layer(work, env.doc, layer, size, interpolation)?,
        Command::Crop { rect, delete_pixels, .. } => {
            anchor_floating(work, env)?;
            crate::crop::crop_image(work, env.doc, rect, delete_pixels)?;
        }
        // `gimp_image_resize` (Image > Canvas Size, layers: none): `offset` is where the old image's origin lands on the
        // new canvas, so the new canvas is the rectangle at `-offset` in the old coordinates, and the layers keep their
        // pixels (nothing is clipped or filled).
        Command::ResizeCanvas { size, offset, .. } => {
            anchor_floating(work, env)?;
            let rect = Rect::new(offset.x.saturating_neg(), offset.y.saturating_neg(), size.w, size.h);
            crate::crop::crop_image(work, env.doc, rect, false)?;
        }
        Command::CropLayerToContent { layer, .. } => {
            let l = work.layer(layer, env.doc)?;
            let r = crate::merge::content_rect(l).ok_or_else(|| EngineError::NotAllowed("cannot crop: the layer has no content or is already cropped to it".into()))?;
            let size = gimp_engine::Size { w: r.w, h: r.h };
            // `ResizeLayer` 的 offset 是舊內容在新圖層裡的位置。
            let offset = gimp_engine::Point { x: -r.x, y: -r.y };
            let resize = Command::ResizeLayer { doc: env.doc, layer, size, offset, fill: None };
            *out = apply_inner(work, resize, env)?;
            return Ok(());
        }
        Command::CropImageToContent { .. } => {
            let visible = crate::merge::visible_layer(&work.state, LayerId(u64::MAX));
            let rect = crate::merge::content_rect(&visible).ok_or_else(|| EngineError::NotAllowed("cannot crop: the image has no content or is already cropped to it".into()))?;
            *out = apply_inner(work, Command::Crop { doc: env.doc, rect, delete_pixels: true }, env)?;
            return Ok(());
        }
        other => unreachable!("not a geometry command: {other:?}"),
    }
    Ok(())
}
