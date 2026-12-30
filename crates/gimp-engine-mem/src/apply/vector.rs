//! `apply_inner` 的一部分:文字、向量圖層與路徑。

use super::*;

pub(super) fn apply(work: &mut Work, cmd: Command, env: &Env<'_>, out: &mut CommandOutcome) -> Result<()> {
    match cmd {
        Command::AddTextLayer { mut text, at, .. } => {
            text.dpi = work.state.resolution.y as f32;
            let r = crate::text::render(&text)?;
            let name: String = text.text.lines().next().unwrap_or("Text").chars().take(48).collect();
            let (format, light) = (work.state.format, work.state.light());
            let mut layer = Layer::new(work.new_layer_id(), name, r.size).with_format(format, light);
            layer.kind = LayerKind::Text;
            layer.offset = at;
            crate::text::paint(&mut layer, &r, text.color, format, light);
            layer.text = Some(std::sync::Arc::new(text));
            out.created_layers.push(layer.id);
            // GIMP 把新圖層放在目前圖層的上面。
            let position = match work.state.active.filter(|&a| work.state.index_of(a).is_some()) {
                Some(above) => gimp_engine::command::LayerPosition::Above(above),
                None => gimp_engine::command::LayerPosition::Top,
            };
            work.state.active = Some(layer.id);
            work.mark_dirty(layer.doc_rect());
            work.insert_at(layer, position, env.doc)?;
            work.mark_structure();
        }
        Command::SetText { layer, mut text, .. } => {
            text.dpi = work.state.resolution.y as f32;
            let (format, light) = (work.state.format, work.state.light());
            let before = {
                let l = work.layer(layer, env.doc)?;
                if l.text.is_none() {
                    return Err(EngineError::NotAllowed("the layer is not a text layer".into()));
                }
                if l.locked {
                    return Err(EngineError::NotAllowed("layer is locked".into()));
                }
                l.doc_rect()
            };
            let r = crate::text::render(&text)?;
            let l = work.state.layer_mut(layer).expect("checked");
            crate::text::paint(l, &r, text.color, format, light);
            l.name = text.text.lines().next().unwrap_or("Text").chars().take(48).collect();
            l.text = Some(std::sync::Arc::new(text));
            let after = l.doc_rect();
            work.mark_dirty(before);
            work.mark_dirty(after);
            work.mark_structure();
        }
        Command::AddVectorLayer { params, .. } => {
            let path = find_path_mut(&mut work.state, params.path)?;
            let (name, strokes) = (path.name.clone(), path.strokes.clone());
            let (canvas, format, light) = (work.state.size, work.state.format, work.state.light());
            let mut layer = Layer::new(work.new_layer_id(), name, canvas).with_format(format, light);
            crate::vector::render(&mut layer, std::sync::Arc::new(params), strokes, canvas, format, light);
            out.created_layers.push(layer.id);
            let position = match work.state.active.filter(|&a| work.state.index_of(a).is_some()) {
                Some(above) => gimp_engine::command::LayerPosition::Above(above),
                None => gimp_engine::command::LayerPosition::Top,
            };
            work.state.active = Some(layer.id);
            work.mark_dirty(layer.doc_rect());
            work.insert_at(layer, position, env.doc)?;
            work.mark_structure();
        }
        Command::SetVectorLayer { layer, params, .. } => {
            let strokes = find_path_mut(&mut work.state, params.path)?.strokes.clone();
            let (canvas, format, light) = (work.state.size, work.state.format, work.state.light());
            let l = work.layer(layer, env.doc)?;
            if l.vector.is_none() {
                return Err(EngineError::NotAllowed("the layer is not a vector layer".into()));
            }
            if l.locked {
                return Err(EngineError::NotAllowed("layer is locked".into()));
            }
            let before = l.doc_rect();
            let l = work.state.layer_mut(layer).expect("checked");
            crate::vector::render(l, std::sync::Arc::new(params), strokes, canvas, format, light);
            let after = l.doc_rect();
            work.mark_dirty(before);
            work.mark_dirty(after);
            work.mark_structure();
        }
        Command::Rasterize { layer, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            if l.text.is_none() && l.link.is_none() {
                return Err(EngineError::NotAllowed("only text and link layers can be rasterized".into()));
            }
            crate::imgxform::rasterize(l);
            work.mark_structure();
        }
        Command::RevertRasterize { layer, .. } => {
            let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(env.doc, layer))?;
            let Some(was) = l.rasterized.take() else { return Err(EngineError::NotAllowed("the layer was not rasterized".into())) };
            (l.kind, l.generation) = (was.kind.clone(), crate::state::next_gen());
            if let Some(link) = &was.link {
                (l.tiles, l.size) = (link.rendered.clone(), was.size);
                l.link = Some(link.clone());
                let rect = l.doc_rect();
                work.mark_dirty(rect);
            }
            work.mark_structure();
            if let Some(text) = was.text.clone() {
                let l = work.state.layer_mut(layer).expect("checked");
                l.text = Some(text.clone());
                *out = apply_inner(work, Command::SetText { doc: env.doc, layer, text: (*text).clone() }, env)?;
                return Ok(());
            }
        }
        Command::EditPath { strokes, .. } => {
            let id = match work.state.active_path.filter(|id| work.state.paths.iter().any(|p| p.id == *id)) {
                Some(id) => id,
                None => {
                    let id = crate::path::next_id(&work.state.paths);
                    work.state.paths.push(gimp_engine::PathInfo { id, name: "Unnamed".into(), visible: true, strokes: vec![], color_tag: 0, locks: Default::default() });
                    work.state.active_path = Some(id);
                    id
                }
            };
            let path = find_path_mut(&mut work.state, id)?;
            if path.locks.strokes {
                return Err(EngineError::NotAllowed("the path's strokes are locked".into()));
            }
            path.strokes = strokes;
            work.mark_structure();
        }
        Command::SetActivePath { path, .. } => {
            if let Some(id) = path {
                find_path_mut(&mut work.state, id)?;
            }
            work.state.active_path = path;
            work.mark_structure();
        }
        Command::SetItemColorTag { item, tag, .. } => {
            let tag = tag.min(8);
            match item {
                gimp_engine::command::TaggedItem::Channel(id) => {
                    work.state.channels.iter_mut().find(|c| c.id == id).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into()))?.color_tag = tag;
                }
                gimp_engine::command::TaggedItem::Path(id) => find_path_mut(&mut work.state, id)?.color_tag = tag,
            }
            work.mark_structure();
        }
        Command::SetPathLock { path, strokes, position, visibility, .. } => {
            let locks = &mut find_path_mut(&mut work.state, path)?.locks;
            locks.strokes = strokes.unwrap_or(locks.strokes);
            locks.position = position.unwrap_or(locks.position);
            locks.visibility = visibility.unwrap_or(locks.visibility);
            work.mark_structure();
        }
        Command::SetPathVisible { path, visible, .. } => {
            if find_path_mut(&mut work.state, path)?.locks.visibility {
                return Err(EngineError::NotAllowed("the path's visibility is locked".into()));
            }
            find_path_mut(&mut work.state, path)?.visible = visible;
            work.mark_structure();
        }
        Command::RenamePath { path, name, .. } => {
            if name.trim().is_empty() {
                return Err(EngineError::NotAllowed("a path needs a name".into()));
            }
            find_path_mut(&mut work.state, path)?.name = name;
            work.mark_structure();
        }
        Command::DuplicatePath { path, .. } => {
            let at = work.state.paths.iter().position(|p| p.id == path).ok_or_else(|| EngineError::NotAllowed("the path does not exist".into()))?;
            let mut copy = work.state.paths[at].clone();
            copy.id = crate::path::next_id(&work.state.paths);
            copy.name = format!("{} copy", copy.name);
            work.state.active_path = Some(copy.id);
            work.state.paths.insert(at + 1, copy);
            work.mark_structure();
        }
        Command::AddPath { name, strokes, .. } => {
            add_path(work, &name, strokes);
        }
        Command::MovePath { path, by, .. } => {
            let at = work.state.paths.iter().position(|p| p.id == path).ok_or_else(|| EngineError::NotAllowed("the path does not exist".into()))?;
            let to = at.saturating_add_signed(by as isize).min(work.state.paths.len() - 1);
            let p = work.state.paths.remove(at);
            work.state.paths.insert(to, p);
            work.mark_structure();
        }
        Command::MergeVisiblePaths { .. } => {
            if work.state.paths.iter().filter(|p| p.visible).count() < 2 {
                return Err(EngineError::NotAllowed("there must be at least two visible paths to merge".into()));
            }
            // 合併後用第一條的名稱與位置。
            let at = work.state.paths.iter().position(|p| p.visible).expect("counted above");
            let mut target = work.state.paths[at].clone();
            target.strokes = work.state.paths.iter().filter(|p| p.visible).flat_map(|p| p.strokes.clone()).collect();
            target.id = crate::path::next_id(&work.state.paths);
            work.state.paths.retain(|p| !p.visible);
            work.state.active_path = Some(target.id);
            work.state.paths.insert(at, target);
            work.mark_structure();
        }
        Command::ImportPaths { svg, merge, scale, .. } => {
            let paths = crate::svg_paths::import(&svg, work.state.size, work.state.resolution, merge, scale)?;
            for (name, strokes) in paths {
                add_path(work, &name, strokes);
            }
        }
        Command::DeletePath { path, .. } => {
            let at = work.state.paths.iter().position(|p| p.id == path).ok_or_else(|| EngineError::NotAllowed("the path does not exist".into()))?;
            work.state.paths.remove(at);
            if work.state.active_path == Some(path) {
                work.state.active_path = None;
            }
            work.mark_structure();
        }
        Command::SelectionToPath { options, .. } => {
            let sel = work.state.selection.clone().ok_or_else(|| EngineError::NotAllowed("there is no selection to convert".into()))?;
            let strokes = crate::path::from_selection(&sel, &options);
            if strokes.is_empty() {
                return Err(EngineError::NotAllowed("the selection has no outline".into()));
            }
            let id = crate::path::next_id(&work.state.paths);
            work.state.paths.push(gimp_engine::PathInfo { id, name: "Selection".into(), visible: true, strokes, color_tag: 0, locks: Default::default() });
            work.state.active_path = Some(id);
            work.mark_structure();
        }
        Command::TextToPath { layer, along, .. } => {
            let l = work.state.layers.iter().find(|l| l.id == layer).ok_or_else(|| EngineError::NotAllowed("the layer does not exist".into()))?;
            let text = l.text.clone().ok_or_else(|| EngineError::NotAllowed("the layer is not a text layer".into()))?;
            let (name, (mut ox, mut oy), height) = (l.name.clone(), (l.offset.x as f32, l.offset.y as f32), l.size.h as f32);
            let mut strokes = crate::text::outline_strokes(&text)?;
            if let Some(target) = along {
                let target = find_path_mut(&mut work.state, target)?.strokes.clone();
                // GIMP 直接拿圖層座標的輪廓去彎,結果已落在目標路徑上(影像座標),不再加圖層位置。
                crate::path::warp_along(&target, &mut strokes, 0.5 * height)?;
                (ox, oy) = (0.0, 0.0);
            }
            // 輪廓是圖層座標,路徑是影像座標。
            for s in &mut strokes {
                for n in &mut s.nodes {
                    for p in [&mut n.pos, &mut n.handle_in, &mut n.handle_out] {
                        *p = (p.0 + ox, p.1 + oy);
                    }
                }
            }
            let id = crate::path::next_id(&work.state.paths);
            work.state.paths.push(gimp_engine::PathInfo { id, name, visible: true, strokes, color_tag: 0, locks: Default::default() });
            work.state.active_path = Some(id);
            work.mark_structure();
        }
        Command::TransformPath { matrix, .. } => {
            let id = work.state.active_path.ok_or_else(|| EngineError::NotAllowed("there is no active path".into()))?;
            let m = crate::transform::widen(matrix);
            // 錨點與控制柄逐點變形;越過地平線的點沒有位置,整個指令拒絕。
            let path = find_path_mut(&mut work.state, id)?;
            if path.locks.position || path.locks.strokes {
                return Err(EngineError::NotAllowed("the path is locked".into()));
            }
            let strokes = &mut path.strokes;
            if strokes.iter().flat_map(|s| &s.nodes).any(|n| [n.pos, n.handle_in, n.handle_out].iter().any(|p| crate::transform::map(&m, p.0 as f64, p.1 as f64).is_none())) {
                return Err(EngineError::NotAllowed("the transformation goes past the horizon".into()));
            }
            let map = |p: (f32, f32)| crate::transform::map(&m, p.0 as f64, p.1 as f64).map_or(p, |q| (q.0 as f32, q.1 as f32));
            for stroke in strokes {
                for n in &mut stroke.nodes {
                    (n.pos, n.handle_in, n.handle_out) = (map(n.pos), map(n.handle_in), map(n.handle_out));
                }
            }
            work.mark_structure();
        }
        Command::DrawShape { layer, new_layer, fallback, strokes, fill, fill_pattern, stroke, .. } => {
            if strokes.iter().all(|s| s.nodes.len() < 2) {
                return Err(EngineError::NotAllowed("not enough points to draw".into()));
            }
            let target = work.layer(layer, env.doc)?;
            let drawable = !target.locked && target.kind == LayerKind::Raster && target.link.is_none();
            let new_layer = new_layer.or_else(|| (!drawable).then_some(fallback));
            // 新圖層是向量圖層(`gimp_shape_tool_button_release`):路徑留在清單裡、名稱同形狀,一起算一個復原步驟。
            if let Some(name) = new_layer {
                add_path(work, &name, strokes);
                let path = work.state.paths[0].id;
                work.state.active = Some(layer);
                let stroke = stroke.map(|(color, width, style)| gimp_engine::VectorStroke { width, color, style });
                let params = gimp_engine::VectorParams { path, fill, fill_pattern, stroke };
                *out = apply_inner(work, Command::AddVectorLayer { doc: env.doc, params }, env)?;
                return Ok(());
            }
            if let Some(color) = fill {
                let mask = crate::path::to_selection(work.state.size, &strokes);
                paint_path_mask(work, env, layer, color, fill_pattern.as_deref(), mask)?;
            }
            if let Some((color, width, style)) = stroke.filter(|s| s.1 > 0.0) {
                let mask = crate::path::stroke_mask(work.state.size, &strokes, width, &style);
                paint_path_mask(work, env, layer, color, style.pattern.as_deref(), mask)?;
            }
        }
        Command::FillPath { layer, path, color, .. } => {
            let strokes = find_path_mut(&mut work.state, path)?.strokes.clone();
            if strokes.is_empty() {
                return Err(EngineError::NotAllowed("not enough points to fill".into()));
            }
            let mask = crate::path::to_selection(work.state.size, &strokes);
            paint_path_mask(work, env, layer, color, None, mask)?;
        }
        Command::StrokePath { layer, path, width, color, style, .. } => {
            let strokes = find_path_mut(&mut work.state, path)?.strokes.clone();
            if strokes.is_empty() {
                return Err(EngineError::NotAllowed("not enough points to stroke".into()));
            }
            let mask = crate::path::stroke_mask(work.state.size, &strokes, width as f32, &style);
            paint_path_mask(work, env, layer, color, style.pattern.as_deref(), mask)?;
        }
        other => unreachable!("not a vector command: {other:?}"),
    }
    Ok(())
}
