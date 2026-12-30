//! `Session::dispatch` 的一部分:筆刷、調色盤、漸層與圖樣。

use crate::*;

impl Session {
    pub(crate) fn dispatch_resources(&self, intent: Intent, m: &Model) {
        match intent {
            Intent::SelectGradient(name) => {
                let Some(g) = resources::gradient(&name) else { return };
                self.host().set_gradient(Some(g));
                self.edit_model(|m| m.gradient = name);
            }
            Intent::SelectPalette(name) => {
                if resources::palette(&name).is_some() {
                    self.edit_model(|m| (m.palette, m.palette_color) = (name, None));
                }
            }
            Intent::DuplicateBrush => self.duplicate_brush(&m.brush_name),
            Intent::DeleteBrush => self.delete_brush(&m.brush_name),
            Intent::ImportResource(ref path) if is_brush_file(path) => self.import_brush(path),
            Intent::ImportResource(ref path) => match resources::import(path) {
                Ok(resources::Imported::Pattern(name)) => self.dispatch(Intent::SelectPattern(name)),
                Ok(resources::Imported::Gradient(name)) => self.dispatch(Intent::SelectGradient(name)),
                Ok(resources::Imported::Palette(name)) => self.dispatch(Intent::SelectPalette(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::DuplicatePalette => match resources::duplicate_palette(&m.palette) {
                Ok(name) => self.dispatch(Intent::SelectPalette(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::SortPalette(channel, ascending) => match resources::sort_palette(&m.palette, channel, ascending) {
                Ok(name) => {
                    self.dispatch(Intent::SelectPalette(name));
                    self.edit_model(|m| m.palette_serial += 1);
                }
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::PaletteToGradient { repeating } => match resources::palette_to_gradient(&m.palette, repeating) {
                Ok(name) => self.dispatch(Intent::SelectGradient(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::OffsetPalette(amount) => match resources::offset_palette(&m.palette, amount) {
                Ok(name) => {
                    self.dispatch(Intent::SelectPalette(name));
                    self.edit_model(|m| m.palette_serial += 1);
                }
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::DuplicateGradient => match resources::duplicate_gradient(&m.gradient) {
                Ok(name) => self.dispatch(Intent::SelectGradient(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::DeleteGradient => match resources::delete_gradient(&m.gradient) {
                Ok(()) => self.dispatch(Intent::SelectGradient(resources::DEFAULT_GRADIENT.into())),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::RenameGradient(ref new) => match resources::rename_gradient(&m.gradient, new) {
                Ok(()) => self.dispatch(Intent::SelectGradient(new.trim().to_owned())),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::DeletePattern => match resources::delete_pattern(&m.pattern) {
                Ok(()) => self.dispatch(Intent::SelectPattern(resources::DEFAULT_PATTERN.into())),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::SelectPaletteColor(i) => self.edit_model(|m| m.palette_color = Some(i)),
            Intent::RemovePaletteColor | Intent::ReplacePaletteColor => {
                let (name, selected) = self.edit_palette_target();
                let result = match selected {
                    None => Err("No colour is selected".to_owned()),
                    Some(i) if matches!(intent, Intent::RemovePaletteColor) => resources::remove_palette_color(&name, i),
                    Some(i) => {
                        let c = self.host().foreground();
                        resources::set_palette_color(&name, i, [byte(c.r), byte(c.g), byte(c.b)])
                    }
                };
                let removed = matches!(intent, Intent::RemovePaletteColor);
                self.edit_model(|m| match result {
                    Ok(()) => {
                        m.palette_serial += 1;
                        if removed {
                            m.palette_color = None;
                        }
                    }
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::DuplicatePattern => {
                let result = resources::duplicate_pattern(&m.pattern);
                match result {
                    Ok(name) => self.dispatch(Intent::SelectPattern(name)),
                    Err(e) => self.edit_model(|m| m.message = Some(e)),
                }
            }
            Intent::RenamePattern(new) => match resources::rename_pattern(&m.pattern, &new) {
                Ok(()) => self.dispatch(Intent::SelectPattern(new.trim().to_owned())),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::RenamePaletteColor(new) => {
                let (name, index) = self.edit_palette_target();
                let result = index.ok_or_else(|| "No colour is selected".to_owned()).and_then(|i| resources::set_palette_color_name(&name, i, &new));
                self.edit_model(|m| match result {
                    Ok(()) => m.palette_serial += 1,
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::SetPaletteColumns(columns) => {
                let (name, _) = self.edit_palette_target();
                let result = resources::set_palette_columns(&name, columns);
                self.edit_model(|m| match result {
                    Ok(()) => m.palette_serial += 1,
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::RenamePalette(new) => {
                let (name, _) = self.edit_palette_target();
                let result = resources::rename_palette(&name, &new);
                self.edit_model(|m| match result {
                    Ok(()) => (m.palette, m.palette_serial) = (new.trim().to_owned(), m.palette_serial + 1),
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::DeletePalette => {
                let (name, _) = self.edit_palette_target();
                let result = resources::delete_palette(&name);
                self.edit_model(|m| match result {
                    Ok(()) => (m.palette, m.palette_color, m.palette_serial) = (resources::DEFAULT_PALETTE.into(), None, m.palette_serial + 1),
                    Err(e) => m.message = Some(e),
                });
            }
            Intent::PaletteFromImage { colors, interval, selection_only } => {
                let made = self.palette_from_image(colors, interval, selection_only);
                self.finish_palette_import(made);
            }
            Intent::PaletteFromGradient { colors } => {
                let made = resources::gradient(&m.gradient).ok_or_else(|| "There is no such gradient".to_owned()).map(|g| {
                    // One lock at a time: two `host()` guards in one statement deadlock.
                    let fg = self.host().foreground();
                    let bg = self.host().background();
                    palette_formats::from_gradient(&m.gradient, &g, fg, bg, colors)
                });
                self.finish_palette_import(made);
            }
            Intent::NewPalette => match resources::new_palette() {
                Ok(name) => self.edit_model(|m| (m.palette, m.palette_color) = (name, None)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::AddForegroundToPalette => {
                let color = self.host().foreground();
                self.add_to_palette(color);
            }
            Intent::SelectPattern(name) => {
                let Some(p) = resources::pattern(&name) else { return };
                self.host().set_pattern(Some(p));
                self.edit_model(|m| m.pattern = name);
            }
            Intent::RefreshBrushes => self.refresh_brushes(),
            Intent::MergePalette(other) => match resources::merge_palettes(&m.palette, &other) {
                Ok(name) => {
                    self.dispatch(Intent::SelectPalette(name));
                    self.edit_model(|m| m.palette_serial += 1);
                }
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            Intent::AddBackgroundToPalette => {
                let color = self.host().background();
                self.add_to_palette(color);
            }
            Intent::NewGradient => match resources::new_gradient() {
                Ok(name) => self.dispatch(Intent::SelectGradient(name)),
                Err(e) => self.edit_model(|m| m.message = Some(e)),
            },
            _ => unreachable!("not a resources intent: {}", intent.name()),
        }
        self.refresh();
    }
}
