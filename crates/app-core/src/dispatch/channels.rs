//! `Session::dispatch` 的一部分:色版、圖層遮罩、快速遮罩與取樣點。

use crate::*;

impl Session {
    pub(crate) fn dispatch_channels(&self, intent: Intent, name: &'static str, t0: Instant, m: &Model) {
        let s = &self.0;
        let doc = self.0.doc;
        let active = m.layers.iter().find(|l| l.active).map(|l| l.id);
        let sync = |cmd: Command| match self.0.engine.execute(cmd) {
            Ok(_) => self.sync_done(name, t0),
            Err(e) => self.fail(e),
        };
        match intent {
            Intent::SetChannelLock { channel, pixels, position } => self.host().edit("Lock/Unlock Channel", Command::SetChannelLock { doc, channel, pixels, position }),
            Intent::AlphaToSelection(op) => {
                let Some(layer) = active else { return };
                self.host().edit("Alpha to Selection", Command::Select { doc, op, shape: SelectionShape::FromLayerAlpha(layer) });
            }
            Intent::AddLayerMask(init, invert) => {
                let Some(layer) = active else { return };
                sync(Command::SetLayerMask { doc, layer, mask: Some(init), invert })
            }
            Intent::ApplyLayerMask => {
                let Some(layer) = active else { return };
                sync(Command::ApplyLayerMask { doc, layer })
            }
            Intent::DeleteLayerMask => {
                let Some(layer) = active else { return };
                sync(Command::SetLayerMask { doc, layer, mask: None, invert: false })
            }
            Intent::MaskFromPath { path, feather } => {
                let Some(layer) = active else { return };
                sync(Command::SetVectorMask { doc, layer, path, feather })
            }
            Intent::ToggleMask(flag) => {
                let Some(l) = m.layers.iter().find(|l| l.active) else { return };
                let layer = l.id;
                if flag == MaskFlag::ShapesEffects {
                    let patch = gimp_engine::command::LayerPatch { mask_before_effects: Some(!l.flags.mask_before_effects), ..Default::default() };
                    sync(Command::SetLayer { doc, layer, patch });
                    return;
                }
                let (show, edit, apply) = match flag {
                    MaskFlag::Show => (Some(!l.mask_show), None, None),
                    MaskFlag::Edit => (None, Some(!l.mask_edit), None),
                    MaskFlag::Disable => (None, None, Some(!l.mask_apply)),
                    MaskFlag::ShapesEffects => unreachable!("handled above"),
                };
                sync(Command::SetMaskState { doc, layer, show, edit, apply })
            }
            Intent::SelectEditTarget { layer, mask } => {
                let has_mask = m.layers.iter().any(|l| l.id == layer && l.has_mask);
                let result = s.engine.execute(Command::SetActiveLayer { doc, layer }).and_then(|_| {
                    if has_mask {
                        s.engine.execute(Command::SetMaskState { doc, layer, show: None, edit: Some(mask), apply: None })
                    } else {
                        Ok(Default::default())
                    }
                });
                match result {
                    Ok(_) => self.sync_done(name, t0),
                    Err(e) => self.fail(e),
                }
            }
            Intent::SaveToChannel => self.host().edit("Selection to Channel", Command::SaveSelectionToChannel { doc }),
            Intent::ChannelToSelection(channel, op) => self.host().edit("Channel to Selection", Command::Select { doc, op, shape: SelectionShape::FromChannel(channel) }),
            Intent::RenameChannel(channel, name) => self.host().edit("Rename Channel", Command::RenameChannel { doc, channel, name }),
            Intent::DuplicateChannel(channel) => self.host().edit("Duplicate Channel", Command::DuplicateChannel { doc, channel }),
            Intent::DeleteChannel(channel) => self.host().edit("Delete Channel", Command::DeleteChannel { doc, channel }),
            Intent::AddSamplePoint { x, y } => self.host().edit("Add Sample Point", Command::AddSamplePoint { doc, x, y }),
            Intent::RemoveSamplePoint(id) => self.host().edit("Remove Sample Point", Command::RemoveSamplePoint { doc, id }),
            Intent::MoveSamplePoint(id, x, y) => self.host().edit("Move Sample Point", Command::MoveSamplePoint { doc, id, x, y }),
            Intent::SetSamplePointMode(id, mode) => self.host().edit("Change Sample Point Mode", Command::SetSamplePointMode { doc, id, mode }),
            Intent::LayerFromChannel(channel) => self.host().edit("Drop New Layer", Command::LayerFromChannel { doc, channel }),
            Intent::NewChannel => self.host().edit("New Channel", Command::NewChannel { doc }),
            Intent::MoveChannel(channel, by) => self.host().edit("Move Channel", Command::MoveChannel { doc, channel, by }),
            Intent::MaskToSelection(op) => {
                let Some(layer) = active else { return };
                self.host().edit("Mask to Selection", Command::Select { doc, op, shape: SelectionShape::FromLayerMask(layer) });
            }
            Intent::SelectChannel(channel) => sync(Command::SetActiveChannel { doc, channel }),
            Intent::SetChannelProps { channel, visible, color, show_masked } => self.host().edit("Edit Channel Attributes", Command::SetChannelProps { doc, channel, visible, color, show_masked }),
            Intent::ToggleQuickMask => self.host().edit("Toggle Quick Mask", Command::SetQuickMask { doc, enabled: !m.quick_mask }),
            Intent::SetQuickMaskInverted(inverted) => self.host().edit("Configure Quick Mask", Command::SetQuickMaskInverted { doc, inverted }),
            Intent::SetQuickMaskColor(color) => {
                self.edit_model(|m| m.quick_mask_color = Some(color));
                self.host().edit("Configure Quick Mask", Command::SetQuickMaskColor { doc, color });
            }
            _ => unreachable!("not a channels intent: {}", intent.name()),
        }
        self.refresh();
    }
}
