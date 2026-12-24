// SPDX-License-Identifier: GPL-3.0-or-later
//! GIF:實作 `FileFormat`。
//!
//! 行為照 GIMP `plug-ins/common/file-gif-load.c`(`ReadGIF`、`ReadImage`)與 `file-gif-export.c`:每一格是一個
//! 圖層(第一格在最下面),名稱帶延遲與上一格的處置方式;各格色表相同時開成索引色影像,否則開成 RGB。
//! 匯出照預設值(不做動畫):合成成一格,非索引色影像照 `libgimp/gimpexportoptions.c`
//! (`export_convert_indexed`)轉索引色,有透明時 255 色加一個透明色,不抖色。
//!
//! 未對齊:
//! - 解碼與 LZW 用 `gif` 套件;延遲 0、沒有透明也沒有處置方式的格視為沒有圖形控制區塊,名稱不帶時間;
//! - 灰階影像沒有灰階 GIF 的開啟(一律是索引色或 RGB);
//! - 不能匯出動畫、交錯;不寫註解。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::command::{IndexedDither, IndexedPalette};
use gimp_engine::extension::{Args, LoadedContent, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Point, Result, Size};

use crate::indexed::{convert, Plane};
use crate::raster_formats::{err, flattened_rgba8, single_layer};

pub struct GifFormat;

/// 這裡能配置的總像素數(所有格合計)。
const MAX_PIXELS: u64 = 1 << 28;

fn frame_name(number: usize, delay: u16, has_control: bool, previous: gif::DisposalMethod) -> String {
    let mut name = if number == 1 { "Background".to_owned() } else { format!("Frame {number}") };
    if has_control {
        name.push_str(&format!(" ({}ms)", delay as u32 * 10));
    }
    if number > 1 {
        name.push_str(match previous {
            gif::DisposalMethod::Any => "",
            gif::DisposalMethod::Keep => " (combine)",
            gif::DisposalMethod::Background => " (replace)",
            gif::DisposalMethod::Previous => " (combine) (!)",
        });
    }
    name
}

struct Frame {
    name: String,
    offset: Point,
    size: Size,
    indices: Vec<u8>,
    palette: Vec<[u8; 3]>,
    transparent: Option<u8>,
}

fn decode(bytes: &[u8]) -> Result<LoadedImage> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::Indexed);
    let mut decoder = options.read_info(bytes).map_err(err)?;
    let screen = Size { w: decoder.width() as u32, h: decoder.height() as u32 };
    let global: Vec<[u8; 3]> = decoder.global_palette().map_or_else(Vec::new, |p| p.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect());
    let mut frames = Vec::new();
    let mut previous = gif::DisposalMethod::Any;
    let mut total = screen.w as u64 * screen.h as u64;
    loop {
        let f = match decoder.read_next_frame() {
            Ok(Some(f)) => f,
            Ok(None) => break,
            // 後面的格壞掉時保留前面讀到的(同 GIMP)。
            Err(_) if !frames.is_empty() => break,
            Err(e) => return Err(err(e)),
        };
        total += f.width as u64 * f.height as u64;
        if total > MAX_PIXELS {
            return Err(err("the GIF file is too large"));
        }
        let palette = f.palette.as_ref().map_or_else(|| global.clone(), |p| p.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect());
        if f.width == 0 || f.height == 0 || palette.is_empty() {
            continue;
        }
        let has_control = f.delay != 0 || f.transparent.is_some() || f.dispose != gif::DisposalMethod::Any;
        frames.push(Frame {
            name: frame_name(frames.len() + 1, f.delay, has_control, previous),
            offset: Point { x: f.left as i32, y: f.top as i32 },
            size: Size { w: f.width as u32, h: f.height as u32 },
            indices: f.buffer.to_vec(),
            palette,
            transparent: f.transparent,
        });
        previous = f.dispose;
    }
    if frames.is_empty() || screen.w == 0 || screen.h == 0 {
        return Err(err("the GIF file has no image"));
    }
    let shared = frames.iter().all(|f| f.palette == frames[0].palette).then(|| frames[0].palette.clone());
    let mut layers = Vec::new();
    for f in frames.into_iter().rev() {
        let data: Vec<u8> = f
            .indices
            .iter()
            .flat_map(|&i| {
                let c = f.palette[(i as usize).min(f.palette.len() - 1)];
                [c[0], c[1], c[2], if f.transparent == Some(i) { 0 } else { 255 }]
            })
            .collect();
        let mut layer = single_layer(f.size, data, f.transparent.is_some(), None, None).layers.remove(0);
        layer.name = f.name;
        layer.offset = f.offset;
        layers.push(layer);
    }
    let mut image = single_layer(screen, vec![], false, None, None);
    image.colormap = shared;
    image.layers = layers;
    debug_assert!(image.layers.iter().all(|l| matches!(l.content, LoadedContent::Raster(_))));
    Ok(image)
}

/// 合成好的 RGBA 寫成一格。`colormap` 是索引色影像的色表。
fn encode(size: (u32, u32), mut rgba: Vec<u8>, colormap: Option<&[[u8; 3]]>, sink: &mut dyn Write) -> Result<()> {
    let (Ok(width), Ok(height)) = (u16::try_from(size.0), u16::try_from(size.1)) else {
        return Err(err("GIF images are limited to 65535 pixels per side"));
    };
    let has_alpha = rgba.chunks_exact(4).any(|p| p[3] <= 127);
    let (mut palette, indices) = match colormap {
        Some(map) => {
            let indices: Vec<u8> = rgba.chunks_exact(4).map(|p| map.iter().position(|c| c[..] == p[..3]).unwrap_or(0) as u8).collect();
            (map.to_vec(), indices)
        }
        None => {
            let mut planes = [Plane { w: size.0 as usize, h: size.1 as usize, offset: (0, 0), rgba: std::mem::take(&mut rgba) }];
            let colors = if has_alpha { 255 } else { 256 };
            let map = convert(&mut planes, &IndexedPalette::Generate { colors }, IndexedDither::None, false, false);
            rgba = std::mem::take(&mut planes[0].rgba);
            let colors = map.as_ref().map_or_else(|| vec![[0; 3]], |m| m.colors.clone());
            let indices = rgba.chunks_exact(4).map(|p| map.as_ref().map_or(0, |m| m.nearest([p[0], p[1], p[2]]))).collect();
            (colors, indices)
        }
    };
    let mut indices: Vec<u8> = indices;
    let transparent = if has_alpha {
        // 透明色:色表還有空位就接在後面,滿了就借一個沒用到的。
        let index = if palette.len() < 256 {
            palette.push([0; 3]);
            palette.len() - 1
        } else {
            let mut used = [false; 256];
            rgba.chunks_exact(4).zip(&indices).filter(|(p, _)| p[3] > 127).for_each(|(_, &i)| used[i as usize] = true);
            used.iter().position(|&u| !u).ok_or_else(|| err("the colormap has no free entry for transparency"))?
        } as u8;
        indices.iter_mut().zip(rgba.chunks_exact(4)).filter(|(_, p)| p[3] <= 127).for_each(|(i, _)| *i = index);
        Some(index)
    } else {
        None
    };
    let flat: Vec<u8> = palette.iter().flatten().copied().collect();
    let mut encoder = gif::Encoder::new(sink, width, height, &flat).map_err(err)?;
    let frame = gif::Frame { width, height, transparent, buffer: indices.into(), ..Default::default() };
    encoder.write_frame(&frame).map_err(err)?;
    Ok(())
}

impl FileFormat for GifFormat {
    fn name(&self) -> &str {
        "gif"
    }

    fn extensions(&self) -> &[&str] {
        &["gif"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a")
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        let mut bytes = Vec::new();
        source.read_to_end(&mut bytes)?;
        decode(&bytes)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, _options: &Args) -> Result<()> {
        let (w, h, rgba) = flattened_rgba8(input)?;
        encode((w, h), rgba, input.info.colormap.as_deref().map(|c| &c[..]), sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_colors_and_transparency_survive_the_round_trip() {
        let rgba = vec![255, 0, 0, 255, 0, 255, 0, 255, 9, 9, 9, 0];
        let mut file = Vec::new();
        encode((3, 1), rgba, None, &mut file).unwrap();
        let image = decode(&file).unwrap();
        let LoadedContent::Raster(b) = &image.layers[0].content else { panic!("expected a raster layer") };
        assert_eq!(b.data[..8], [255, 0, 0, 255, 0, 255, 0, 255]);
        assert_eq!(b.data[11], 0);
        assert!(image.layers[0].has_alpha);
        assert_eq!(image.colormap.map(|c| c.len()), Some(4));
    }

    #[test]
    fn frame_names_follow_gimp() {
        use gif::DisposalMethod::{Any, Background, Keep};
        assert_eq!(frame_name(1, 10, true, Any), "Background (100ms)");
        assert_eq!(frame_name(2, 5, true, Keep), "Frame 2 (50ms) (combine)");
        assert_eq!(frame_name(3, 0, false, Background), "Frame 3 (replace)");
    }
}
