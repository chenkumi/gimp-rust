//! `Session::dispatch` 的一部分:選取區。

use crate::*;

impl Session {
    pub(crate) fn dispatch_selection(&self, intent: Intent, m: &Model) {
        let doc = self.0.doc;
        let active = m.layers.iter().find(|l| l.active).map(|l| l.id);
        match intent {
            Intent::SelectByColorAt { x, y, op } => {
                let Some(layer) = active else { return };
                let options = gimp_engine::command::WandOptions { contiguous: false, ..Default::default() };
                self.host().edit("Select by Color", Command::Select { doc, op, shape: SelectionShape::Wand { layer, at: gimp_engine::Point { x, y }, options } });
            }
            Intent::DistortSelection { threshold, spread, granularity, smooth, smooth_h, smooth_v } => {
                // The script draws its noise from `msrg-rand`; the seed comes from the clock.
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
                self.host().edit("Distort Selection", Command::DistortSelection { doc, threshold, spread, granularity, smooth, smooth_h, smooth_v, seed })
            }
            Intent::SelectionToPath(options) => self.host().edit("Selection to Path", Command::SelectionToPath { doc, options }),
            Intent::ShowSelection(on) => self.edit_model(|m| m.show_selection = on),
            Intent::SelectAll => self.queue_select("Select All", SelectionShape::All),
            Intent::SelectNone => self.queue_select("Select None", SelectionShape::None),
            Intent::SelectInvert => self.queue_select("Invert Selection", SelectionShape::Invert),
            Intent::FeatherSelection => {
                let radius = self.model().select_radius as f32;
                self.queue_select("Feather Selection", SelectionShape::Feather { radius });
            }
            Intent::GrowSelection => {
                let radius = self.model().select_radius;
                self.queue_select("Grow Selection", SelectionShape::Grow { radius });
            }
            Intent::ShrinkSelection => {
                let radius = self.model().select_radius;
                self.queue_select("Shrink Selection", SelectionShape::Shrink { radius });
            }
            Intent::BorderSelection => {
                let m = self.model();
                let shape = SelectionShape::Border { radius: m.select_radius, style: m.border_style, edge_lock: m.border_edge_lock };
                self.queue_select("Border Selection", shape);
            }
            Intent::SharpenSelection => self.queue_select("Sharpen Selection", SelectionShape::Sharpen),
            Intent::RemoveHoles => self.queue_select("Remove Holes", SelectionShape::RemoveHoles),
            Intent::SetBorderStyle(v) => self.edit_model(|m| m.border_style = v),
            Intent::SetBorderEdgeLock(v) => self.edit_model(|m| m.border_edge_lock = v),
            Intent::FloatSelection => {
                let Some(layer) = active else { return };
                self.host().edit("Float Selection", Command::FloatSelection { doc, layer });
            }
            Intent::CopyFloatSelection => {
                let Some(layer) = active else { return };
                self.host().edit("Float Selection", Command::CopyFloatSelection { doc, layer });
            }
            Intent::SetSelectRadius(v) => self.edit_model(|m| m.select_radius = v.clamp(1, 500)),
            _ => unreachable!("not a selection intent: {}", intent.name()),
        }
        self.refresh();
    }
}
