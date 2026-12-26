//! PDF 匯入與匯出。匯入:每頁點陣化成一個圖層(行為依 `plug-ins/common/file-pdf-load.c`,用 `hayro` 代替 poppler)。
//!
//! 預設值同原版:300 ppi、填白背景、反鋸齒;第一頁在最下面,`reverse-order` 反過來。
//! 與 GIMP 的差異:圖層名稱是「Page N」(不讀頁面標籤);「開成多張影像」與密碼輸入的介面未做
//! (有 `password` 選項);匯入對話框只能挑頁面,解析度固定用預設。
//!
//! 匯出(行為依 `file-pdf-export.c`):每頁是一張點陣影像,大小依影像解析度;`layers-as-pages`(預設關)一個
//! 頂層圖層一頁、最下面的先寫,`reverse-order` 反過來;`ignore-hidden`、`apply-masks`、`fill-background-color`
//! 預設開(背景固定填白,原版用目前背景色)。向量化、文字保留為文字、多影像匯出未做。

use std::io::{Read, Write};
use std::fmt::Write as _;
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Resolution, Result, Size, Value};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::{TRANSPARENT, WHITE};
use hayro::{PixmapSettings, RenderCache, RenderSettings};

use crate::raster_formats::{err, number, read_all, single_layer, to_rgba8};

pub(crate) struct PdfFormat;

/// `GIMP_VECTOR_LOAD_DEFAULT_PIXEL_DENSITY`。
const DENSITY: f64 = 300.0;
const MAX_PIXELS: u64 = 1 << 27;

fn open(bytes: Vec<u8>, password: &str) -> Result<Pdf> {
    Pdf::new_with_password(bytes, password).map_err(|e| err(format!("cannot read the PDF file: {e:?}")))
}

/// 頁數(給匯入對話框);讀不了回 0。
pub(crate) fn page_count(bytes: &[u8]) -> usize {
    open(bytes.to_vec(), "").map_or(0, |pdf| pdf.pages().len())
}

fn decode(bytes: Vec<u8>, options: &Args) -> Result<LoadedImage> {
    let text = |name: &str| match options.get(name) {
        Some(Value::String(s)) => Some(s.as_str()),
        _ => None,
    };
    let flag = |name: &str, default: bool| match options.get(name) {
        Some(Value::Bool(v)) => *v,
        _ => default,
    };
    let pdf = open(bytes, text("password").unwrap_or(""))?;
    let wanted: Option<Vec<usize>> = text("pages").map(|s| s.split(',').filter_map(|p| p.trim().parse().ok()).collect());
    let density = number(options, "pixel-density").unwrap_or(DENSITY).clamp(1.0, 4800.0);
    let scale = (density / 72.0) as f32;
    let render = RenderSettings { aliasing_threshold: (!flag("antialias", true)).then_some(127), ..Default::default() };
    let settings = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: if flag("white-background", true) { WHITE } else { TRANSPARENT } };
    let cache = RenderCache::new();
    let interpreter = InterpreterSettings::default();

    let mut layers = Vec::new();
    let (mut canvas, mut total) = ((0u32, 0u32), 0u64);
    for (index, page) in pdf.pages().iter().enumerate() {
        if wanted.as_ref().is_some_and(|w| !w.contains(&index)) {
            continue;
        }
        let (pw, ph) = page.render_dimensions();
        let (w, h) = ((pw * scale).ceil(), (ph * scale).ceil());
        total += w as u64 * h as u64;
        if !(1.0..=f32::from(u16::MAX)).contains(&w) || !(1.0..=f32::from(u16::MAX)).contains(&h) || total > MAX_PIXELS {
            return Err(err("the PDF pages are too large to rasterize"));
        }
        let pixmap = hayro::render(page, &cache, &interpreter, &render, &settings);
        let size = Size { w: u32::from(pixmap.width()), h: u32::from(pixmap.height()) };
        let data: Vec<u8> = pixmap.data().iter().flat_map(|p| {
            let a = u32::from(p.a);
            let un = |v: u8| if a == 0 { 0 } else { ((u32::from(v) * 255 + a / 2) / a).min(255) as u8 };
            [un(p.r), un(p.g), un(p.b), p.a]
        }).collect();
        canvas = (canvas.0.max(size.w), canvas.1.max(size.h));
        let mut layer = single_layer(size, data, true, None, None).layers.remove(0);
        layer.name = format!("Page {}", index + 1);
        layers.push(layer);
    }
    if layers.is_empty() {
        return Err(err("no PDF page was selected"));
    }
    // 圖層清單由上到下;預設第一頁在最下面。
    if !flag("reverse-order", false) {
        layers.reverse();
    }
    let mut image = single_layer(Size { w: canvas.0, h: canvas.1 }, vec![], true, None, Some(Resolution { x: density, y: density }));
    image.layers = layers;
    Ok(image)
}

/// 一頁上的一張影像:RGBA8 與它在影像座標的位置。
struct Picture {
    size: (u32, u32),
    offset: (i32, i32),
    rgba: Vec<u8>,
}

fn pictures(input: &SaveInput<'_>, flag: &dyn Fn(&str, bool) -> bool) -> Result<Vec<Picture>> {
    let info = input.info;
    if !flag("layers-as-pages", false) {
        let (w, h, rgba) = to_rgba8((input.read_layer)(None)?)?;
        return Ok(vec![Picture { size: (w, h), offset: (0, 0), rgba }]);
    }
    let mut out = Vec::new();
    // 清單由上到下;最下面的是第一頁。
    for l in info.layers.iter().rev().filter(|l| !l.floating) {
        if flag("ignore-hidden", true) && (!l.visible || l.opacity <= 0.0) {
            continue;
        }
        let (w, h, mut rgba) = to_rgba8((input.read_layer)(Some(l.id))?)?;
        if l.has_mask && flag("apply-masks", true) {
            if let Some(mask) = (input.read_mask)(l.id)? {
                for (p, &m) in rgba.chunks_exact_mut(4).zip(&mask.data) {
                    p[3] = ((u32::from(p[3]) * u32::from(m) + 127) / 255) as u8;
                }
            }
        }
        for p in rgba.chunks_exact_mut(4) {
            p[3] = (f32::from(p[3]) * l.opacity.clamp(0.0, 1.0) + 0.5) as u8;
        }
        out.push(Picture { size: (w, h), offset: (l.offset.x, l.offset.y), rgba });
    }
    if flag("reverse-order", false) {
        out.reverse();
    }
    if out.is_empty() {
        return Err(err("there is no visible layer to export"));
    }
    Ok(out)
}

fn zlib(data: &[u8]) -> Result<Vec<u8>> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data)?;
    Ok(e.finish()?)
}

fn encode(input: &SaveInput<'_>, options: &Args) -> Result<Vec<u8>> {
    let flag = |name: &str, default: bool| match options.get(name) {
        Some(Value::Bool(v)) => *v,
        _ => default,
    };
    let pages = pictures(input, &flag)?;
    let fill = flag("fill-background-color", true);
    let res = input.info.resolution;
    let pt = |v: f64, dpi: f64| v * 72.0 / if dpi > 0.0 { dpi } else { 72.0 };
    let size = input.info.size;
    let (pw, ph) = (pt(size.w.into(), res.x), pt(size.h.into(), res.y));

    // 物件 1 是目錄、2 是頁面樹,之後依序追加。
    let mut objects: Vec<Vec<u8>> = vec![b"<</Type/Catalog/Pages 2 0 R>>".to_vec(), Vec::new()];
    let stream = |objects: &mut Vec<Vec<u8>>, dict: String, body: Vec<u8>| {
        let mut o = format!("<<{dict}/Length {}>>stream\n", body.len()).into_bytes();
        o.extend(body);
        o.extend(b"\nendstream");
        objects.push(o);
        objects.len()
    };
    let mut kids = String::new();
    for page in pages {
        let (w, h) = page.size;
        let mut rgb: Vec<u8> = Vec::with_capacity(w as usize * h as usize * 3);
        let alpha: Vec<u8> = page.rgba.chunks_exact(4).map(|p| p[3]).collect();
        let translucent = alpha.iter().any(|&a| a != 255);
        for p in page.rgba.chunks_exact(4) {
            if fill && translucent {
                let a = u32::from(p[3]);
                rgb.extend(p[..3].iter().map(|&c| ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8));
            } else {
                rgb.extend(&p[..3]);
            }
        }
        let image = format!("/Type/XObject/Subtype/Image/Width {w}/Height {h}/BitsPerComponent 8/Filter/FlateDecode");
        let mask = if translucent && !fill {
            let n = stream(&mut objects, format!("{image}/ColorSpace/DeviceGray"), zlib(&alpha)?);
            format!("/SMask {n} 0 R")
        } else {
            String::new()
        };
        let xobject = stream(&mut objects, format!("{image}/ColorSpace/DeviceRGB{mask}"), zlib(&rgb)?);
        // PDF 的原點在左下。
        let (dw, dh) = (pt(w.into(), res.x), pt(h.into(), res.y));
        let (x, y) = (pt(page.offset.0.into(), res.x), ph - pt(page.offset.1.into(), res.y) - dh);
        let mut content = String::new();
        let _ = write!(content, "q {dw:.4} 0 0 {dh:.4} {x:.4} {y:.4} cm /I Do Q");
        let content = stream(&mut objects, String::new(), content.into_bytes());
        objects.push(format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 {pw:.4} {ph:.4}]/Resources<</XObject<</I {xobject} 0 R>>>>/Contents {content} 0 R>>").into_bytes());
        let _ = write!(kids, "{} 0 R ", objects.len());
    }
    objects[1] = format!("<</Type/Pages/Kids[{kids}]/Count {}>>", kids.matches(" R ").count()).into_bytes();

    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend(o);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for at in offsets {
        out.extend(format!("{at:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes());
    Ok(out)
}

impl FileFormat for PdfFormat {
    fn name(&self) -> &str {
        "pdf"
    }

    fn extensions(&self) -> &[&str] {
        &["pdf"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"%PDF-")
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        decode(read_all(source)?, &Args::default())
    }

    fn load_with(&self, source: &mut dyn Read, _path_hint: Option<&Path>, options: &Args) -> Result<LoadedImage> {
        decode(read_all(source)?, options)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        sink.write_all(&encode(input, options)?)?;
        Ok(())
    }
}
