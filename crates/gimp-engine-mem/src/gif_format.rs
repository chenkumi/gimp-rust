// SPDX-License-Identifier: GPL-3.0-or-later
//! GIF:實作 `FileFormat`。
//!
//! 行為照 GIMP `plug-ins/common/file-gif-load.c`(`ReadGIF`、`ReadImage`)與 `file-gif-export.c`:每一格是一個
//! 圖層(第一格在最下面),名稱帶延遲與上一格的處置方式;各格色表相同時開成索引色影像,否則開成 RGB。
//! 匯出預設合成成一格;選項 `as-animation` 時每個頂層圖層一格(最下面先),延遲與處置方式從圖層名稱讀
//! (`parse_ms_tag`、`parse_disposal_tag`),選項 `loop`、`number-of-repeats`、`default-delay`、`default-dispose`
//! (`unspecified` / `combine` / `replace`)、`force-delay`、`force-dispose` 與預設值同 GIMP。非索引色影像照
//! `libgimp/gimpexportoptions.c`(`export_convert_indexed`)轉索引色,有透明時 255 色加一個透明色,不抖色。
//!
//! 未對齊:
//! - 解碼與 LZW 用 `gif` 套件;延遲 0、沒有透明也沒有處置方式的格視為沒有圖形控制區塊,名稱不帶時間;
//! - 灰階影像沒有灰階 GIF 的開啟(一律是索引色或 RGB);
//! - 不能匯出交錯;註解沒有關掉寫出的選項;
//! - 超出畫布的圖層直接裁掉(GIMP 非互動時相同,互動時會先問)。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::command::{IndexedDither, IndexedPalette, Value};
use gimp_engine::extension::{Args, LoadedContent, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Point, Result, Size};

use crate::indexed::{convert, Plane};
use crate::raster_formats::{err, flattened_rgba8, single_layer, to_rgba8};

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

/// 最後一個註解擴充區塊(`ReadGIF`);不是 UTF-8 的不收。GIMP 每個子區塊各自覆蓋,長註解只剩最後 255 位元組,
/// 這裡接起來(未照抄)。
fn comment_of(bytes: &[u8]) -> Option<String> {
    // 調色盤:旗標的最高位元表示有,最低三位元是大小。
    let table = |flags: u8| if flags & 0x80 != 0 { 3 << ((flags & 7) + 1) } else { 0 };
    let mut at = 13 + table(*bytes.get(10)?);
    let mut found = None;
    loop {
        let comment = match *bytes.get(at)? {
            0x21 => {
                let is_comment = *bytes.get(at + 1)? == 0xFE;
                at += 2;
                is_comment
            }
            0x2C => {
                // 影像描述、區域色表、LZW 起始碼長。
                at += 11 + table(*bytes.get(at + 9)?);
                false
            }
            _ => return found,
        };
        let mut data = Vec::new();
        loop {
            let n = usize::from(*bytes.get(at)?);
            data.extend_from_slice(bytes.get(at + 1..at + 1 + n)?);
            at += 1 + n;
            if n == 0 {
                break;
            }
        }
        if comment {
            found = String::from_utf8(data).ok().map(|t| t.trim_end_matches('\0').to_owned()).or(found);
        }
    }
}

/// GIF 的註解只收 7 位元 ASCII,其他的不寫(`file-gif-export.c`)。
fn write_comment<W: Write>(encoder: &mut gif::Encoder<W>, comment: &str) -> Result<()> {
    if !comment.is_empty() && comment.is_ascii() {
        encoder.write_raw_extension(gif::AnyExtension(0xFE), &[comment.as_bytes()]).map_err(err)?;
    }
    Ok(())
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
    image.comment = comment_of(bytes).unwrap_or_default();
    debug_assert!(image.layers.iter().all(|l| matches!(l.content, LoadedContent::Raster(_))));
    Ok(image)
}

/// 合成好的 RGBA 寫成一格。`colormap` 是索引色影像的色表。
/// `parse_ms_tag`:名稱裡第一個「(數字ms)」的毫秒數。
pub(crate) fn delay_tag(name: &str) -> Option<u32> {
    name.split('(').skip(1).find_map(|part| {
        let digits = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let rest = &part.as_bytes()[digits..];
        // GIMP 在第一個「(數字」就停下,後面不是 `ms` 就當作沒有。
        (digits > 0).then(|| (rest.len() > 2 && rest[..2].eq_ignore_ascii_case(b"ms")).then(|| part[..digits].parse().ok()).flatten())
    })?
}

/// `parse_disposal_tag`
fn disposal_tag(name: &str) -> Option<gif::DisposalMethod> {
    let at = |tag: &str| name.find(tag);
    match (at("(combine)"), at("(replace)")) {
        (Some(c), Some(r)) if r < c => Some(gif::DisposalMethod::Background),
        (Some(_), _) => Some(gif::DisposalMethod::Keep),
        (None, Some(_)) => Some(gif::DisposalMethod::Background),
        (None, None) => None,
    }
}

/// 動畫的匯出選項(名稱與預設值同 GIMP)。
struct Animation {
    repeats: Option<u16>,
    default_delay: u32,
    default_dispose: gif::DisposalMethod,
    force_delay: bool,
    force_dispose: bool,
    interlace: bool,
}

impl Animation {
    fn from(options: &Args) -> Option<Self> {
        let flag = |name: &str, default: bool| match options.get(name) {
            Some(Value::Bool(b)) => *b,
            _ => default,
        };
        let int = |name: &str, default: i64| match options.get(name) {
            Some(Value::Int(i)) => *i,
            Some(Value::Float(f)) => *f as i64,
            _ => default,
        };
        flag("as-animation", false).then(|| {
            let loops = flag("loop", true);
            let repeats = int("number-of-repeats", 0).clamp(0, i16::MAX as i64 - 1) as u16;
            Animation {
                repeats: if loops { Some(0) } else { (repeats > 0).then_some(repeats) },
                default_delay: int("default-delay", 100).clamp(0, i32::MAX as i64) as u32,
                default_dispose: match options.get("default-dispose") {
                    Some(Value::String(s)) if s == "combine" => gif::DisposalMethod::Keep,
                    Some(Value::String(s)) if s == "replace" => gif::DisposalMethod::Background,
                    _ => gif::DisposalMethod::Any,
                },
                force_delay: flag("force-delay", false),
                force_dispose: flag("force-dispose", false),
                interlace: flag("interlace", false),
            }
        })
    }
}

/// 一格:RGBA8 像素、大小與在畫布上的位置(已裁到畫布內),名稱帶延遲與處置方式。
struct Cel {
    name: String,
    at: (u16, u16),
    size: (u16, u16),
    rgba: Vec<u8>,
}

/// 把圖層裁到畫布內;完全在外面的剩一個透明像素,格數與延遲才不會少。
fn crop(name: String, offset: Point, (w, h): (u32, u32), rgba: &[u8], canvas: (u16, u16)) -> Cel {
    let span = |off: i32, len: u32, max: u16| {
        let from = (off as i64).clamp(0, max as i64);
        (from, (off as i64 + len as i64).clamp(0, max as i64) - from)
    };
    let ((x, cw), (y, ch)) = (span(offset.x, w, canvas.0), span(offset.y, h, canvas.1));
    if cw == 0 || ch == 0 {
        return Cel { name, at: (0, 0), size: (1, 1), rgba: vec![0; 4] };
    }
    let mut out = Vec::with_capacity((cw * ch * 4) as usize);
    for row in y..y + ch {
        let start = ((row - offset.y as i64) * w as i64 + x - offset.x as i64) as usize * 4;
        out.extend_from_slice(&rgba[start..start + cw as usize * 4]);
    }
    Cel { name, at: (x as u16, y as u16), size: (cw as u16, ch as u16), rgba: out }
}

/// 整張影像共用一份色表;回傳色表、每格的索引與透明色。
type Indexed = (Vec<[u8; 3]>, Vec<Vec<u8>>, Option<u8>);

fn index(frames: Vec<(u32, u32, Vec<u8>)>, colormap: Option<&[[u8; 3]]>) -> Result<Indexed> {
    let has_alpha = frames.iter().any(|f| f.2.chunks_exact(4).any(|p| p[3] <= 127));
    let mut planes: Vec<Plane> = frames.into_iter().map(|(w, h, rgba)| Plane { w: w as usize, h: h as usize, offset: (0, 0), rgba, dither: true }).collect();
    let (mut palette, mut indices): (Vec<[u8; 3]>, Vec<Vec<u8>>) = match colormap {
        Some(map) => {
            let find = |p: &[u8]| map.iter().position(|c| c[..] == p[..3]).unwrap_or(0) as u8;
            (map.to_vec(), planes.iter().map(|plane| plane.rgba.chunks_exact(4).map(find).collect()).collect())
        }
        None => {
            let colors = if has_alpha { 255 } else { 256 };
            let map = convert(&mut planes, &IndexedPalette::Generate { colors }, IndexedDither::None, false, false);
            let colors = map.as_ref().map_or_else(|| vec![[0; 3]], |m| m.colors.clone());
            let nearest = |p: &[u8]| map.as_ref().map_or(0, |m| m.nearest([p[0], p[1], p[2]]));
            (colors, planes.iter().map(|plane| plane.rgba.chunks_exact(4).map(nearest).collect()).collect())
        }
    };
    let transparent = if has_alpha {
        // 透明色:色表還有空位就接在後面,滿了就借一個沒用到的。
        let index = if palette.len() < 256 {
            palette.push([0; 3]);
            palette.len() - 1
        } else {
            let mut used = [false; 256];
            for (plane, frame) in planes.iter().zip(&indices) {
                plane.rgba.chunks_exact(4).zip(frame).filter(|(p, _)| p[3] > 127).for_each(|(_, &i)| used[i as usize] = true);
            }
            used.iter().position(|&u| !u).ok_or_else(|| err("the colormap has no free entry for transparency"))?
        } as u8;
        for (plane, frame) in planes.iter().zip(&mut indices) {
            frame.iter_mut().zip(plane.rgba.chunks_exact(4)).filter(|(_, p)| p[3] <= 127).for_each(|(i, _)| *i = index);
        }
        Some(index)
    } else {
        None
    };
    Ok((palette, indices, transparent))
}

fn canvas_size(size: (u32, u32)) -> Result<(u16, u16)> {
    match (u16::try_from(size.0), u16::try_from(size.1)) {
        (Ok(w), Ok(h)) => Ok((w, h)),
        _ => Err(err("GIF images are limited to 65535 pixels per side")),
    }
}

fn encode(size: (u32, u32), rgba: Vec<u8>, colormap: Option<&[[u8; 3]]>, interlace: bool, comment: &str, sink: &mut dyn Write) -> Result<()> {
    let (width, height) = canvas_size(size)?;
    let (palette, mut indices, transparent) = index(vec![(size.0, size.1, rgba)], colormap)?;
    let flat: Vec<u8> = palette.iter().flatten().copied().collect();
    let mut encoder = gif::Encoder::new(sink, width, height, &flat).map_err(err)?;
    write_comment(&mut encoder, comment)?;
    let mut buffer = indices.remove(0);
    if interlace {
        buffer = interlaced(&buffer, width as usize);
    }
    let frame = gif::Frame { width, height, transparent, interlaced: interlace, buffer: buffer.into(), ..Default::default() };
    encoder.write_frame(&frame).map_err(err)?;
    Ok(())
}

/// 交錯 GIF 的列順序:0 起每 8 列、4 起每 8 列、2 起每 4 列、1 起每 2 列。
fn interlaced(rows: &[u8], width: usize) -> Vec<u8> {
    let lines: Vec<&[u8]> = rows.chunks(width.max(1)).collect();
    [(0, 8), (4, 8), (2, 4), (1, 2)].iter().flat_map(|&(from, step)| lines.iter().skip(from).step_by(step).flat_map(|l| l.iter().copied())).collect()
}

/// `cels` 由下到上。一格的處置方式寫在它上面那一層的名稱裡(最上面那格用預設值)。
fn encode_animation(canvas: (u16, u16), mut cels: Vec<Cel>, colormap: Option<&[[u8; 3]]>, a: &Animation, comment: &str, sink: &mut dyn Write) -> Result<()> {
    let pixels = cels.iter_mut().map(|c| (c.size.0 as u32, c.size.1 as u32, std::mem::take(&mut c.rgba))).collect();
    let (palette, indices, transparent) = index(pixels, colormap)?;
    let flat: Vec<u8> = palette.iter().flatten().copied().collect();
    let mut encoder = gif::Encoder::new(sink, canvas.0, canvas.1, &flat).map_err(err)?;
    write_comment(&mut encoder, comment)?;
    let many = cels.len() > 1;
    if let Some(repeats) = a.repeats.filter(|_| many) {
        encoder.set_repeat(if repeats == 0 { gif::Repeat::Infinite } else { gif::Repeat::Finite(repeats) }).map_err(err)?;
    }
    for (i, (cel, buffer)) in cels.iter().zip(indices).enumerate() {
        let dispose = cels.get(i + 1).filter(|_| !a.force_dispose).and_then(|next| disposal_tag(&next.name)).unwrap_or(a.default_dispose);
        let ms = delay_tag(&cel.name).filter(|_| !a.force_delay).unwrap_or(a.default_delay);
        let mut delay = ((ms as u64 + 5) / 10).min(u16::MAX as u64) as u16;
        // 無限重播又沒有延遲會佔滿 CPU,GIMP 補 1。
        if many && a.repeats == Some(0) && delay == 0 {
            delay = 1;
        }
        let ((left, top), (width, height)) = (cel.at, cel.size);
        let buffer = if a.interlace { interlaced(&buffer, width as usize) } else { buffer };
        let frame = gif::Frame { left, top, width, height, delay, dispose, transparent, interlaced: a.interlace, buffer: buffer.into(), ..Default::default() };
        encoder.write_frame(&frame).map_err(err)?;
    }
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

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let colormap = input.info.colormap.as_deref().map(|c| &c[..]);
        let Some(animation) = Animation::from(options) else {
            let (w, h, rgba) = flattened_rgba8(input)?;
            let interlace = matches!(options.get("interlace"), Some(Value::Bool(true)));
            return encode((w, h), rgba, colormap, interlace, &input.info.comment, sink);
        };
        let info = input.info;
        let canvas = canvas_size((info.size.w, info.size.h))?;
        let mut cels = Vec::new();
        for l in info.layers.iter().rev().filter(|l| !l.floating) {
            let (w, h, mut rgba) = to_rgba8((input.read_layer)(Some(l.id))?)?;
            if l.has_mask && l.mask_apply
                && let Some(mask) = (input.read_mask)(l.id)?
            {
                rgba.chunks_exact_mut(4).zip(crate::layermask::gray8(&mask)).for_each(|(p, m)| p[3] = ((p[3] as u32 * m as u32 + 127) / 255) as u8);
            }
            cels.push(crop(l.name.clone(), l.offset, (w, h), &rgba, canvas));
        }
        encode_animation(canvas, cels, colormap, &animation, &info.comment, sink)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_colors_and_transparency_survive_the_round_trip() {
        let rgba = vec![255, 0, 0, 255, 0, 255, 0, 255, 9, 9, 9, 0];
        let mut file = Vec::new();
        encode((3, 1), rgba, None, false, "", &mut file).unwrap();
        let image = decode(&file).unwrap();
        let LoadedContent::Raster(b) = &image.layers[0].content else { panic!("expected a raster layer") };
        assert_eq!(b.data[..8], [255, 0, 0, 255, 0, 255, 0, 255]);
        assert_eq!(b.data[11], 0);
        assert!(image.layers[0].has_alpha);
        assert_eq!(image.colormap.map(|c| c.len()), Some(4));
    }

    #[test]
    fn an_animation_takes_delay_and_disposal_from_the_layer_names() {
        assert_eq!((delay_tag("Frame 2 (50ms)"), delay_tag("a (x) (7MS)"), delay_tag("b (3s) (9ms)")), (Some(50), Some(7), None));
        let cel = |name: &str, color: [u8; 4]| crop(name.into(), Point { x: -1, y: 0 }, (3, 1), &color.repeat(3), (2, 1));
        let options: Args = [("as-animation".to_owned(), Value::Bool(true))].into_iter().collect();
        let mut file = Vec::new();
        let cels = vec![cel("low", [255, 0, 0, 255]), cel("high (40ms) (replace)", [0, 0, 255, 255])];
        encode_animation((2, 1), cels, None, &Animation::from(&options).unwrap(), "", &mut file).unwrap();
        let image = decode(&file).unwrap();
        let names: Vec<_> = image.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Frame 2 (40ms) (replace)", "Background (100ms)"]);
    }

    #[test]
    fn frame_names_follow_gimp() {
        use gif::DisposalMethod::{Any, Background, Keep};
        assert_eq!(frame_name(1, 10, true, Any), "Background (100ms)");
        assert_eq!(frame_name(2, 5, true, Keep), "Frame 2 (50ms) (combine)");
        assert_eq!(frame_name(3, 0, false, Background), "Frame 3 (replace)");
    }
}
