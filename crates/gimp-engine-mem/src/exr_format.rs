//! OpenEXR 匯入(行為依 `plug-ins/file-exr`,用 `exr` 套件;GIMP 也只匯入)。
//!
//! 頻道依 `名稱.` 前綴分圖層,沒有前綴的是最下面的 `Background`;認得 R/G/B、Y、A,單一未知頻道當灰階。
//! 值是線性光,精度照檔案(half / float / uint)。預乘的 alpha 照原值保留(同 GIMP)。
//! 與 GIMP 的差異:亮度色度(RY/BY)與深度資料不支援;chromaticities 不轉成描述檔;中繼資料不讀。

use std::io::{Cursor, Read, Write};
use std::path::Path;

use exr::prelude::{read, ReadChannels, ReadLayers};
use gimp_engine::extension::{Args, LoadedContent, LoadedImage, SaveInput};
use gimp_engine::{AlphaMode, ColorModel, ColorSpace, FileFormat, FormatCapabilities, PixelFormat, Precision, Result, Size};

use crate::raster_formats::{err, read_all, single_layer};

pub(crate) struct ExrFormat;

const MAX_PIXELS: u64 = 1 << 27;

fn decode(bytes: &[u8]) -> Result<LoadedImage> {
    let meta = exr::meta::MetaData::read_from_buffered(Cursor::new(bytes), false).map_err(err)?;
    let channels: u64 = meta.headers.iter().map(|h| (h.layer_size.width() * h.layer_size.height() * h.channels.list.len()) as u64).sum();
    if channels > MAX_PIXELS * 4 {
        return Err(err("the OpenEXR image is too large"));
    }
    let image = read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .all_layers()
        .all_attributes()
        .non_parallel()
        .from_buffered(Cursor::new(bytes))
        .map_err(err)?;

    let mut layers = Vec::new();
    let (mut gray, mut precision, mut canvas) = (true, Precision::F16, (0, 0));
    for part in &image.layer_data {
        let (w, h) = (part.size.width(), part.size.height());
        let part_name = part.attributes.layer_name.as_ref().map(|t| t.to_string());
        let names: Vec<String> = part.channel_data.list.iter().map(|c| c.name.to_string()).collect();
        // 前綴照第一次出現的順序,沒有前綴的排最前(最下面)。
        let mut prefixes: Vec<&str> = Vec::new();
        for name in &names {
            let prefix = name.rfind('.').map_or("", |i| &name[..=i]);
            if !prefixes.contains(&prefix) {
                prefixes.push(prefix);
            }
        }
        prefixes.sort_by_key(|p| !p.is_empty());
        for prefix in prefixes {
            let find = |channel: &str| part.channel_data.list.iter().find(|c| c.name.to_string().strip_prefix(prefix).is_some_and(|n| n.eq_ignore_ascii_case(channel)));
            let group: Vec<_> = part.channel_data.list.iter().filter(|c| c.name.to_string().strip_prefix(prefix).is_some_and(|n| !n.contains('.'))).collect();
            if find("RY").is_some() || find("BY").is_some() {
                return Err(err("luminance/chroma OpenEXR images are not supported"));
            }
            let (color, is_gray) = if find("R").is_some() || find("G").is_some() || find("B").is_some() {
                ([find("R"), find("G"), find("B")], false)
            } else if let Some(y) = find("Y").or_else(|| (group.len() == 1).then(|| group[0])) {
                ([Some(y); 3], true)
            } else {
                continue;
            };
            let alpha = find("A");
            let mut data = Vec::with_capacity(w * h * 16);
            let channels = [color[0], color[1], color[2], alpha];
            let samples: Vec<Option<Vec<f32>>> = channels.iter().map(|c| c.map(|c| {
                match &c.sample_data {
                    exr::image::FlatSamples::F16(v) => v.iter().map(|v| v.to_f32()).collect(),
                    exr::image::FlatSamples::F32(v) => v.clone(),
                    // U32 文件以 0..1 表示整個整數範圍。
                    exr::image::FlatSamples::U32(v) => v.iter().map(|&v| (f64::from(v) / f64::from(u32::MAX)) as f32).collect(),
                }
            })).collect();
            for c in channels.iter().flatten() {
                precision = match (&c.sample_data, precision) {
                    (exr::image::FlatSamples::F32(_), _) | (_, Precision::F32) => Precision::F32,
                    (exr::image::FlatSamples::U32(_), _) | (_, Precision::U32) => Precision::U32,
                    _ => Precision::F16,
                };
            }
            if samples.iter().flatten().any(|s| s.len() != w * h) {
                return Err(err("subsampled OpenEXR channels are not supported"));
            }
            for i in 0..w * h {
                for (n, s) in samples.iter().enumerate() {
                    let v = s.as_ref().map_or(if n == 3 { 1.0 } else { 0.0 }, |s| s[i]);
                    data.extend(v.to_le_bytes());
                }
            }
            gray &= is_gray;
            canvas = (canvas.0.max(w), canvas.1.max(h));
            let mut layer = single_layer(Size { w: w as u32, h: h as u32 }, data, alpha.is_some(), None, None).layers.remove(0);
            let prefix = prefix.trim_end_matches('.');
            layer.name = match (&part_name, prefix.is_empty()) {
                (Some(part), true) => part.clone(),
                (Some(part), false) => format!("{part}.{prefix}"),
                (None, false) => prefix.to_owned(),
                (None, true) => "Background".into(),
            };
            if let LoadedContent::Raster(buffer) = &mut layer.content {
                buffer.format = PixelFormat::RGBA_F32;
            }
            layers.push(layer);
        }
    }
    if layers.is_empty() {
        return Err(err("the OpenEXR file has no color channels"));
    }
    layers.reverse();
    let mut out = single_layer(Size { w: canvas.0 as u32, h: canvas.1 as u32 }, vec![], false, None, None);
    out.format = PixelFormat::new(if gray { ColorModel::Gray } else { ColorModel::Rgb }, precision, AlphaMode::Straight);
    out.color_space = ColorSpace::LINEAR_SRGB;
    out.layers = layers;
    Ok(out)
}

impl FileFormat for ExrFormat {
    fn name(&self) -> &str {
        "exr"
    }

    fn extensions(&self) -> &[&str] {
        &["exr"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(&[0x76, 0x2f, 0x31, 0x01])
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }

    fn can_write(&self) -> bool {
        false
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        decode(&read_all(source)?)
    }

    fn save(&self, _input: &SaveInput<'_>, _sink: &mut dyn Write, _options: &Args) -> Result<()> {
        Err(err("OpenEXR files cannot be written"))
    }
}
