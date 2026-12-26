//! OpenRaster(`.ora`)的匯入與匯出(移植自 `plug-ins/python/file-openraster.py`,GPL-3.0-or-later)。
//!
//! 與 GIMP 的差異:每層一律寫 8 位元 RGBA 的 PNG(GIMP 沿用影像的精度);圖層遮罩先乘進像素;
//! 匯入時略過 SVG 圖層。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedContent, LoadedImage, LoadedLayer, SaveInput};
use gimp_engine::{BlendMode, FileFormat, FormatCapabilities, LayerInfo, Point, Result, Size};

use crate::raster_formats::{err, read_all, single_layer, to_rgba8};

pub(crate) struct OraFormat;

/// 單一項目解壓後的上限。
const MAX_ENTRY: u64 = 1 << 30;

/// `layermodes_map`;匯出時舊版模式與新版用同一個名稱,其他沒有對應的寫 `svg:src-over`。
const MODES: [(&str, BlendMode); 16] = [
    ("svg:src-over", BlendMode::Normal),
    ("svg:multiply", BlendMode::Multiply),
    ("svg:screen", BlendMode::Screen),
    ("svg:overlay", BlendMode::Overlay),
    ("svg:darken", BlendMode::Darken),
    ("svg:lighten", BlendMode::Lighten),
    ("svg:color-dodge", BlendMode::Dodge),
    ("svg:color-burn", BlendMode::Burn),
    ("svg:hard-light", BlendMode::HardLight),
    ("svg:soft-light", BlendMode::SoftLight),
    ("svg:difference", BlendMode::Difference),
    ("svg:color", BlendMode::HslColor),
    ("svg:luminosity", BlendMode::HsvValue),
    ("svg:hue", BlendMode::HsvHue),
    ("svg:saturation", BlendMode::HsvSaturation),
    ("svg:plus", BlendMode::Addition),
];

fn composite_op(mode: BlendMode) -> &'static str {
    let name = format!("{mode:?}");
    let name = name.trim_start_matches("Legacy");
    MODES.iter().find(|m| format!("{:?}", m.1) == name).map_or("svg:src-over", |m| m.0)
}

fn png(size: Size, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size.w, size.h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().and_then(|mut w| w.write_image_data(rgba)).map_err(err)?;
    Ok(out)
}

/// 最長邊縮到 256(最近點取樣)。
fn thumbnail(size: Size, rgba: &[u8]) -> Result<Vec<u8>> {
    let long = size.w.max(size.h);
    if long <= 256 {
        return png(size, rgba);
    }
    let out = Size { w: (size.w * 256 / long).max(1), h: (size.h * 256 / long).max(1) };
    let at = |x: u32, of: u32, full: u32| (u64::from(x) * u64::from(full) / u64::from(of)) as u32;
    let data: Vec<u8> = (0..out.h).flat_map(|y| (0..out.w).map(move |x| (x, y))).flat_map(|(x, y)| rgba[((at(y, out.h, size.h) * size.w + at(x, out.w, size.w)) * 4) as usize..][..4].iter().copied()).collect();
    png(out, &data)
}

fn escape(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".to_owned(),
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '"' => "&quot;".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

fn stack(layers: &[LayerInfo], input: &SaveInput<'_>, files: &mut Vec<(String, Vec<u8>)>, xml: &mut String) -> Result<()> {
    for l in layers.iter().filter(|l| !l.floating) {
        let visibility = if l.visible { "visible" } else { "hidden" };
        let locked = if l.locked { " edit-locked=\"true\"" } else { "" };
        let common = format!("name=\"{}\" opacity=\"{}\" visibility=\"{visibility}\" composite-op=\"{}\"{locked}", escape(&l.name), l.opacity, composite_op(l.blend));
        if l.kind == gimp_engine::LayerKind::Group {
            xml.push_str(&format!("<stack {common}>"));
            stack(&l.children, input, files, xml)?;
            xml.push_str("</stack>");
            continue;
        }
        let pixels = (input.read_layer)(Some(l.id))?;
        let size = pixels.size;
        let (_, _, mut rgba) = to_rgba8(pixels)?;
        if l.has_mask && l.mask_apply
            && let Some(mask) = (input.read_mask)(l.id)?
        {
            rgba.chunks_exact_mut(4).zip(crate::layermask::gray8(&mask)).for_each(|(p, m)| p[3] = ((u32::from(p[3]) * u32::from(m) + 127) / 255) as u8);
        }
        let path = format!("data/{:03}.png", files.len());
        xml.push_str(&format!("<layer {common} src=\"{path}\" x=\"{}\" y=\"{}\"/>", l.offset.x, l.offset.y));
        files.push((path, png(size, &rgba)?));
    }
    Ok(())
}

fn load_stack(node: roxmltree::Node, zip: &[u8], budget: &mut u64) -> Result<Vec<LoadedLayer>> {
    let mut out = Vec::new();
    for item in node.children().filter(|n| n.is_element()) {
        let number = |name: &str| item.attribute(name).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0).clamp(-524_288, 524_288);
        let mut layer = match item.tag_name().name() {
            "stack" => {
                let mut group = single_layer(Size { w: 0, h: 0 }, vec![], true, None, None).layers.remove(0);
                group.name = String::new();
                group.content = LoadedContent::Group(load_stack(item, zip, budget)?);
                group
            }
            "layer" => {
                let Some(src) = item.attribute("src").filter(|s| s.to_ascii_lowercase().ends_with(".png")) else { continue };
                let data = crate::zipfile::read(zip, src, MAX_ENTRY).ok_or_else(|| err(format!("the OpenRaster file has no {src}")))?;
                let mut image = crate::png_format::PngFormat.load(&mut data.as_slice(), None)?;
                *budget = budget.checked_sub(u64::from(image.size.w) * u64::from(image.size.h)).ok_or_else(|| err("the OpenRaster file is too large"))?;
                let mut layer = image.layers.remove(0);
                // 沒有名稱時用檔名(不含副檔名)。
                layer.name = Path::new(src).file_stem().and_then(|s| s.to_str()).unwrap_or("Layer").to_owned();
                // 影像一律是 RGBA8:其他格式的 PNG 轉過來。
                if let LoadedContent::Raster(pixels) = &mut layer.content
                    && pixels.format != gimp_engine::PixelFormat::RGBA8
                {
                    let size = pixels.size;
                    let empty = gimp_engine::extension::PixelBuffer { size, format: gimp_engine::PixelFormat::RGBA8, data: vec![] };
                    let (_, _, data) = to_rgba8(std::mem::replace(pixels, empty))?;
                    (pixels.data, layer.has_alpha) = (data, true);
                }
                layer.offset = Point { x: number("x"), y: number("y") };
                layer
            }
            _ => continue,
        };
        if let Some(name) = item.attribute("name").filter(|n| !n.is_empty()) {
            layer.name = name.to_owned();
        }
        layer.opacity = item.attribute("opacity").and_then(|v| v.parse().ok()).unwrap_or(1.0f32).clamp(0.0, 1.0);
        layer.visible = item.attribute("visibility") != Some("hidden");
        layer.blend = MODES.iter().find(|m| Some(m.0) == item.attribute("composite-op")).map_or(BlendMode::Normal, |m| m.1);
        layer.locked = item.attribute("edit-locked") == Some("true");
        layer.active = item.attribute("selected") == Some("true");
        out.push(layer);
    }
    Ok(out)
}

impl FileFormat for OraFormat {
    fn name(&self) -> &str {
        "ora"
    }

    fn extensions(&self) -> &[&str] {
        &["ora"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        // 第一個項目是不壓縮的 `mimetype`。
        header.starts_with(b"PK\x03\x04") && header.windows(16).any(|w| w == b"image/openraster")
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities { layers: true, groups: true, blend_modes: true, ..Default::default() }
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        let zip = read_all(source)?;
        let xml = crate::zipfile::read(&zip, "stack.xml", 16 << 20).ok_or_else(|| err("not an OpenRaster file"))?;
        let doc = roxmltree::Document::parse(std::str::from_utf8(&xml).map_err(err)?).map_err(err)?;
        let root = doc.root_element();
        let side = |name: &str| root.attribute(name).and_then(|v| v.parse::<u32>().ok()).filter(|&v| v > 0 && v <= 524_288);
        let (Some(w), Some(h)) = (side("w"), side("h")) else { return Err(err("the OpenRaster image has no size")) };
        let stack = root.children().find(|n| n.tag_name().name() == "stack").ok_or_else(|| err("the OpenRaster image has no layer stack"))?;
        let mut image = single_layer(Size { w, h }, vec![], true, None, None);
        image.layers = load_stack(stack, &zip, &mut (1u64 << 30))?;
        if image.layers.is_empty() {
            return Err(err("the OpenRaster file has no layers"));
        }
        Ok(image)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        let info = input.info;
        // `mimetype` 必須是第一個檔案。
        let mut files = vec![("mimetype".to_owned(), b"image/openraster".to_vec())];
        let mut body = String::new();
        stack(&info.layers, input, &mut files, &mut body)?;
        let (_, _, merged) = to_rgba8((input.read_layer)(None)?)?;
        files.push(("mergedimage.png".into(), png(info.size, &merged)?));
        files.push(("Thumbnails/thumbnail.png".into(), thumbnail(info.size, &merged)?));
        files.push(("stack.xml".into(), format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><image w=\"{}\" h=\"{}\"><stack>{body}</stack></image>", info.size.w, info.size.h).into_bytes()));
        sink.write_all(&crate::zipfile::write(&files))?;
        Ok(())
    }
}
