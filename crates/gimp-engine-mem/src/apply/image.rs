//! `apply_inner` 的一部分:影像層級的資料:中繼資料、參考線、取樣點、格線、解析度、色彩與精度。

use super::*;

pub(super) fn apply(work: &mut Work, cmd: Command, env: &Env<'_>, out: &mut CommandOutcome) -> Result<()> {
    match cmd {
        Command::SetMetadata { values, .. } => {
            work.state.extra = std::sync::Arc::new(crate::metadata::with_fields(&work.state.extra, &values));
            work.mark_structure();
        }
        Command::AddGuide { orientation, position, .. } => {
            let id = next_guide_id();
            work.state.guides.push(Guide { id, orientation, position, style: GuideStyle::Normal });
            work.structure_changed = true;
            out.created_guides.push(id);
        }
        Command::SetImageComment { comment, .. } => {
            if work.state.comment != comment {
                work.state.comment = comment;
                work.mark_structure();
            }
        }
        Command::SetResolution { resolution, unit, .. } => {
            use gimp_engine::model::{MAX_RESOLUTION, MIN_RESOLUTION};
            let bad = |v: f64| !(MIN_RESOLUTION..=MAX_RESOLUTION).contains(&v);
            if bad(resolution.x) || bad(resolution.y) {
                return Err(EngineError::InvalidArgument { name: "resolution".into(), reason: format!("resolution must be {MIN_RESOLUTION} to {MAX_RESOLUTION} ppi") });
            }
            let cur = work.state.resolution;
            let moved = (cur.x - resolution.x).abs() >= 1e-5 || (cur.y - resolution.y).abs() >= 1e-5;
            if moved || work.state.unit != unit {
                work.state.resolution = if moved { resolution } else { cur };
                work.state.unit = unit;
                work.structure_changed = true;
            }
        }
        Command::AssignProfile { profile, .. } => crate::colormgmt::assign(work, profile)?,
        Command::ConvertProfile { profile, intent, black_point_compensation, .. } => crate::colormgmt::convert(work, profile, intent, black_point_compensation, env)?,
        Command::SetGrid { grid, .. } => {
            let max = gimp_engine::model::MAX_GRID;
            let bad = |v: f64, lo: f64| !(lo..=max).contains(&v);
            if bad(grid.xspacing, 0.0) || bad(grid.yspacing, 0.0) || bad(grid.xoffset, -max) || bad(grid.yoffset, -max) {
                return Err(EngineError::InvalidArgument { name: "grid".into(), reason: format!("spacing must be 0 to {max} and offset -{max} to {max}") });
            }
            if work.state.grid != grid {
                work.state.grid = grid;
                work.structure_changed = true;
            }
        }
        Command::AddSamplePoint { x, y, .. } => {
            let size = work.state.size;
            if x < 0 || y < 0 || x >= size.w as i32 || y >= size.h as i32 {
                return Err(EngineError::NotAllowed("a sample point must be inside the image".into()));
            }
            let id = gimp_engine::SamplePointId(work.state.sample_points.iter().map(|p| p.id.0).max().map_or(1, |m| m + 1));
            work.state.sample_points.push(gimp_engine::SamplePoint { id, x, y, pick_mode: Default::default() });
            work.structure_changed = true;
        }
        Command::MoveSamplePoint { id, x, y, .. } => {
            let size = work.state.size;
            if x < 0 || y < 0 || x >= size.w as i32 || y >= size.h as i32 {
                return Err(EngineError::NotAllowed("a sample point must be inside the image".into()));
            }
            let p = work.state.sample_points.iter_mut().find(|p| p.id == id).ok_or_else(|| EngineError::NotAllowed("the sample point does not exist".into()))?;
            (p.x, p.y) = (x, y);
            work.structure_changed = true;
        }
        Command::SetSamplePointMode { id, mode, .. } => {
            let p = work.state.sample_points.iter_mut().find(|p| p.id == id).ok_or_else(|| EngineError::NotAllowed("the sample point does not exist".into()))?;
            p.pick_mode = mode;
            work.structure_changed = true;
        }
        Command::RemoveSamplePoint { id, .. } => {
            let at = work.state.sample_points.iter().position(|p| p.id == id).ok_or_else(|| EngineError::NotAllowed("the sample point does not exist".into()))?;
            work.state.sample_points.remove(at);
            work.structure_changed = true;
        }
        Command::MoveGuide { guide, position, .. } => {            let g = work.state.guides.iter_mut().find(|g| g.id == guide).ok_or_else(|| no_guide(guide))?;
            g.position = position;
            work.structure_changed = true;
        }
        Command::RemoveGuide { guide, .. } => {
            let at = work.state.guides.iter().position(|g| g.id == guide).ok_or_else(|| no_guide(guide))?;
            work.state.guides.remove(at);
            work.structure_changed = true;
        }
        Command::ConvertToIndexed { palette, dither, dither_alpha, dither_text, remove_unused, .. } => {
            if work.state.colormap.is_some() {
                return Err(EngineError::NotAllowed("the image is already indexed".into()));
            }
            if work.state.format.precision != gimp_engine::Precision::U8 || work.state.light().raw() {
                return Err(EngineError::NotAllowed("only 8-bit non-linear images can be converted to indexed".into()));
            }
            let mut planes: Vec<crate::indexed::Plane> = work
                .state
                .layers
                .iter()
                .filter(|l| l.kind != LayerKind::Group)
                .map(|l| {
                    let (w, h) = (l.size.w as usize, l.size.h as usize);
                    let mut rgba = vec![0u8; w * h * 4];
                    for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
                        crate::clone::read(l, (i % w) as i32, (i / w) as i32, px);
                    }
                    crate::indexed::Plane { w, h, offset: (l.offset.x, l.offset.y), rgba, dither: dither_text || l.text.is_none() }
                })
                .collect();
            let map = crate::indexed::convert(&mut planes, &palette, dither, dither_alpha, remove_unused).ok_or_else(|| EngineError::NotAllowed("the palette is empty".into()))?;
            for (l, plane) in work.state.layers.iter_mut().filter(|l| l.kind != LayerKind::Group).zip(planes) {
                let (w, h) = (plane.w as i32, plane.h as i32);
                for coord in Layer::coords_in(l.local_rect()) {
                    let tr = Layer::tile_rect(coord);
                    let tile = l.tile_for_write(coord);
                    for y in tr.y.max(0)..(tr.y + tr.h as i32).min(h) {
                        let (x0, x1) = (tr.x.max(0), (tr.x + tr.w as i32).min(w));
                        let at = ((y - tr.y) * STORE_TILE as i32 + x0 - tr.x) as usize * 4;
                        let from = (y * w + x0) as usize * 4;
                        let n = (x1 - x0).max(0) as usize * 4;
                        tile[at..at + n].copy_from_slice(&plane.rgba[from..from + n]);
                    }
                }
            }
            // 灰階影像轉完是 RGB 色表。
            work.state.format = gimp_engine::PixelFormat::RGBA8;
            work.state.colormap = Some(map);
            let size = work.state.size;
            work.mark_dirty(Rect::new(0, 0, size.w, size.h));
            work.mark_structure();
        }
        Command::EditColormap { change, .. } => edit_colormap(work, change)?,
        Command::ConvertToRgb { .. } => {
            if work.state.format.is_gray() {
                crate::convert_image::gray_to_rgb(work)?;
            } else if work.state.colormap.take().is_none() {
                return Err(EngineError::NotAllowed("the image is already RGB".into()));
            }
            work.mark_structure();
        }
        Command::ConvertToGrayscale { .. } => crate::convert_image::to_grayscale(work)?,
        Command::ConvertPrecision { precision, linear, dither, text_dither, .. } => crate::convert_image::convert_precision(work, precision, linear, dither, text_dither)?,
        Command::SetUseSrgbProfile { on, .. } => crate::convert_image::use_srgb_profile(work, on)?,
        other => unreachable!("not an image command: {other:?}"),
    }
    Ok(())
}
