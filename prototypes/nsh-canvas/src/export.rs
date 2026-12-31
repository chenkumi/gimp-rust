//! 匯出對話框。

use super::*;

/// Exports the flattened image (PNG, JPEG, WebP, BMP, TIFF, GIF, PSD or PSB, by extension) to a file picked in the system dialog.
pub(super) fn export_image() {
    if workspace().is_empty() {
        return;
    }
    spawn_detached(async move {
        // 上次匯出的格式(GIMP 的匯出對話框也記得)。
        let extension = prefs::get("export-extension").unwrap_or_else(|| "png".into());
        let name = format!("{}.{extension}", model().doc_name);
        let mut dialog = FileDialog::new()
            .title(tr("Export Image"))
            .button_label(tr("Export"))
            .file_name(name);
        for f in app_core::file_formats().into_iter().filter(|f| f.can_write && !f.native) {
            dialog = dialog.filter(FileFilter::new(tr(f.label), f.extensions.iter().map(String::as_str)));
        }
        let picked = dialog
            .save_file()
            .await;
        let note = match picked {
            Ok(Some(path)) if is_xcf(&path) => return global::<Mismatch>().set(Mismatch(Some(false))),
            Ok(Some(path)) => {
                prefs::set("export-extension", path.extension().and_then(|e| e.to_str()));
                if export_kind(&path).is_some() {
                    global::<ExportChoices>().set(saved_export_choices());
                    global::<ExportAsk>().set(ExportAsk(Some(path)));
                    return;
                }
                export_to(path, vec![]);
                return;
            }
            Ok(None) => return,
            Err(e) => format!("Export failed: {e}"),
        };
        global::<FileStatus>().set(FileStatus(note));
    });
}

pub(super) fn export_to(path: std::path::PathBuf, options: Vec<(String, gimp_engine::Value)>) {
    let note = match session().export_with(path.clone(), options) {
        Ok(()) => format!("Exported {}", path.display()),
        Err(e) => format!("Export failed: {e}"),
    };
    global::<FileStatus>().set(FileStatus(note));
}

/// The formats that have something to ask before writing.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum ExportKind {
    Png,
    Jpeg,
    Webp,
    Tiff,
    /// PSD and PSB.
    Psd,
    Gif,
    Bmp,
    Dds,
    Pdf,
    Heif,
}

pub(super) fn export_kind(path: &std::path::Path) -> Option<ExportKind> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some(ExportKind::Png),
        "jpg" | "jpeg" | "jpe" => Some(ExportKind::Jpeg),
        "webp" => Some(ExportKind::Webp),
        "tif" | "tiff" => Some(ExportKind::Tiff),
        "psd" | "psb" => Some(ExportKind::Psd),
        "gif" => Some(ExportKind::Gif),
        "dds" => Some(ExportKind::Dds),
        "pdf" => Some(ExportKind::Pdf),
        "avif" | "heic" | "heif" => Some(ExportKind::Heif),
        "bmp" => Some(ExportKind::Bmp),
        _ => None,
    }
}

impl ExportKind {
    /// Of the metadata the document has, what this format writes: (Exif, XMP, IPTC).
    pub(super) fn metadata(self, (exif, xmp, iptc): (bool, bool, bool)) -> (bool, bool, bool) {
        let writes_exif = matches!(self, ExportKind::Png | ExportKind::Jpeg | ExportKind::Webp | ExportKind::Tiff);
        (exif && writes_exif, xmp && writes_exif, iptc && matches!(self, ExportKind::Jpeg | ExportKind::Tiff))
    }
}

/// The file the export options dialog is about to write.
#[derive(Clone, Default, PartialEq)]
pub(super) struct ExportAsk(pub(super) Option<std::path::PathBuf>);

/// The options as last used (GIMP's defaults at first).
#[derive(Clone, PartialEq)]
pub(super) struct ExportChoices {
    pub(super) quality: f64,
    pub(super) lossless: bool,
    pub(super) animation: bool,
    pub(super) forever: bool,
    pub(super) delay: f64,
    pub(super) dispose: &'static str,
    pub(super) force_delay: bool,
    pub(super) force_dispose: bool,
    pub(super) compression: &'static str,
    pub(super) bigtiff: bool,
    pub(super) progressive: bool,
    pub(super) optimize: bool,
    pub(super) subsampling: &'static str,
    pub(super) cmyk: bool,
    pub(super) editable_filters: bool,
    pub(super) interlace: bool,
    /// Empty = the format GIMP picks for the image (24 or 32 bits).
    pub(super) rgb_format: &'static str,
    pub(super) rle: bool,
    pub(super) color_space: bool,
    pub(super) exif: bool,
    pub(super) xmp: bool,
    pub(super) iptc: bool,
    pub(super) comment: bool,
    pub(super) profile: bool,
    pub(super) png_level: f64,
    pub(super) bkgd: bool,
    pub(super) phys: bool,
    pub(super) time: bool,
    /// PNG 的 `save-transparent`:保留完全透明像素的顏色。
    pub(super) keep_transparent: bool,
    pub(super) optimize_palette: bool,
    pub(super) png_format: &'static str,
    pub(super) smoothing: f64,
    pub(super) use_restart: bool,
    pub(super) restart: f64,
    pub(super) save_layers: bool,
    pub(super) crop_layers: bool,
    pub(super) tiff_transparent: bool,
    pub(super) repeats: f64,
    pub(super) preset: &'static str,
    pub(super) alpha_quality: f64,
    pub(super) sharp_yuv: bool,
    pub(super) minimize: bool,
    pub(super) keyframe: f64,
    pub(super) webp_delay: f64,
    pub(super) dds_compression: &'static str,
    pub(super) mipmaps: bool,
    pub(super) layers_as_pages: bool,
    pub(super) reverse_order: bool,
    pub(super) ignore_hidden: bool,
    pub(super) apply_masks: bool,
    pub(super) fill_background: bool,
    pub(super) heif_quality: f64,
}

impl Default for ExportChoices {
    fn default() -> Self {
        ExportChoices { quality: 90.0, lossless: false, animation: false, forever: true, delay: 100.0, dispose: "unspecified", force_delay: false, force_dispose: false, compression: "none", bigtiff: false, progressive: true, optimize: true, subsampling: "sub-sampling-1x1", cmyk: false, editable_filters: false, interlace: false, rgb_format: "", rle: false, color_space: true, exif: true, xmp: true, iptc: true, comment: true, profile: true, png_level: 9.0, bkgd: true, phys: true, time: true, keep_transparent: false, optimize_palette: false, png_format: "auto", smoothing: 0.0, use_restart: false, restart: 16.0, save_layers: true, crop_layers: true, tiff_transparent: true, repeats: 0.0, preset: "default", alpha_quality: 100.0, sharp_yuv: false, minimize: true, keyframe: 50.0, webp_delay: 200.0, dds_compression: "none", mipmaps: false, layers_as_pages: false, reverse_order: false, ignore_hidden: true, apply_masks: true, fill_background: true, heif_quality: 50.0 }
    }
}

/// 匯出對話框記住的項目:名稱與讀寫(跨次啟動,存在偏好設定的 `export` 一行)。
macro_rules! export_fields {
    ($($field:ident: $kind:ident),*) => {
        fn saved_export_choices() -> ExportChoices {
            let mut c = ExportChoices::default();
            for pair in prefs::get("export").unwrap_or_default().split(';') {
                let Some((name, value)) = pair.split_once('=') else { continue };
                $(if name == stringify!($field) { export_fields!(@read $kind, c.$field, value); })*
            }
            // Preferences > Import & Export decides the metadata choices of each new export.
            for (key, choice) in [("export-default-exif", &mut c.exif), ("export-default-xmp", &mut c.xmp), ("export-default-iptc", &mut c.iptc), ("export-default-profile", &mut c.profile)] {
                if let Some(v) = prefs::get(key) {
                    *choice = v == "true";
                }
            }
            c
        }

        fn remember_export_choices(c: &ExportChoices) {
            let line = [$(format!("{}={}", stringify!($field), c.$field)),*].join(";");
            prefs::set("export", Some(&line));
        }
    };
    (@read value, $to:expr, $from:ident) => { if let Ok(v) = $from.parse() { $to = v; } };
    (@read choice, $to:expr, $from:ident) => { if let Some(v) = EXPORT_WORDS.iter().find(|w| **w == $from) { $to = v; } };
}

/// 文字選項可能的值。
pub(super) const EXPORT_WORDS: [&str; 41] = ["", "unspecified", "combine", "replace", "none", "lzw", "packbits", "adobe_deflate", "jpeg", "ccittfax3", "ccittfax4", "sub-sampling-1x1", "sub-sampling-2x1", "sub-sampling-1x2", "sub-sampling-2x2", "rgb-565", "rgba-5551", "rgb-555", "rgb-888", "rgba-8888", "rgbx-8888", "auto", "rgb8", "gray8", "rgba8", "graya8", "rgb16", "gray16", "rgba16", "graya16", "default", "picture", "photo", "drawing", "icon", "text", "bc1", "bc2", "bc3", "bc4", "bc5"];

export_fields!(quality: value, lossless: value, animation: value, forever: value, delay: value, dispose: choice, force_delay: value, force_dispose: value, compression: choice, bigtiff: value, progressive: value, optimize: value, subsampling: choice, cmyk: value, editable_filters: value, interlace: value, rgb_format: choice, rle: value, color_space: value, exif: value, xmp: value, iptc: value, comment: value, profile: value, png_level: value, bkgd: value, phys: value, time: value, keep_transparent: value, optimize_palette: value, png_format: choice, smoothing: value, use_restart: value, restart: value, save_layers: value, crop_layers: value, tiff_transparent: value, repeats: value, preset: choice, alpha_quality: value, sharp_yuv: value, minimize: value, keyframe: value, webp_delay: value, dds_compression: choice, mipmaps: value, layers_as_pages: value, reverse_order: value, ignore_hidden: value, apply_masks: value, fill_background: value, heif_quality: value);

impl ExportChoices {
    pub(super) fn metadata(&self) -> Vec<(String, gimp_engine::Value)> {
        [("include-exif", self.exif), ("include-xmp", self.xmp), ("include-iptc", self.iptc), ("include-comment", self.comment), ("include-color-profile", self.profile)].map(|(k, v)| (k.to_owned(), gimp_engine::Value::Bool(v))).into()
    }

    pub(super) fn options(&self, kind: ExportKind) -> Vec<(String, gimp_engine::Value)> {
        use gimp_engine::Value as V;
        let list: Vec<(&str, V)> = match kind {
            ExportKind::Png => vec![
                ("interlaced", V::Bool(self.interlace)),
                ("compression", V::Int(self.png_level as i64)),
                ("bkgd", V::Bool(self.bkgd)),
                ("phys", V::Bool(self.phys)),
                ("time", V::Bool(self.time)),
                ("save-transparent", V::Bool(self.keep_transparent)),
                ("optimize-palette", V::Bool(self.optimize_palette)),
                ("format", V::String(self.png_format.into())),
            ],
            // The JPEG writer takes 0–1, WebP 0–100.
            ExportKind::Jpeg => vec![
                ("quality", V::Float(self.quality / 100.0)),
                ("progressive", V::Bool(self.progressive)),
                ("optimize", V::Bool(self.optimize)),
                ("sub-sampling", V::String(self.subsampling.into())),
                ("smoothing", V::Float(self.smoothing / 100.0)),
                ("use-restart", V::Bool(self.use_restart)),
                ("restart", V::Int(self.restart as i64)),
                ("cmyk", V::Bool(self.cmyk)),
            ],
            ExportKind::Webp => vec![
                ("quality", V::Float(self.quality)),
                ("lossless", V::Bool(self.lossless)),
                ("preset", V::String(self.preset.into())),
                ("alpha-quality", V::Float(self.alpha_quality)),
                ("use-sharp-yuv", V::Bool(self.sharp_yuv)),
                ("animation", V::Bool(self.animation)),
                ("animation-loop", V::Bool(self.forever)),
                ("minimize-size", V::Bool(self.minimize)),
                ("keyframe-distance", V::Int(self.keyframe as i64)),
                ("default-delay", V::Int(self.webp_delay as i64)),
                ("force-delay", V::Bool(self.force_delay)),
            ],
            ExportKind::Tiff => vec![("compression", V::String(self.compression.into())), ("bigtiff", V::Bool(self.bigtiff)), ("cmyk", V::Bool(self.cmyk)), ("save-layers", V::Bool(self.save_layers)), ("crop-layers", V::Bool(self.crop_layers)), ("save-transparent-pixels", V::Bool(self.tiff_transparent))],
            ExportKind::Psd => vec![("cmyk", V::Bool(self.cmyk)), ("editable-filters", V::Bool(self.editable_filters))],
            ExportKind::Heif => vec![("quality", V::Float(self.heif_quality))],
            ExportKind::Pdf => vec![("layers-as-pages", V::Bool(self.layers_as_pages)), ("reverse-order", V::Bool(self.reverse_order)), ("ignore-hidden", V::Bool(self.ignore_hidden)), ("apply-masks", V::Bool(self.apply_masks)), ("fill-background-color", V::Bool(self.fill_background))],
            ExportKind::Dds => vec![("compression-format", V::String(self.dds_compression.into())), ("mipmaps", V::String(if self.mipmaps { "generate" } else { "none" }.into()))],
            ExportKind::Bmp => {
                let mut list = vec![("use-rle", V::Bool(self.rle)), ("write-color-space", V::Bool(self.color_space))];
                if !self.rgb_format.is_empty() {
                    list.push(("rgb-format", V::String(self.rgb_format.into())));
                }
                list
            }
            ExportKind::Gif => vec![
                ("interlace", V::Bool(self.interlace)),
                ("as-animation", V::Bool(self.animation)),
                ("loop", V::Bool(self.forever)),
                ("number-of-repeats", V::Int(self.repeats as i64)),
                ("default-delay", V::Int(self.delay as i64)),
                ("default-dispose", V::String(self.dispose.into())),
                ("force-delay", V::Bool(self.force_delay)),
                ("force-dispose", V::Bool(self.force_dispose)),
            ],
        };
        list.into_iter().map(|(k, v)| (k.to_owned(), v)).chain(self.metadata()).collect()
    }
}

/// A slider bound to one of the export choices.
pub(super) fn export_value(label: &'static str, range: (f64, f64), get: fn(&ExportChoices) -> f64, set: fn(&mut ExportChoices, f64)) -> impl IntoElement {
    value_field(label, "", move || get(&global::<ExportChoices>().get()), range, range.1, move |v| {
        let mut c = global::<ExportChoices>().get_untracked();
        set(&mut c, v.round());
        global::<ExportChoices>().set(c);
    })
}

/// WebP: the encoder settings and, with several layers, the animation settings.
pub(super) fn webp_export_options<P: ParentElement>(p: P) -> P {
    let lossy = || !global::<ExportChoices>().get().lossless;
    let animated = || model().layers.len() > 1 && global::<ExportChoices>().get().animation;
    p.child(when(lossy, || {
        let mut row = radio_row();
        for (label, value) in [("Default", "default"), ("Picture", "picture"), ("Photo", "photo"), ("Drawing", "drawing"), ("Icon", "icon"), ("Text", "text")] {
            row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().preset == value, move || {
                global::<ExportChoices>().set(ExportChoices { preset: value, ..global::<ExportChoices>().get_untracked() })
            }));
        }
        view()
            .flex_col()
            .gap(px(GAP))
            .child(row)
            .child(export_value("Alpha quality", (0.0, 100.0), |c| c.alpha_quality, |c, v| c.alpha_quality = v))
            .child(export_switch("Use sharp YUV conversion", |c| c.sharp_yuv, |c| c.sharp_yuv = !c.sharp_yuv))
    }))
    .child(when(|| model().layers.len() > 1, || export_switch("As animation", |c| c.animation, |c| c.animation = !c.animation)))
    .child(when(animated, || {
        view()
            .flex_col()
            .gap(px(GAP))
            .child(export_switch("Loop forever", |c| c.forever, |c| c.forever = !c.forever))
            .child(export_switch("Minimize output size", |c| c.minimize, |c| c.minimize = !c.minimize))
            .child(when(|| !global::<ExportChoices>().get().minimize, || export_value("Keyframe distance", (0.0, 1000.0), |c| c.keyframe, |c, v| c.keyframe = v)))
            .child(export_value("Delay between frames (ms)", (0.0, 10000.0), |c| c.webp_delay, |c, v| c.webp_delay = v))
            .child(export_switch("Use delay for all frames", |c| c.force_delay, |c| c.force_delay = !c.force_delay))
    }))
}

pub(super) fn export_switch(label: &'static str, get: fn(&ExportChoices) -> bool, flip: fn(&mut ExportChoices)) -> impl IntoElement {
    check_box(move || label.into(), move || get(&global::<ExportChoices>().get()), move || {
        let mut c = global::<ExportChoices>().get_untracked();
        flip(&mut c);
        global::<ExportChoices>().set(c);
    })
}

pub(super) fn export_panel(kind: ExportKind) -> View {
    let quality = || {
        value_field("Quality", "", || global::<ExportChoices>().get().quality, (0.0, 100.0), 100.0, |quality| {
            global::<ExportChoices>().set(ExportChoices { quality, ..global::<ExportChoices>().get_untracked() })
        })
    };
    let mut p = panel().min_w(px(DIALOG_W)).child(closable_heading(|| "Export Options".into(), || global::<ExportAsk>().set(ExportAsk(None))));
    p = match kind {
        ExportKind::Png => {
            let mut row = radio_row().flex_wrap();
            for (label, value) in [("Automatic", "auto"), ("RGB 8", "rgb8"), ("Gray 8", "gray8"), ("RGBA 8", "rgba8"), ("GrayA 8", "graya8"), ("RGB 16", "rgb16"), ("Gray 16", "gray16"), ("RGBA 16", "rgba16"), ("GrayA 16", "graya16")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().png_format == value, move || {
                    global::<ExportChoices>().set(ExportChoices { png_format: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(value_field("Compression level", "", || global::<ExportChoices>().get().png_level, (0.0, 9.0), 9.0, |v| {
                global::<ExportChoices>().set(ExportChoices { png_level: v.round().clamp(0.0, 9.0), ..global::<ExportChoices>().get_untracked() })
            }))
            .child(text(|| "Pixel format".to_owned()).text_color(rgb(MUTED())))
            .child(row)
            .child(export_switch("Interlacing (Adam7)", |c| c.interlace, |c| c.interlace = !c.interlace))
            .child(export_switch("Save background color", |c| c.bkgd, |c| c.bkgd = !c.bkgd))
            .child(export_switch("Save resolution", |c| c.phys, |c| c.phys = !c.phys))
            .child(export_switch("Save creation time", |c| c.time, |c| c.time = !c.time))
            .child(export_switch("Save color values from transparent pixels", |c| c.keep_transparent, |c| c.keep_transparent = !c.keep_transparent))
            .child(export_switch("Optimize palette", |c| c.optimize_palette, |c| c.optimize_palette = !c.optimize_palette))
        }
        ExportKind::Jpeg => {
            let mut row = radio_row();
            for (label, value) in [("4:4:4", "sub-sampling-1x1"), ("4:2:2", "sub-sampling-2x1"), ("4:4:0", "sub-sampling-1x2"), ("4:2:0", "sub-sampling-2x2")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().subsampling == value, move || {
                    global::<ExportChoices>().set(ExportChoices { subsampling: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(quality())
                .child(text(|| "Subsampling".to_owned()).text_color(rgb(MUTED())))
                .child(row)
                .child(export_switch("Progressive", |c| c.progressive, |c| c.progressive = !c.progressive))
                .child(export_switch("Optimize", |c| c.optimize, |c| c.optimize = !c.optimize))
                .child(value_field("Smoothing", "%", || global::<ExportChoices>().get().smoothing, (0.0, 100.0), 100.0, |smoothing| {
                    global::<ExportChoices>().set(ExportChoices { smoothing, ..global::<ExportChoices>().get_untracked() })
                }))
                .child(export_switch("Use restart markers", |c| c.use_restart, |c| c.use_restart = !c.use_restart))
                .child(when(|| global::<ExportChoices>().get().use_restart, || value_field("Restart interval (MCU rows)", "", || global::<ExportChoices>().get().restart, (1.0, 64.0), 64.0, |restart| {
                    global::<ExportChoices>().set(ExportChoices { restart: restart.round(), ..global::<ExportChoices>().get_untracked() })
                })))
                .child(export_switch("CMYK", |c| c.cmyk, |c| c.cmyk = !c.cmyk))
        }
        ExportKind::Webp => webp_export_options(p.child(export_switch("Lossless", |c| c.lossless, |c| c.lossless = !c.lossless)).child(quality())),
        ExportKind::Tiff => {
            let mut row = radio_row();
            for (label, value) in [("None", "none"), ("LZW", "lzw"), ("Pack Bits", "packbits"), ("Deflate", "adobe_deflate"), ("JPEG", "jpeg"), ("CCITT Group 3", "ccittfax3"), ("CCITT Group 4", "ccittfax4")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().compression == value, move || {
                    global::<ExportChoices>().set(ExportChoices { compression: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(text(|| "Compression".to_owned()).text_color(rgb(MUTED()))).child(row).child(export_switch("BigTIFF", |c| c.bigtiff, |c| c.bigtiff = !c.bigtiff)).child(export_switch("CMYK", |c| c.cmyk, |c| c.cmyk = !c.cmyk))
                .child(when(|| model().layers.len() > 1, || export_switch("Save layers", |c| c.save_layers, |c| c.save_layers = !c.save_layers)))
                .child(when(|| model().layers.len() > 1 && global::<ExportChoices>().get().save_layers, || export_switch("Crop layers", |c| c.crop_layers, |c| c.crop_layers = !c.crop_layers)))
                .child(export_switch("Save color values from transparent pixels", |c| c.tiff_transparent, |c| c.tiff_transparent = !c.tiff_transparent))
        }
        ExportKind::Psd => p
            .child(export_switch("CMYK", |c| c.cmyk, |c| c.cmyk = !c.cmyk))
            .child(export_switch("Keep filters editable", |c| c.editable_filters, |c| c.editable_filters = !c.editable_filters)),
        ExportKind::Heif => p.child(value_field("Quality", "", || global::<ExportChoices>().get().heif_quality, (0.0, 100.0), 100.0, |heif_quality| {
            global::<ExportChoices>().set(ExportChoices { heif_quality, ..global::<ExportChoices>().get_untracked() })
        })),
        ExportKind::Pdf => p
            .child(export_switch("Layers as pages", |c| c.layers_as_pages, |c| c.layers_as_pages = !c.layers_as_pages))
            .child(export_switch("Reverse order", |c| c.reverse_order, |c| c.reverse_order = !c.reverse_order))
            .child(export_switch("Omit hidden layers", |c| c.ignore_hidden, |c| c.ignore_hidden = !c.ignore_hidden))
            .child(export_switch("Apply layer masks", |c| c.apply_masks, |c| c.apply_masks = !c.apply_masks))
            .child(export_switch("Fill transparent areas with white", |c| c.fill_background, |c| c.fill_background = !c.fill_background)),
        ExportKind::Dds => {
            let mut row = radio_row();
            for (label, value) in [("None", "none"), ("BC1 / DXT1", "bc1"), ("BC2 / DXT3", "bc2"), ("BC3 / DXT5", "bc3"), ("BC4 / ATI1", "bc4"), ("BC5 / ATI2", "bc5")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().dds_compression == value, move || {
                    global::<ExportChoices>().set(ExportChoices { dds_compression: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(text(|| "Compression".to_owned()).text_color(rgb(MUTED()))).child(row).child(export_switch("Generate mipmaps", |c| c.mipmaps, |c| c.mipmaps = !c.mipmaps))
        }
        ExportKind::Bmp => {
            let mut row = radio_row();
            for (label, value) in [("Automatic", ""), ("RGB 565", "rgb-565"), ("RGBA 5551", "rgba-5551"), ("RGB 555", "rgb-555"), ("RGB 888", "rgb-888"), ("RGBA 8888", "rgba-8888"), ("RGBX 8888", "rgbx-8888")] {
                row = row.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().rgb_format == value, move || {
                    global::<ExportChoices>().set(ExportChoices { rgb_format: value, ..global::<ExportChoices>().get_untracked() })
                }));
            }
            p.child(text(|| "Pixel format".to_owned()).text_color(rgb(MUTED())))
                .child(row)
                .child(export_switch("Run-length encoding", |c| c.rle, |c| c.rle = !c.rle))
                .child(export_switch("Write color space information", |c| c.color_space, |c| c.color_space = !c.color_space))
        }
        ExportKind::Gif => p.child(export_switch("Interlace", |c| c.interlace, |c| c.interlace = !c.interlace)).child(when(
            || model().layers.len() > 1,
            || export_switch("As animation", |c| c.animation, |c| c.animation = !c.animation),
        )).child(when(
            || model().layers.len() > 1 && global::<ExportChoices>().get().animation,
            || {
                let mut dispose = radio_row();
                for (label, value) in [("I don't care", "unspecified"), ("Combine", "combine"), ("Replace", "replace")] {
                    dispose = dispose.child(radio_chip(move || label.into(), move || global::<ExportChoices>().get().dispose == value, move || {
                        global::<ExportChoices>().set(ExportChoices { dispose: value, ..global::<ExportChoices>().get_untracked() })
                    }));
                }
                let delay = number_field(FIELD_L, || Some(global::<ExportChoices>().get().delay), Some(0.0), None, |delay| {
                    global::<ExportChoices>().set(ExportChoices { delay, ..global::<ExportChoices>().get_untracked() })
                });
                view()
                    .flex_col()
                    .gap(px(GAP))
                    .child(export_switch("Loop forever", |c| c.forever, |c| c.forever = !c.forever))
                    .child(when(|| !global::<ExportChoices>().get().forever, || value_field("Number of repeats", "", || global::<ExportChoices>().get().repeats, (0.0, 1000.0), 1000.0, |repeats| {
                        global::<ExportChoices>().set(ExportChoices { repeats: repeats.round(), ..global::<ExportChoices>().get_untracked() })
                    })))
                    .child(view().flex_row().items_center().gap(px(GAP)).child(text(|| "Delay (ms)".to_owned()).text_color(rgb(MUTED()))).child(delay))
                    .child(export_switch("Use this delay for all frames", |c| c.force_delay, |c| c.force_delay = !c.force_delay))
                    .child(text(|| "Frame disposal".to_owned()).text_color(rgb(MUTED())))
                    .child(dispose)
                    .child(export_switch("Use this disposal for all frames", |c| c.force_dispose, |c| c.force_dispose = !c.force_dispose))
            },
        )),
    };
    p = p.child(export_switch("Include comment", |c| c.comment, |c| c.comment = !c.comment)).child(export_switch("Include color profile", |c| c.profile, |c| c.profile = !c.profile));
    let (exif, xmp, iptc) = kind.metadata(session().metadata_kinds());
    if exif {
        p = p.child(export_switch("Include Exif", |c| c.exif, |c| c.exif = !c.exif));
    }
    if xmp {
        p = p.child(export_switch("Include XMP", |c| c.xmp, |c| c.xmp = !c.xmp));
    }
    if iptc {
        p = p.child(export_switch("Include IPTC", |c| c.iptc, |c| c.iptc = !c.iptc));
    }
    p.child(
        view()
            .flex_row()
            .justify_end()
            .gap(px(GAP))
            .child(chip(|| "Cancel".into(), || false, || global::<ExportAsk>().set(ExportAsk(None))))
            .child(primary_chip(|| "Export".into(), move || {
                if let Some(path) = global::<ExportAsk>().get_untracked().0 {
                    let choices = global::<ExportChoices>().get_untracked();
                    remember_export_choices(&choices);
                    export_to(path, choices.options(kind));
                }
                global::<ExportAsk>().set(ExportAsk(None));
            })),
    )
}

pub(super) fn export_dialog() -> impl IntoElement {
    let shown = || global::<ExportAsk>().get().0.is_some();
    let content = view().child(when(shown, || match global::<ExportAsk>().get_untracked().0.as_deref().and_then(export_kind) {
        Some(kind) => export_panel(kind),
        None => view(),
    }));
    placed_overlay(false, shown, "Export Options", || global::<ExportAsk>().set(ExportAsk(None)), content)
}
