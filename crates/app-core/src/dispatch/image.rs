//! `Session::dispatch` 的一部分:影像層級:尺寸、翻轉旋轉、裁切、色彩模式與色彩管理。

use crate::*;

impl Session {
    pub(crate) fn dispatch_image(&self, intent: Intent, name: &'static str, t0: Instant, m: &Model) {
        let doc = self.0.doc;
        let active = m.layers.iter().find(|l| l.active).map(|l| l.id);
        let sync = |cmd: Command| match self.0.engine.execute(cmd) {
            Ok(_) => self.sync_done(name, t0),
            Err(e) => self.fail(e),
        };
        match intent {
            Intent::ResizeCanvas { width, height, offset_x, offset_y } => {
                let (size, offset) = (Size { w: width, h: height }, Point { x: offset_x, y: offset_y });
                self.host().edit("Resize Image", Command::ResizeCanvas { doc, size, offset });
            }
            Intent::ResizeCanvasAndLayers { width, height, offset_x, offset_y, layers, fill, resize_text } => {
                // `gimp_image_resize_with_layers`: every layer moves with the canvas, then the chosen ones cover it.
                let (size, offset) = (Size { w: width, h: height }, Point { x: offset_x, y: offset_y });
                let (old_w, old_h) = self.image_size();
                let mut commands = vec![Command::ResizeCanvas { doc, size, offset }];
                for l in m.layers.iter().filter(|l| !l.group && (resize_text || l.text.is_none()) && !l.floating) {
                    let chosen = match layers {
                        CanvasLayers::All => true,
                        CanvasLayers::ImageSized => (l.size.w, l.size.h) == (old_w, old_h),
                        CanvasLayers::Visible => l.visible,
                    };
                    if chosen {
                        let at = Point { x: l.offset.x + offset_x, y: l.offset.y + offset_y };
                        // 未對齊:GIMP 的文字圖層放大後仍可編輯(標成改過),這裡先轉成點陣圖層。
                        if l.text.is_some() {
                            commands.push(Command::Rasterize { doc, layer: l.id });
                        }
                        commands.push(Command::ResizeLayer { doc, layer: l.id, size, offset: at, fill });
                    }
                }
                self.host().edit_many("Resize Image", commands);
            }
            Intent::CropImageToContent => self.host().edit("Crop to Content", Command::CropImageToContent { doc }),
            Intent::FlipImage { horizontal } => {
                let label = if horizontal { "Flip Image Horizontally" } else { "Flip Image Vertically" };
                self.host().edit(label, Command::FlipImage { doc, horizontal });
            }
            Intent::RotateImage(rotation) => self.host().edit("Rotate Image", Command::RotateImage { doc, rotation }),
            Intent::RotateImageBy(degrees) => self.host().edit("Rotate Image", Command::RotateImageBy { doc, degrees, interpolation: Default::default() }),
            // `layers_rasterize_cmd_callback`: the selected layers that can be rasterized.
            Intent::RevertRasterize => {
                if let Some(l) = m.layers.iter().find(|l| l.active) {
                    self.host().edit("Revert Rasterize", Command::RevertRasterize { doc, layer: l.id });
                }
            }
            Intent::Rasterize => {
                let commands: Vec<Command> = m.layers.iter().filter(|l| (l.selected || l.active) && (l.text.is_some() || l.link)).map(|l| Command::Rasterize { doc, layer: l.id }).collect();
                if commands.is_empty() {
                    return self.fail("No text or link layer is selected");
                }
                self.host().edit_many("Rasterize Layers", commands);
            }
            Intent::FlipLayer { horizontal } => {
                let Some(layer) = active else { return };
                self.host().edit("Flip Layer", Command::FlipLayer { doc, layer, horizontal });
            }
            Intent::RotateLayer(rotation) => {
                let Some(layer) = active else { return };
                self.host().edit("Rotate Layer", Command::RotateLayer { doc, layer, rotation });
            }
            Intent::CropToSelection => match m.selection_bounds {
                Some(rect) => self.host().edit("Crop Image", Command::Crop { doc, rect, delete_pixels: true }),
                None => self.fail("Cannot crop because the current selection is empty."),
            },
            Intent::ConvertToIndexed { palette, dither, dither_alpha, dither_text, remove_unused } => {
                self.host().edit("Convert Image to Indexed", Command::ConvertToIndexed { doc, palette, dither, dither_alpha, dither_text, remove_unused });
            }
            Intent::ConvertToRgb => self.host().edit("Convert Image to RGB", Command::ConvertToRgb { doc }),
            Intent::ConvertToGrayscale => self.start_task("Converting to grayscale", Command::ConvertToGrayscale { doc }, name, t0),
            Intent::ConvertPrecision { precision, linear, dither, text_dither } => self.start_task("Converting precision", Command::ConvertPrecision { doc, precision, linear, dither, text_dither }, name, t0),
            Intent::UseSrgbProfile(on) => sync(Command::SetUseSrgbProfile { doc, on }),
            Intent::SaveColorProfile(path) => self.save_color_profile(path),
            Intent::SelectColormapEntry(i) => self.edit_model(|m| m.colormap_entry = Some(i)),
            Intent::SetColormapEntry | Intent::AddColormapEntry | Intent::DeleteColormapEntry => {
                use gimp_engine::command::ColormapChange;
                let c = self.host().foreground();
                let color = [byte(c.r), byte(c.g), byte(c.b)];
                let (label, change) = match (intent, m.colormap_entry) {
                    (Intent::AddColormapEntry, _) => ("Add Color to Colormap", ColormapChange::Add(color)),
                    (Intent::SetColormapEntry, Some(index)) => ("Change Colormap entry", ColormapChange::Set { index, color }),
                    (Intent::DeleteColormapEntry, Some(index)) => ("Delete Colormap entry", ColormapChange::Delete(index)),
                    _ => return self.fail("No colormap entry is selected".to_owned()),
                };
                self.host().edit(label, Command::EditColormap { doc, change });
            }
            Intent::AddColormapBackground => {
                use gimp_engine::command::ColormapChange;
                let c = self.host().background();
                self.host().edit("Add Color to Colormap", Command::EditColormap { doc, change: ColormapChange::Add([byte(c.r), byte(c.g), byte(c.b)]) });
            }
            Intent::SelectColormapColor => {
                let Some(layer) = active else { return };
                let Some(&color) = m.colormap_entry.and_then(|i| m.colormap.get(i)) else { return self.fail("No colormap entry is selected".to_owned()) };
                let Some(at) = self.find_pixel(doc, layer, color) else { return self.fail("The layer does not use this colour".to_owned()) };
                let options = gimp_engine::command::WandOptions { contiguous: false, threshold: 0.0, ..Default::default() };
                self.host().edit("Select by Colormap entry", Command::Select { doc, op: gimp_engine::command::SelectionOp::Replace, shape: SelectionShape::Wand { layer, at, options } });
            }
            Intent::SwapColormapEntries(a, b) => {
                use gimp_engine::command::ColormapChange;
                let mut order: Vec<usize> = (0..m.colormap.len()).collect();
                if a.max(b) >= order.len() {
                    return self.fail("No colormap entry is selected".to_owned());
                }
                order.swap(a, b);
                self.host().edit("Swap Colormap entries", Command::EditColormap { doc, change: ColormapChange::Reorder(order) });
            }
            Intent::ResizeLayer { width, height, offset_x, offset_y } => {
                let Some(layer) = active else { return };
                let (size, offset) = (Size { w: width, h: height }, Point { x: offset_x, y: offset_y });
                self.host().edit("Resize Layer", Command::ResizeLayer { doc, layer, size, offset, fill: None });
            }
            Intent::ScaleImage { width, height, interpolation } => {
                let size = Size { w: width, h: height };
                self.start_task("Scaling image", Command::ScaleImage { doc, size, interpolation }, name, t0);
            }
            Intent::ScaleLayer { width, height, interpolation } => {
                let Some(layer) = active else { return };
                let size = Size { w: width, h: height };
                self.start_task("Scaling layer", Command::ScaleLayer { doc, layer, size, interpolation }, name, t0);
            }
            Intent::FitCanvasToLayers => {
                // `gimp_image_resize_to_layers`: the union of every layer's bounds (hidden ones too).
                let bounds = m.layers.iter().filter(|l| !l.floating).map(|l| (l.offset.x, l.offset.y, l.offset.x + l.size.w as i32, l.offset.y + l.size.h as i32)).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
                if let Some((x0, y0, x1, y1)) = bounds {
                    let rect = gimp_engine::Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
                    self.host().edit("Resize Image", Command::Crop { doc, rect, delete_pixels: false });
                }
            }
            Intent::FitCanvasToSelection => {
                // No selection: GIMP does nothing (`gimp_item_bounds` of an empty mask fails).
                if let Some(rect) = m.selection_bounds {
                    self.host().edit("Resize Image", Command::Crop { doc, rect, delete_pixels: false });
                }
            }
            Intent::SetSimulation { profile, intent, black_point_compensation } => sync(Command::SetSimulation { doc, profile, intent, black_point_compensation }),
            Intent::SetDisplayColor(display) => sync(Command::SetDisplayColor { doc, display }),
            Intent::AssignProfile(profile) => sync(Command::AssignProfile { doc, profile }),
            Intent::ConvertProfile { profile, intent, black_point_compensation } => {
                self.start_task("Converting color profile", Command::ConvertProfile { doc, profile, intent, black_point_compensation }, name, t0);
            }
            Intent::CropLayerToContent => {
                let Some(layer) = active else { return };
                self.host().edit("Crop Layer to Content", Command::CropLayerToContent { doc, layer });
            }
            Intent::SetResolution(resolution, unit) => sync(Command::SetResolution { doc, resolution, unit }),
            Intent::SetImageComment(comment) => sync(Command::SetImageComment { doc, comment }),
            _ => unreachable!("not an image intent: {}", intent.name()),
        }
        self.refresh();
    }
}
