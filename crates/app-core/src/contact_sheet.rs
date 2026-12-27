//! File > Create > Contact Sheet:把一個資料夾裡的影像縮圖排成一張或多張 `index<N>.jpg`(寫回同一資料夾)。
//!
//! 移植自 GIMP 的 `plug-ins/script-fu/scripts/test/contactsheet.scm`(GPL-3.0-or-later):版面表、長寬比、置中、
//! 跳過 `index*`、標題列與檔名圖說。未對齊:字型只能選家族(沒有粗體 / 斜體);檔案依名稱排序(原腳本是目錄順序);
//! 縮圖經暫存 PNG 放進版面。

use std::path::{Path, PathBuf};

use gimp_engine::command::{LayerPatch, LayerPosition};
use gimp_engine::model::TextParams;
use gimp_engine::{Command, DocId, Engine, Interpolation, LayerId, Point, Rgba, Size};
use gimp_engine_mem::MemEngine;

/// (紙張, 縮圖框, 水平與垂直間距, 水平與垂直位移, 每列與每欄的最後一個索引)。
struct Layout {
    sheet: (u32, u32),
    thumb: (u32, u32),
    border: (i32, i32),
    off: (i32, i32),
    last: i32,
}

pub const SHEETS: [&str; 5] = ["640 x 480", "800 x 600", "1024 x 768", "1280 x 1024", "1600 x 1200"];

fn layout(size: usize) -> Layout {
    let (sheet, thumb, border, off, last) = [
        ((640, 480), (90, 68), (32, 23), (-1, 0), 4),
        ((800, 600), (119, 90), (34, 25), (0, 0), 4),
        ((1024, 768), (133, 100), (32, 24), (1, 0), 5),
        ((1280, 1024), (133, 100), (24, 25), (0, 0), 7),
        ((1600, 1200), (120, 90), (36, 25), (2, 0), 9),
    ][size.min(4)];
    Layout { sheet, thumb, border, off, last }
}

fn run(e: &MemEngine, command: Command) -> Result<gimp_engine::command::CommandOutcome, String> {
    e.execute(command).map_err(|e| e.to_string())
}

/// 加一行字,水平置中在 `centre`;`top(高度)` 給出 y。
fn caption(e: &MemEngine, doc: DocId, text: String, size: f32, color: Rgba, centre: i32, top: impl Fn(i32) -> i32) -> Result<(), String> {
    let params = TextParams { text, size, color, ..Default::default() };
    let layer = run(e, Command::AddTextLayer { doc, text: params, at: Point { x: 0, y: 0 } })?.created_layers[0];
    let info = e.document(doc).map_err(|e| e.to_string())?;
    let found = info.layers.iter().find(|l| l.id == layer).ok_or("the text layer is missing")?;
    let offset = Point { x: centre - found.size.w as i32 / 2, y: top(found.size.h as i32) };
    move_to(e, doc, layer, offset)
}

fn move_to(e: &MemEngine, doc: DocId, layer: LayerId, offset: Point) -> Result<(), String> {
    run(e, Command::SetLayer { doc, layer, patch: LayerPatch { offset: Some(offset), ..Default::default() } }).map(|_| ())
}

/// 縮到縮圖框內、保持長寬比,存成 `temp`;回傳縮好的大小。開不了的檔案回傳錯誤(呼叫端跳過)。
fn thumbnail(e: &MemEngine, file: &Path, frame: (u32, u32), temp: &Path) -> Result<Size, String> {
    let doc = run(e, Command::OpenDocument { path: file.to_owned() })?.created_docs[0];
    let made = (|| {
        let size = e.document(doc).map_err(|e| e.to_string())?.size;
        let ratio = size.w as f64 / size.h as f64;
        let small = if size.w > size.h {
            Size { w: frame.0, h: ((frame.0 as f64 / ratio).round() as u32).max(1) }
        } else {
            Size { w: ((frame.1 as f64 * ratio).round() as u32).max(1), h: frame.1 }
        };
        run(e, Command::ScaleImage { doc, size: small, interpolation: Interpolation::Cubic })?;
        run(e, Command::ExportImage { doc, path: temp.to_owned(), format: None, options: vec![] })?;
        Ok(small)
    })();
    let _ = run(e, Command::CloseDocument { doc });
    made
}

/// 回傳寫出的版面檔與放進去的影像數。
pub fn contact_sheet(dir: &Path, size: usize, text: Rgba, background: Rgba) -> Result<(Vec<PathBuf>, usize), String> {
    let e = MemEngine::new();
    let l = layout(size);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .filter_map(|f| f.ok().map(|f| f.path()))
        .filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("index")))
        .collect();
    files.sort();
    let temp = std::env::temp_dir().join(format!("gimp-rust-contact-{}.png", std::process::id()));
    let (mut written, mut count) = (Vec::new(), 0);
    // 目前的版面與下一格(欄, 列)。
    let mut sheet: Option<(DocId, i32, i32)> = None;
    let finish = |e: &MemEngine, doc: DocId, written: &mut Vec<PathBuf>| {
        let path = dir.join(format!("index{}.jpg", written.len() + 1));
        run(e, Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] })?;
        written.push(path);
        run(e, Command::CloseDocument { doc }).map(|_| ())
    };
    for file in &files {
        let Ok(small) = thumbnail(&e, file, l.thumb, &temp) else { continue };
        let (doc, x, y) = match sheet {
            Some(s) => s,
            None => {
                let doc = run(&e, Command::NewDocument {
                    size: Size { w: l.sheet.0, h: l.sheet.1 },
                    format: gimp_engine::PixelFormat::RGBA8,
                    color_space: gimp_engine::ColorSpace::SRGB,
                    blend_space: gimp_engine::BlendSpace::Linear,
                    background: Some(background),
                    resolution: Default::default(),
                    unit: gimp_engine::Unit::Pixel,
                    icc_profile: None,
                })?
                .created_docs[0];
                let folder = dir.file_name().map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned());
                let title = format!("Contact Sheet {} for directory {folder}", written.len() + 1);
                caption(&e, doc, title, 14.0, text, l.sheet.0 as i32 / 2, |h| (l.border.1 + l.off.1 - h) / 2)?;
                (doc, 0, 0)
            }
        };
        let cell = (l.border.0 + l.off.0 + x * (l.thumb.0 as i32 + l.border.0), l.border.1 + l.off.1 + y * (l.thumb.1 as i32 + l.border.1));
        for layer in run(&e, Command::ImportLayers { doc, path: temp.clone(), at: LayerPosition::Top })?.created_layers {
            move_to(&e, doc, layer, Point { x: cell.0 + (l.thumb.0 as i32 - small.w as i32) / 2, y: cell.1 + (l.thumb.1 as i32 - small.h as i32) / 2 })?;
        }
        let name = file.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        caption(&e, doc, name, 12.0, text, cell.0 + l.thumb.0 as i32 / 2, |_| cell.1 + l.thumb.1 as i32 + 6)?;
        count += 1;
        let (mut x, mut y) = (x + 1, y);
        if x > l.last {
            (x, y) = (0, y + 1);
        }
        sheet = if y > l.last {
            finish(&e, doc, &mut written)?;
            None
        } else {
            Some((doc, x, y))
        };
    }
    if let Some((doc, ..)) = sheet {
        finish(&e, doc, &mut written)?;
    }
    let _ = std::fs::remove_file(temp);
    Ok((written, count))
}
