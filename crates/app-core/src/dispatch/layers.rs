//! `Session::dispatch` 的一部分:圖層、圖層清單與效果堆疊。

use crate::*;

impl Session {
    pub(crate) fn dispatch_layers(&self, intent: Intent, name: &'static str, t0: Instant, m: &Model) {
        let s = &self.0;
        let doc = self.0.doc;
        let active = m.layers.iter().find(|l| l.active).map(|l| l.id);
        let sync = |cmd: Command| match self.0.engine.execute(cmd) {
            Ok(_) => self.sync_done(name, t0),
            Err(e) => self.fail(e),
        };
        match intent {
            Intent::SelectLayer(layer) => self.select_layers(layer, vec![layer]),
            Intent::SelectLayersByName(ref term) => {
                let matches = match name_matcher(term) {
                    Ok(matches) => matches,
                    Err(e) => return self.fail(e),
                };
                let ids: Vec<LayerId> = m.layers.iter().filter(|l| matches(&l.name)).map(|l| l.id).collect();
                // Nothing matching leaves the selection as it is (this program always has a selected layer).
                match ids.first() {
                    Some(&first) => self.select_layers(first, ids),
                    None => self.edit_model(|m| m.message = Some("No layer matches".into())),
                }
            }
            Intent::ToggleLayerSelected(layer) => {
                let mut ids = self.selected_ids();
                match ids.iter().position(|&id| id == layer) {
                    // The last one stays selected.
                    Some(_) if ids.len() == 1 => {}
                    Some(i) => {
                        ids.remove(i);
                        let primary = active.filter(|a| *a != layer).unwrap_or(ids[0]);
                        self.select_layers(primary, ids);
                    }
                    None => {
                        ids.push(layer);
                        self.select_layers(layer, ids);
                    }
                }
            }
            Intent::ExtendLayerSelection(layer) => {
                // From the active layer to this one, in the order of the list.
                let at = |id: Option<LayerId>| m.layers.iter().position(|l| Some(l.id) == id);
                if let (Some(a), Some(b), Some(primary)) = (at(active), at(Some(layer)), active) {
                    self.select_layers(primary, m.layers[a.min(b)..=a.max(b)].iter().map(|l| l.id).collect());
                }
            }
            Intent::ToggleVisible(layer) => {
                let visible = m.layers.iter().find(|l| l.id == layer).is_some_and(|l| l.visible);
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { visible: Some(!visible), ..Default::default() } })
            }
            Intent::SetComponents(components) => match self.0.engine.execute(Command::SetComponents { doc, components }) {
                Ok(_) => self.sync_done(intent.name(), t0),
                Err(e) => self.fail(e),
            },
            Intent::DropLayer { layer, target, place } => {
                let commands: Vec<Command> = drop_moves(&m.layers, layer, target, place).into_iter().map(|(layer, to)| Command::MoveLayer { doc, layer, to }).collect();
                if !commands.is_empty() {
                    self.layer_batch(intent.name(), "Move Layer", commands);
                }
            }
            Intent::ToggleLock(layer, lock) => {
                let Some(l) = m.layers.iter().find(|l| l.id == layer) else { return };
                let patch = lock.patch(!lock.is_set(l));
                sync(Command::SetLayer { doc, layer, patch })
            }
            Intent::SetColorTag(layer, tag) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { color_tag: Some(tag), ..Default::default() } })
            }
            Intent::SetCompositeMode(layer, backdrop, own, union) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { clip_to_backdrop: Some(backdrop), clip_to_layer: Some(own), composite_union: Some(union), ..Default::default() } })
            }
            Intent::SetLayerSpace(layer, composite, space) => sync(Command::SetLayer { doc, layer, patch: space_patch(composite, space) }),
            Intent::SetLayerPosition(layer, offset) => {
                let Some(row) = m.layers.iter().find(|l| l.id == layer) else { return };
                self.host().edit("Layer Attributes", Command::ResizeLayer { doc, layer, size: row.size, offset, fill: None });
            }
            Intent::RenameLayer(layer, ref name) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { name: Some(name.clone()), ..Default::default() } })
            }
            Intent::SetBlend(layer, mode) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { blend: Some(mode), ..Default::default() } })
            }
            Intent::SetOpacity(layer, v) => {
                sync(Command::SetLayer { doc, layer, patch: LayerPatch { opacity: Some(v), ..Default::default() } })
            }
            Intent::AddLayer | Intent::AddLayerGroup => {
                let group = matches!(intent, Intent::AddLayerGroup);
                // `gimp_item_tree_get_insert_pos` with the active parent: into the active group (at its top), above the
                // active layer when that is inside a group. At the top level the new layer goes above everything
                // (GIMP puts it above the active layer; this app has always put it on top).
                let at = self.new_layer_position();
                let name = if group { format!("Layer Group {}", m.layers.iter().filter(|l| l.group).count() + 1) } else { format!("Layer {}", m.layers.len() + 1) };
                sync(Command::AddLayer { doc, name, kind: if group { LayerKind::Group } else { LayerKind::Raster }, at })
            }
            Intent::MergeGroup => {
                let Some(layer) = active else { return };
                self.host().edit("Merge Layer Group", Command::MergeGroup { doc, layer });
            }
            Intent::RemoveLayer(layer) => sync(Command::RemoveLayer { doc, layer }),
            // The copy becomes the active layer (`layers_duplicate_cmd_callback`), as with several layers.
            Intent::DuplicateLayer(layer) => {
                self.layer_batch(name, "Duplicate Layer", vec![Command::DuplicateLayer { doc, layer }]);
            }
            Intent::SetEffectBlend(layer, effect, opacity, mode) => sync(Command::SetEffectBlend { doc, layer, effect, opacity, mode }),
            Intent::ShowEffect(layer, effect, enabled) => sync(Command::SetEffect { doc, layer, effect, args: None, enabled: Some(enabled) }),
            Intent::RemoveEffect(layer, effect) => sync(Command::RemoveEffect { doc, layer, effect }),
            Intent::MergeEffects(layer) => sync(Command::MergeEffects { doc, layer, effect: None }),
            Intent::MoveEffect(layer, effect, to) => sync(Command::MoveEffect { doc, layer, effect, to }),
            Intent::MergeDown => {
                let Some(layer) = active else { return };
                self.host().edit("Merge Down", Command::MergeDown { doc, layer });
            }
            Intent::NewLayer { name, width, height, offset_x, offset_y, opacity, blend, fill } => {
                let at = self.new_layer_position();
                let name = if name.is_empty() { format!("Layer {}", m.layers.len() + 1) } else { name };
                let (size, offset) = (Size { w: width, h: height }, Point { x: offset_x, y: offset_y });
                sync(Command::NewLayer { doc, name, at, size, offset, opacity, blend, fill })
            }
            Intent::MergeVisibleWith { merge, discard_invisible, active_group_only } => {
                self.host().edit("Merge Visible Layers", Command::MergeVisibleLayers { doc, merge, discard_invisible, active_group_only });
            }
            Intent::ShowOnlyLayer(layer) => {
                let Some(target) = m.layers.iter().find(|l| l.id == layer) else { return };
                // `gimp_item_toggle_exclusive_visible`: its groups and itself are shown; visible siblings are hidden, and
                // if there are none, every sibling comes back.
                let siblings: Vec<_> = m.layers.iter().filter(|l| l.id != layer && l.parent == target.parent && !l.floating && !l.flags.lock_visibility).collect();
                let hide = siblings.iter().any(|l| l.visible);
                let mut shown = vec![layer];
                let mut parent = target.parent;
                while let Some(id) = parent {
                    shown.push(id);
                    parent = m.layers.iter().find(|l| l.id == id).and_then(|l| l.parent);
                }
                let show = |id: LayerId, on: bool| Command::SetLayer { doc, layer: id, patch: LayerPatch { visible: Some(on), ..Default::default() } };
                let mut commands: Vec<Command> = shown.iter().map(|&id| show(id, true)).collect();
                commands.extend(siblings.iter().filter(|l| l.visible == hide).map(|l| show(l.id, !hide)));
                self.host().edit_many("Set Item Exclusive Visibility", commands);
            }
            Intent::FlattenImage => {
                let background = self.host().background();
                self.host().edit("Flatten Image", Command::FlattenImage { doc, background });
            }
            Intent::RaiseLayer | Intent::LowerLayer | Intent::LayerToTop | Intent::LayerToBottom => {
                let Some(layer) = active else { return };
                // Layers only move among their siblings (the layers in the same group).
                let Some(me) = m.layers.iter().find(|l| l.id == layer) else { return };
                let siblings: Vec<LayerId> = m.layers.iter().filter(|l| l.parent == me.parent).map(|l| l.id).collect();
                let Some(i) = siblings.iter().position(|&id| id == layer) else { return };
                let last = siblings.len() - 1;
                let to = match intent {
                    Intent::RaiseLayer if i > 0 => LayerPosition::Above(siblings[i - 1]),
                    Intent::LowerLayer if i < last => LayerPosition::Below(siblings[i + 1]),
                    Intent::LayerToTop if i > 0 => LayerPosition::Above(siblings[0]),
                    Intent::LayerToBottom if i < last => LayerPosition::Below(siblings[last]),
                    _ => return, // already as far as it goes
                };
                self.host().edit("Move Layer", Command::MoveLayer { doc, layer, to });
            }
            Intent::AddAlphaChannel => {
                let Some(layer) = active else { return };
                self.host().edit("Add Alpha Channel", Command::AddAlphaChannel { doc, layer });
            }
            Intent::RemoveAlphaChannel => {
                let Some(layer) = active else { return };
                self.host().edit("Remove Alpha Channel", Command::RemoveAlphaChannel { doc, layer });
            }
            Intent::LayersToImageSize => {
                let Some(row) = m.layers.iter().find(|l| l.active) else { return };
                let (w, h) = self.image_size();
                self.host().edit("Layer to Image Size", Command::ResizeLayer { doc, layer: row.id, size: Size { w, h }, offset: row.offset, fill: None });
            }
            // `layers_crop_to_selection`: every selected layer takes the selection's bounds.
            Intent::LayersToSelection => {
                let Some(r) = m.selection_bounds else { return self.fail("Cannot crop because the current selection is empty") };
                let commands: Vec<Command> = m
                    .layers
                    .iter()
                    .filter(|l| l.selected || l.active)
                    .map(|l| Command::ResizeLayer { doc, layer: l.id, size: Size { w: r.w, h: r.h }, offset: Point { x: l.offset.x - r.x, y: l.offset.y - r.y }, fill: None })
                    .collect();
                self.host().edit_many("Crop Layer to Selection", commands);
            }
            Intent::OpenAsLayers(path) => {
                let at = active.map_or(LayerPosition::Top, LayerPosition::Above);
                self.host().edit("Open as Layers", Command::ImportLayers { doc, path, at });
            }
            Intent::OpenAsLinkLayer(path) => {
                let at = active.map_or(LayerPosition::Top, LayerPosition::Above);
                self.host().edit("Open as Link Layer", Command::ImportLinkLayer { doc, path, at });
            }
            Intent::ReloadLinkLayer => {
                let commands: Vec<Command> = m.layers.iter().filter(|l| (l.selected || l.active) && l.link).map(|l| Command::ReloadLink { doc, layer: l.id }).collect();
                if commands.is_empty() {
                    return self.fail("No link layer is selected");
                }
                for c in commands {
                    self.host().edit("Reload Linked Layer", c);
                }
            }
            Intent::OffsetLayer { x, y, edge } => {
                let Some(layer) = active else { return };
                if s.task.lock().unwrap().is_some() {
                    self.fail("a task is already running");
                    return;
                }
                // `GimpOffsetType`: 0 fill with the colour (the dialog passes the background), 1 transparent, 2 wrap.
                let (kind, color) = match edge {
                    OffsetEdge::Background => (0, Some(self.host().background())),
                    OffsetEdge::Transparent => (1, None),
                    OffsetEdge::Wrap => (2, None),
                };
                let mut call = ProcedureCall::new("gimp:offset");
                call.args.push(("x".into(), Value::Int(x.into())));
                call.args.push(("y".into(), Value::Int(y.into())));
                call.args.push(("type".into(), Value::Int(kind)));
                if let Some(c) = color {
                    call.args.push(("color".into(), Value::Color(c)));
                }
                self.start_task("Offset", Command::ApplyFilter { doc, layer, filter: call, region: None }, name, t0);
            }
            Intent::MergeVisibleLayers => {
                let merge = gimp_engine::command::MergeType::default();
                self.host().edit("Merge Visible Layers", Command::MergeVisibleLayers { doc, merge, discard_invisible: false, active_group_only: true });
            }
            Intent::NewFromVisible => self.host().edit("New from Visible", Command::NewLayerFromVisible { doc }),
            Intent::SelectAdjacentLayer(step) => {
                // `action_select_object`: among the layers beside the active one (the list runs top to bottom).
                let Some(current) = m.layers.iter().find(|l| l.active) else { return };
                let siblings: Vec<LayerId> = m.layers.iter().filter(|l| l.parent == current.parent).map(|l| l.id).collect();
                let Some(at) = siblings.iter().position(|&id| id == current.id) else { return };
                let to = match step {
                    LayerStep::Previous => at.saturating_sub(1),
                    LayerStep::Next => (at + 1).min(siblings.len() - 1),
                    LayerStep::Top => 0,
                    LayerStep::Bottom => siblings.len() - 1,
                };
                if to != at {
                    self.select_layers(siblings[to], vec![siblings[to]]);
                }
            }
            Intent::AnchorFloating => self.host().edit("Anchor Floating Selection", Command::AnchorFloating { doc }),
            Intent::CancelFloating => self.host().edit("Cancel Floating Selection", Command::CancelFloating { doc }),
            Intent::FloatingToLayer => self.host().edit("Floating Selection to Layer", Command::FloatingToLayer { doc }),
            _ => unreachable!("not a layers intent: {}", intent.name()),
        }
        self.refresh();
    }
}
