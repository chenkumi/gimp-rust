//! GIMP 的 XCF 檔案格式(原生格式):實作 `FileFormat` trait。
//!
//! 移植自 GIMP(GPL-3.0-or-later)`app/xcf/xcf-save.c`(`xcf_save_image`、`xcf_save_image_props`、
//! `xcf_save_layer_props`、`xcf_save_layer`、`xcf_save_buffer`、`xcf_save_level`、`xcf_save_tile_zlib`)與
//! `app/xcf/xcf-load.c`(`xcf_load_image_header`、`xcf_load_image_props`、`xcf_load_layer`、`xcf_load_level`、
//! `xcf_load_tile_rle`、`xcf_load_tile_zlib`),以及 `app/core/gimpimage.c` 的 `gimp_image_get_xcf_version`、
//! `app/core/gimpgrid.c` 的格線 parasite。
//!
//! **寫出**:版本 23(GIMP 3.0 的格式:64 位元偏移、效果偏移、使用者單位新格式、感知混合空間),文件的精度
//! (8 / 16 位元整數、16 / 32 位元浮點),RGB 或灰階,zlib 壓縮的 64×64 分塊。內容:影像大小、解析度與單位、參考線
//! (自訂的鏡射軸不存)、取樣點、格線 parasite、ICC parasite、圖層(含群組、遮罩、文字參數、非破壞性濾鏡)、通道與
//! 選取、路徑。
//! **讀入**:版本 0 到 27,RLE / zlib / 無壓縮,RGB 與灰階(含 alpha),上述精度。
//!
//! **未對齊(不存 / 不讀,讀到時略過):**
//! - tattoo、item set、不認得的 parasite(含 GIMP 的 metadata)只原樣保留,引擎不解讀;路徑的 tattoo 依清單順序重編。
//! - 索引色只讀得回 8 位元非線性的影像。
//! - 不認得的圖層模式讀成 Normal。
//! - 每個圖層自己指定的混合 / 合成空間讀寫 `PROP_BLEND_SPACE` / `PROP_COMPOSITE_SPACE`(非線性併入感知式,LAB 不支援);
//!   所有圖層兩者都是感知式時整份文件當成感知混合。
//! - 浮動選取只支援附著在圖層上(附著在遮罩或通道上的不寫)。
//! - 濾鏡換成 GIMP 的運算名稱、屬性與單位(`xcf_filters.rs`);`gimp:equalize`、`gimp:white-balance` 與
//!   `gimp:polar-coordinates` GIMP 不收(它不讓這幾個當非破壞性濾鏡)。濾鏡遮罩隨濾鏡存讀。
//! - `icc-profile` parasite 原樣保留(不轉換)。

use rayon::prelude::*;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use gimp_engine::extension::{Args, LoadedContent, LoadedImage, LoadedLayer, PixelBuffer, SaveInput};
use gimp_engine::{
    BlendMode, BlendSpace, ColorSpace, EngineError, FileFormat, FormatCapabilities, Grid, GridStyle, Orientation,
    PixelFormat, Point, Resolution, Result, Size, Unit,
};

pub struct XcfFormat;

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::UnsupportedFormat(format!("xcf: {e}"))
}

const VERSION: u32 = 23;
const TILE: u32 = 64;
/// 影像與圖層單邊的上限(同讀檔時的檢查)。
const MAX_SIDE: u32 = 524_288;

// `PropType`(xcf-private.h)
const PROP_END: u32 = 0;
/// `PROP_LINK_LAYER`:旗標、來源檔路徑(可相對於 XCF)、寬高。
const PROP_LINK_LAYER: u32 = 48;
fn raw_block(kind: u32, data: &[u8]) -> gimp_engine::extension::ExtraBlock {
    gimp_engine::extension::ExtraBlock { key: format!("{RAW_PROP}{kind}"), data: data.to_vec() }
}

/// `PROP_PARASITES` 的內容;每一筆存成旗標(4 位元組)加資料。
fn read_kept_parasites(r: &mut In, end: usize, out: &mut Vec<gimp_engine::extension::ExtraBlock>) -> Result<()> {
    while r.p < end {
        let name = r.string()?;
        let flags = r.u32()?;
        let n = r.u32()? as usize;
        out.push(gimp_engine::extension::ExtraBlock { key: name, data: [&flags.to_be_bytes()[..], r.take(n)?].concat() });
    }
    Ok(())
}

/// 鍵以 `prefix` 開頭的保留資料編成屬性(讀取端接受多個 `PROP_PARASITES`)。
fn kept_props(prefix: &str, kept: &[gimp_engine::extension::ExtraBlock]) -> Vec<u8> {
    let (mut o, mut para) = (Out { b: Vec::new(), rle: false }, Out { b: Vec::new(), rle: false });
    for block in kept {
        let Some(name) = block.key.strip_prefix(prefix) else { continue };
        if let Some(kind) = name.strip_prefix(RAW_PROP).and_then(|k| k.parse().ok()) {
            o.prop(kind, &block.data);
        } else if let Some((flags, data)) = block.data.split_first_chunk::<4>() {
            para.string(name);
            para.u32(u32::from_be_bytes(*flags));
            para.u32(data.len() as u32);
            para.b.extend_from_slice(data);
        }
    }
    if !para.b.is_empty() {
        o.prop(PROP_PARASITES, &para.b);
    }
    o.b
}

/// `PROP_VECTOR_LAYER`:是否點陣化、路徑的 tattoo、要不要填色 / 描邊、`xcf_save_fill_options`、`xcf_save_stroke_options`。
const PROP_VECTOR_LAYER: u32 = 47;
const PROP_TATTOO: u32 = 20;
/// `PROP_TRANSFORM`:連結圖層的變換(位移、插值、3×3 浮點矩陣)。
const PROP_TRANSFORM: u32 = 49;
/// `LINK_LAYER_XCF_MODIFIED`(`gimplinklayer.c`)。
const LINK_LAYER_MODIFIED: u32 = 2;
const PROP_ACTIVE_LAYER: u32 = 2;
const PROP_ACTIVE_CHANNEL: u32 = 3;
const PROP_SELECTION: u32 = 4;
const PROP_SHOW_MASKED: u32 = 14;
const PROP_COLOR: u32 = 16;
const PROP_OPACITY: u32 = 6;
const PROP_MODE: u32 = 7;
const PROP_VISIBLE: u32 = 8;
const PROP_SELECTED_PATH: u32 = 43;
const PROP_LOCK_ALPHA: u32 = 10;
const PROP_APPLY_MASK: u32 = 11;
const PROP_EDIT_MASK: u32 = 12;
const PROP_SHOW_MASK: u32 = 13;
const PROP_OFFSETS: u32 = 15;
const PROP_COMPRESSION: u32 = 17;
const PROP_COLORMAP: u32 = 1;
const PROP_GUIDES: u32 = 18;
const PROP_OLD_SAMPLE_POINTS: u32 = 27;
const PROP_SAMPLE_POINTS: u32 = 39;
const PROP_RESOLUTION: u32 = 19;
const PROP_PARASITES: u32 = 21;
/// [`gimp_engine::extension::ExtraBlock::key`] 的前綴:影像 parasite。
const IMAGE_PARASITE_KEY: &str = "xcf:image-parasite:";
/// 版本 18 以前的路徑:`PROP_PATHS`(隱藏且最多一條開放筆劃時 GIMP 寫這個)與 `PROP_VECTORS`。
const PROP_PATHS: u32 = 23;
const PROP_VECTORS: u32 = 25;
const PROP_ITEM_SET: u32 = 40;
const PROP_ITEM_SET_ITEM: u32 = 41;
/// 原樣保留的屬性(tattoo、item set)與 parasite 共用鍵的格式:前綴之後是 parasite 名稱,或 [`RAW_PROP`] 加屬性編號。
const RAW_PROP: char = '\u{1}';
const IMAGE_KEY: &str = "xcf:image:";
const CHANNEL_KEY: &str = "xcf:channel:";
const PATH_KEY: &str = "xcf:path:";
/// 圖層 parasite 在影像狀態裡的鍵:前綴、圖層 ID、`:`、名稱。
pub(crate) const LAYER_PARASITE_KEY: &str = "xcf:layer-parasite:";
/// 本專案自己的 parasite 前綴:`metadata.rs` 的 EXIF / XMP / IPTC。
const OWN_METADATA_PARASITE: &str = "gimp-rust-";
/// `GIMP_ICC_PROFILE_PARASITE_NAME`(`app/core/gimpimage-color-profile.h`)。
const ICC_PARASITE: &str = "icc-profile";
/// 軟校樣:`GIMP_SIMULATION_ICC_PROFILE_PARASITE_NAME`、`image-simulation-intent`、`image-simulation-bpc`(各一個位元組,旗標 PERSISTENT)。
const SIMULATION_ICC_PARASITE: &str = "simulation-icc-profile";
const SIMULATION_INTENT_PARASITE: &str = "image-simulation-intent";
const SIMULATION_BPC_PARASITE: &str = "image-simulation-bpc";

/// `GimpColorRenderingIntent` 的編號:感知 0、相對比色 1、飽和度 2、絕對比色 3。
fn intent_from_byte(b: u8) -> Option<gimp_engine::RenderingIntent> {
    use gimp_engine::RenderingIntent as I;
    [I::Perceptual, I::RelativeColorimetric, I::Saturation, I::AbsoluteColorimetric].get(b as usize).copied()
}

fn intent_byte(i: gimp_engine::RenderingIntent) -> u8 {
    use gimp_engine::RenderingIntent as I;
    match i {
        I::Perceptual => 0,
        I::RelativeColorimetric => 1,
        I::Saturation => 2,
        I::AbsoluteColorimetric => 3,
    }
}
const PROP_UNIT: u32 = 22;
const PROP_USER_UNIT: u32 = 24;
/// 浮動選取:值是它附著的圖層在檔案裡的偏移。
const PROP_FLOATING_SELECTION: u32 = 5;
/// 讀檔時用來告訴引擎「這層是浮動選取」的標記(不寫回檔案)。
pub(crate) const FLOATING_KEY: &str = "floating-selection";
const PROP_GROUP_ITEM: u32 = 29;
const PROP_ITEM_PATH: u32 = 30;
const PROP_GROUP_ITEM_FLAGS: u32 = 31;
const PROP_FLOAT_OPACITY: u32 = 33;
const PROP_LOCK_CONTENT: u32 = 28;
const PROP_LOCK_POSITION: u32 = 32;
const PROP_COLOR_TAG: u32 = 34;
const PROP_LOCK_VISIBILITY: u32 = 42;
const PROP_BLEND_SPACE: u32 = 37;
const PROP_COMPOSITE_SPACE: u32 = 36;
/// `GIMP_LAYER_COLOR_SPACE_RGB_LINEAR` 與 `RGB_NON_LINEAR`。
const COLOR_SPACE_LINEAR: i32 = 1;
const COLOR_SPACE_NON_LINEAR: i32 = 2;
const PROP_COMPOSITE_MODE: u32 = 35;
/// `GimpLayerCompositeMode`。
const COMPOSITE_UNION: i32 = 1;
const COMPOSITE_CLIP_TO_BACKDROP: i32 = 2;
const COMPOSITE_CLIP_TO_LAYER: i32 = 3;
const COMPOSITE_INTERSECTION: i32 = 4;

const COMPRESS_NONE: u8 = 0;
const COMPRESS_RLE: u8 = 1;
const COMPRESS_ZLIB: u8 = 2;

/// `GIMP_LAYER_MODE_*`(operations-enums.h)與引擎的 `BlendMode`:新舊兩組編號都認得。
const MODES: [(BlendMode, u32, u32); 58] = [
    (BlendMode::PassThrough, 61, u32::MAX),
    (BlendMode::Normal, 28, 0),
    (BlendMode::Multiply, 30, u32::MAX),
    (BlendMode::Screen, 31, u32::MAX),
    (BlendMode::Overlay, 23, u32::MAX),
    (BlendMode::Darken, 35, u32::MAX),
    (BlendMode::Lighten, 36, u32::MAX),
    (BlendMode::Difference, 32, u32::MAX),
    (BlendMode::LchHue, 24, u32::MAX),
    (BlendMode::LchChroma, 25, u32::MAX),
    (BlendMode::LchColor, 26, u32::MAX),
    (BlendMode::LchLightness, 27, u32::MAX),
    (BlendMode::Addition, 33, u32::MAX),
    (BlendMode::Subtract, 34, u32::MAX),
    (BlendMode::HsvHue, 37, u32::MAX),
    (BlendMode::HsvSaturation, 38, u32::MAX),
    (BlendMode::HslColor, 39, u32::MAX),
    (BlendMode::HsvValue, 40, u32::MAX),
    (BlendMode::Divide, 41, u32::MAX),
    (BlendMode::Dodge, 42, u32::MAX),
    (BlendMode::Burn, 43, u32::MAX),
    (BlendMode::HardLight, 44, u32::MAX),
    (BlendMode::SoftLight, 45, u32::MAX),
    (BlendMode::GrainExtract, 46, u32::MAX),
    (BlendMode::GrainMerge, 47, u32::MAX),
    (BlendMode::VividLight, 48, u32::MAX),
    (BlendMode::PinLight, 49, u32::MAX),
    (BlendMode::LinearLight, 50, u32::MAX),
    (BlendMode::HardMix, 51, u32::MAX),
    (BlendMode::Exclusion, 52, u32::MAX),
    (BlendMode::LinearBurn, 53, u32::MAX),
    (BlendMode::LumaDarken, 54, u32::MAX),
    (BlendMode::LumaLighten, 55, u32::MAX),
    (BlendMode::Luminance, 56, u32::MAX),
    // Dissolve 只有一個編號。
    (BlendMode::Dissolve, 1, u32::MAX),
    (BlendMode::ColorErase, 57, 22),
    (BlendMode::Erase, 58, u32::MAX),
    (BlendMode::Merge, 59, u32::MAX),
    (BlendMode::Split, 60, u32::MAX),
    (BlendMode::LegacyMultiply, 3, u32::MAX),
    (BlendMode::LegacyScreen, 4, u32::MAX),
    (BlendMode::LegacyOverlay, 5, u32::MAX),
    (BlendMode::LegacyDifference, 6, u32::MAX),
    (BlendMode::LegacyAddition, 7, u32::MAX),
    (BlendMode::LegacySubtract, 8, u32::MAX),
    (BlendMode::LegacyDarken, 9, u32::MAX),
    (BlendMode::LegacyLighten, 10, u32::MAX),
    (BlendMode::LegacyHsvHue, 11, u32::MAX),
    (BlendMode::LegacyHsvSaturation, 12, u32::MAX),
    (BlendMode::LegacyHslColor, 13, u32::MAX),
    (BlendMode::LegacyHsvValue, 14, u32::MAX),
    (BlendMode::LegacyDivide, 15, u32::MAX),
    (BlendMode::LegacyDodge, 16, u32::MAX),
    (BlendMode::LegacyBurn, 17, u32::MAX),
    (BlendMode::LegacyHardLight, 18, u32::MAX),
    (BlendMode::LegacySoftLight, 19, u32::MAX),
    (BlendMode::LegacyGrainExtract, 20, u32::MAX),
    (BlendMode::LegacyGrainMerge, 21, u32::MAX),
];

/// `GIMP_LAYER_COLOR_SPACE_RGB_PERCEPTUAL`
const COLOR_SPACE_PERCEPTUAL: i32 = 4;

const GRID_PARASITE: &str = "gimp-image-grid";
const COMMENT_PARASITE: &str = "gimp-comment";
/// 文字圖層的文字參數:GIMP 的 `gimp-text-layer`(GimpConfig 序列化,見 `gimptext.rs`),GIMP 開啟後仍是可編輯的文字圖層。
const GIMP_TEXT_PARASITE: &str = "gimp-text-layer";
/// `PROP_TEXT_LAYER_FLAGS`(`xcf-private.h`):GIMP 為文字圖層另存的旗標(1 = 不自動改名、2 = 已點陣化)。
const PROP_TEXT_LAYER_FLAGS: u32 = 26;
/// 文字框的內距(`TextParams::padding`,本專案自己的擴充):GIMP 的 `gimp-text-layer` 沒有這個欄位,另存成這個 parasite(十進位文字)。
/// GIMP 不認得它,會當一般圖層 parasite 保留;內距為 0 時不寫。
const TEXT_PADDING_PARASITE: &str = "gimp-rust-text-padding";
/// PSD 帶來的混合範圍(32 個數字);GIMP 開啟時當一般 parasite 保留。
const BLEND_IF_PARASITE: &str = "gimp-rust-blend-if";
/// PSD 帶來的挖空(值是填色不透明度)。
const KNOCKOUT_PARASITE: &str = "gimp-rust-knockout";
/// PSD 剪裁底層的填色不透明度。
const CLIP_FILL_PARASITE: &str = "gimp-rust-clip-fill";
/// 舊版本自己用的 parasite;GIMP 不認得。只讀,不再寫。
const TEXT_PARASITE: &str = "gimp-rust-text-layer";

fn text_from_parasite(data: &str) -> Option<gimp_engine::TextParams> {
    let unesc = |s: &str| {
        let mut out = String::new();
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c == '\\' {
                match it.next() {
                    Some('n') => out.push('\n'),
                    Some(o) => out.push(o),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        out
    };
    let mut t = gimp_engine::TextParams::default();
    let mut seen = false;
    for line in data.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k {
            "text" => {
                t.text = unesc(v);
                seen = true;
            }
            "font" => t.font = unesc(v),
            "size" => t.size = v.parse().ok()?,
            "color" => {
                let c: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                if let [r, g, b, a] = c[..] {
                    t.color = gimp_engine::Rgba { r, g, b, a };
                }
            }
            "antialias" => t.antialias = v == "true",
            "justify" => {
                t.justify = match v {
                    "right" => gimp_engine::TextJustify::Right,
                    "center" => gimp_engine::TextJustify::Center,
                    "fill" => gimp_engine::TextJustify::Fill,
                    _ => gimp_engine::TextJustify::Left,
                }
            }
            "line-spacing" => t.line_spacing = v.parse().ok()?,
            "letter-spacing" => t.letter_spacing = v.parse().ok()?,
            _ => {}
        }
    }
    seen.then_some(t)
}

// ───────────────────────── 寫出 ─────────────────────────

struct Out {
    b: Vec<u8>,
    /// 分塊用 RLE 壓縮(否則 zlib)。
    rle: bool,
}

impl Out {
    fn u32(&mut self, v: u32) {
        self.b.extend_from_slice(&v.to_be_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.b.extend_from_slice(&v.to_be_bytes());
    }
    fn offset(&mut self, v: u64) {
        self.b.extend_from_slice(&v.to_be_bytes());
    }
    /// `xcf_write_string`:長度(含結尾的 NUL)+ 位元組;空字串寫 0。
    fn string(&mut self, s: &str) {
        if s.is_empty() {
            self.u32(0);
        } else {
            self.u32(s.len() as u32 + 1);
            self.b.extend_from_slice(s.as_bytes());
            self.b.push(0);
        }
    }
    fn pos(&self) -> u64 {
        self.b.len() as u64
    }
    fn patch_offset(&mut self, at: u64, v: u64) {
        self.b[at as usize..at as usize + 8].copy_from_slice(&v.to_be_bytes());
    }
    /// 屬性:類型、大小、內容(`xcf_save_prop`)。
    fn prop(&mut self, kind: u32, data: &[u8]) {
        self.u32(kind);
        self.u32(data.len() as u32);
        self.b.extend_from_slice(data);
    }
    fn prop_u32(&mut self, kind: u32, v: u32) {
        self.prop(kind, &v.to_be_bytes());
    }
}

fn mode_id(mode: BlendMode) -> u32 {
    MODES.iter().find(|m| m.0 == mode).map_or(28, |m| m.1)
}

fn style_nick(s: GridStyle) -> &'static str {
    match s {
        GridStyle::Intersections => "intersections",
        GridStyle::Dots => "dots",
        GridStyle::OnOffDash => "on-off-dash",
        GridStyle::DoubleDash => "double-dash",
        GridStyle::Solid => "solid",
    }
}

/// `gimp_grid_to_parasite`:格線的設定檔文字(`gimp_config_serialize_to_parasite`)。單位不存(用預設),
/// 顏色不是預設值時才寫(GIMP 3 的 `GeglColor` 格式);間距與偏移都是像素。
fn grid_text(g: &Grid) -> String {
    let entry = |key: &str, c: [u8; 3], default: [u8; 3]| {
        if c == default {
            return String::new();
        }
        let [r, g, b] = c;
        format!("({key} (color \"R'G'B'A u8\" 4 \"\\{r:03o}\\{g:03o}\\{b:03o}\\377\" 0))\n")
    };
    let color = entry("fgcolor", g.color, [0; 3]) + &entry("bgcolor", g.bgcolor, [255; 3]);
    color + &format!(
        "(style {})\n(xspacing {})\n(yspacing {})\n(xoffset {})\n(yoffset {})\n",
        style_nick(g.style),
        g.xspacing,
        g.yspacing,
        g.xoffset,
        g.yoffset
    )
}

/// 引號字串(`\"`、`\\`、八進位與常見跳脫);回傳內容位元組與剩下的文字。
fn quoted(text: &str) -> Option<(Vec<u8>, &str)> {
    let mut rest = text[text.find('"')? + 1..].bytes();
    let (all, mut out) = (&text[text.find('"')? + 1..], Vec::new());
    let mut used = 0;
    while let Some(c) = rest.next() {
        used += 1;
        match c {
            b'"' => return Some((out, &all[used..])),
            b'\\' => {
                let c = rest.next()?;
                used += 1;
                match c {
                    b'0'..=b'7' => {
                        let mut v = u32::from(c - b'0');
                        let mut more = rest.clone();
                        for _ in 0..2 {
                            let Some(d @ b'0'..=b'7') = more.next() else { break };
                            v = v * 8 + u32::from(d - b'0');
                            rest.next();
                            used += 1;
                        }
                        out.push(v as u8);
                    }
                    b'n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'r' => out.push(b'\r'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
    None
}

/// `(fgcolor …)` / `(bgcolor …)`:8 位元 sRGB 的新格式,或舊版的 `color-rgb(a)`;其他編碼不讀(維持預設)。
fn grid_color(text: &str, key: &str) -> Option<[u8; 3]> {
    let value = &text[text.find(key)? + key.len()..];
    let value = value.trim_start();
    if let Some(old) = value.strip_prefix("(color-rgb") {
        let numbers: Vec<f64> = old.split(')').next()?.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        return (numbers.len() >= 3).then(|| std::array::from_fn(|i| (numbers[i].clamp(0.0, 1.0) * 255.0).round() as u8));
    }
    let (encoding, rest) = quoted(value.strip_prefix("(color")?)?;
    let (data, _) = quoted(rest)?;
    let eight_bit = encoding == b"R'G'B' u8" || encoding == b"R'G'B'A u8";
    (eight_bit && data.len() >= 3).then(|| [data[0], data[1], data[2]])
}

fn parse_grid(text: &str) -> Grid {
    let mut g = Grid::default();
    g.color = grid_color(text, "(fgcolor").unwrap_or(g.color);
    g.bgcolor = grid_color(text, "(bgcolor").unwrap_or(g.bgcolor);
    for line in text.lines() {
        let line = line.trim().trim_start_matches('(').trim_end_matches(')');
        let mut it = line.split_whitespace();
        let (Some(key), Some(value)) = (it.next(), it.next()) else { continue };
        let num = value.parse::<f64>().ok();
        match (key, num) {
            ("xspacing", Some(v)) => g.xspacing = v,
            ("yspacing", Some(v)) => g.yspacing = v,
            ("xoffset", Some(v)) => g.xoffset = v,
            ("yoffset", Some(v)) => g.yoffset = v,
            ("style", _) => {
                g.style = match value {
                    "intersections" => GridStyle::Intersections,
                    "dots" => GridStyle::Dots,
                    "on-off-dash" => GridStyle::OnOffDash,
                    "double-dash" => GridStyle::DoubleDash,
                    _ => GridStyle::Solid,
                }
            }
            _ => {}
        }
    }
    g
}

/// `xcf_calc_levels`
fn levels(mut size: u32) -> u32 {
    let mut n = 1;
    while size > TILE {
        size /= 2;
        n += 1;
    }
    n
}

fn zlib(data: &[u8]) -> Result<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::with_capacity(data.len() / 2 + 16), Compression::default());
    enc.write_all(data).map_err(err)?;
    enc.finish().map_err(err)
}

/// `xcf_save_tile_rle`:每個位元組平面分開;相同值的連續段寫 `長度-1, 值`(127 以上用 `127, 高, 低`),
/// 相異段寫 `256-長度, 資料`(128 以上用 `128, 高, 低`)。
fn rle(tile: &[u8], bpp: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for plane in 0..bpp {
        let data: Vec<u8> = tile.iter().skip(plane).step_by(bpp).copied().collect();
        let run_at = |i: usize| data[i..].iter().take(0x7FFF).take_while(|&&v| v == data[i]).count();
        let mut i = 0;
        while i < data.len() {
            let run = run_at(i);
            if run >= 3 {
                if run <= 127 {
                    out.push((run - 1) as u8);
                } else {
                    out.extend([127, (run >> 8) as u8, run as u8]);
                }
                out.push(data[i]);
                i += run;
                continue;
            }
            let start = i;
            while i < data.len() && i - start < 0x7FFF && run_at(i) < 3 {
                i += 1;
            }
            let len = i - start;
            if len < 128 {
                out.push((256 - len) as u8);
            } else {
                out.extend([128, (len >> 8) as u8, len as u8]);
            }
            out.extend_from_slice(&data[start..i]);
        }
    }
    out
}

/// `xcf_save_buffer` + `xcf_save_level`:階層(只有第一層真的有像素,其餘是 GIMP 一樣的空殼)。
fn write_hierarchy(o: &mut Out, w: u32, h: u32, pixels: &[u8], bpp: u32) -> Result<()> {
    o.u32(w);
    o.u32(h);
    o.u32(bpp);
    let n_levels = levels(w).max(levels(h));
    let table = o.pos();
    for _ in 0..=n_levels {
        o.offset(0);
    }
    for level in 0..n_levels {
        let here = o.pos();
        o.patch_offset(table + level as u64 * 8, here);
        if level > 0 {
            // 假的空層級:寬、高(每層減半)與一個 32 位元的 0(GIMP 為相容性保留 32 位元)。
            o.u32(w >> level);
            o.u32(h >> level);
            o.u32(0);
            continue;
        }
        o.u32(w);
        o.u32(h);
        let (cols, rows) = (w.div_ceil(TILE), h.div_ceil(TILE));
        let n_tiles = (cols * rows) as u64;
        let tile_table = o.pos();
        for _ in 0..=n_tiles {
            o.offset(0);
        }
        // 各分塊獨立壓縮,平行做完再依序寫出。
        let rle_tiles = o.rle;
        let packed: Vec<Result<Vec<u8>>> = crate::composite::pool().install(|| {
            (0..n_tiles as u32)
                .into_par_iter()
                .map(|t| {
                    let (tx, ty) = (t % cols * TILE, t / cols * TILE);
                    let (tw, th) = (TILE.min(w - tx), TILE.min(h - ty));
                    let mut tile = Vec::with_capacity((tw * th * bpp) as usize);
                    for y in ty..ty + th {
                        let s = ((y * w + tx) * bpp) as usize;
                        tile.extend_from_slice(&pixels[s..s + (tw * bpp) as usize]);
                    }
                    if rle_tiles { Ok(rle(&tile, bpp as usize)) } else { zlib(&tile) }
                })
                .collect()
        });
        for (t, packed) in packed.into_iter().enumerate() {
            let packed = packed?;
            let at = o.pos();
            o.patch_offset(tile_table + t as u64 * 8, at);
            o.b.extend_from_slice(&packed);
        }
    }
    Ok(())
}

/// 遮罩(8 位元灰階)寫成文件精度的 `Y`(`gimp_babl_mask_format`:線性,16 位元與浮點都是大端):回傳位元組與每像素大小。
/// 16 位元整數與 32 位元浮點已和 GIMP 3.2.8 雙向比對(逐值相同);其他精度依 GIMP 原始碼推得。
fn mask_bytes(data: &[u8], precision: gimp_engine::Precision) -> (Vec<u8>, u32) {
    use gimp_engine::Precision;
    match precision {
        Precision::U16 => (data.iter().flat_map(|&v| (v as u16 * 257).to_be_bytes()).collect(), 2),
        Precision::F16 => (data.iter().flat_map(|&v| crate::fcomp::f32_to_half(v as f32 / 255.0).to_be_bytes()).collect(), 2),
        Precision::F32 => (data.iter().flat_map(|&v| (v as f32 / 255.0).to_be_bytes()).collect(), 4),
        Precision::U32 => (data.iter().flat_map(|&v| (v as u32 * 0x0101_0101).to_be_bytes()).collect(), 4),
        Precision::F64 => (data.iter().flat_map(|&v| (v as f64 / 255.0).to_be_bytes()).collect(), 8),
        _ => (data.to_vec(), 1),
    }
}

/// 圖層遮罩寫成文件精度:緩衝區已是該精度的小端樣本,換成大端;半精度與 32 / 64 位元由 f32 換算。
fn deep_mask_bytes(m: &PixelBuffer, precision: gimp_engine::Precision) -> (Vec<u8>, u32) {
    use gimp_engine::Precision;
    let wide = |f: &dyn Fn(f32) -> Vec<u8>| m.data.chunks_exact(4).flat_map(|p| f(f32::from_le_bytes([p[0], p[1], p[2], p[3]]))).collect();
    match (m.format.precision, precision) {
        (Precision::U8, _) => mask_bytes(&m.data, precision),
        (Precision::U16, _) => (m.data.chunks_exact(2).flat_map(|p| [p[1], p[0]]).collect(), 2),
        (_, Precision::F16) => (wide(&|v| crate::fcomp::f32_to_half(v).to_be_bytes().to_vec()), 2),
        (_, Precision::U32) => (wide(&|v| ((v.clamp(0.0, 1.0) as f64 * u32::MAX as f64).round() as u32).to_be_bytes().to_vec()), 4),
        (_, Precision::F64) => (wide(&|v| (v as f64).to_be_bytes().to_vec()), 8),
        _ => (wide(&|v| v.to_be_bytes().to_vec()), 4),
    }
}

/// 圖層在樹裡的位置:從最上層起每一層在同層圖層裡的索引(`gimp_item_get_path`);`group` 是群組圖層。
struct Place {
    path: Vec<u32>,
    group: bool,
}

/// 依前序(群組在前、子層在後)攤平圖層樹;檔案裡的圖層就是這個順序(`gimp_image_get_layer_list`)。
fn walk<'a>(layers: &'a [gimp_engine::LayerInfo], path: &mut Vec<u32>, out: &mut Vec<(&'a gimp_engine::LayerInfo, Place)>) {
    for (i, l) in layers.iter().enumerate() {
        path.push(i as u32);
        let group = l.kind == gimp_engine::LayerKind::Group;
        out.push((l, Place { path: path.clone(), group }));
        walk(&l.children, path, out);
        path.pop();
    }
}

fn resolve_links(layers: &mut [LoadedLayer], folder: &Path) {
    for l in layers {
        if let Some(k) = &mut l.link {
            k.path = folder.join(&k.path);
        }
        if let LoadedContent::Group(children) = &mut l.content {
            resolve_links(children, folder);
        }
    }
}

fn write_layer(o: &mut Out, l: &gimp_engine::LayerInfo, rgba: &PixelBuffer, mask: Option<(Vec<u8>, u32)>, active: bool, place: &Place, perceptual: bool, gray: bool, colormap: Option<&[[u8; 3]]>, precision: gimp_engine::Precision, path_tattoo: Option<u32>, kept: &[gimp_engine::extension::ExtraBlock], canvas: Size) -> Result<Option<u64>> {
    let (w, h) = (l.size.w, l.size.h);
    let sample = sample_bytes(precision);
    let stored = 4 * sample;
    if rgba.size != l.size || rgba.data.len() != (w * h) as usize * stored {
        return Err(err("a layer's pixels do not match its size"));
    }
    o.u32(w);
    o.u32(h);
    // GIMP_RGB_IMAGE 0 / GIMP_RGBA_IMAGE 1 / GIMP_GRAY_IMAGE 2 / GIMP_GRAYA_IMAGE 3
    // 索引色:GIMP_INDEXED_IMAGE 4 / GIMP_INDEXEDA_IMAGE 5
    o.u32(match (gray, l.has_alpha) {
        _ if colormap.is_some() => 4 + l.has_alpha as u32,
        (false, false) => 0,
        (false, true) => 1,
        (true, false) => 2,
        (true, true) => 3,
    });
    o.string(&l.name);
    // `xcf_save_layer_props`
    if place.group {
        o.prop(PROP_GROUP_ITEM, &[]);
    }
    if place.path.len() > 1 {
        o.prop(PROP_ITEM_PATH, &place.path.iter().flat_map(|i| i.to_be_bytes()).collect::<Vec<u8>>());
    }
    if place.group {
        o.prop_u32(PROP_GROUP_ITEM_FLAGS, 0);
    }
    if active {
        o.prop(PROP_ACTIVE_LAYER, &[]);
    }
    // `xcf_save_layer_props`:偏移等附著的圖層(下一個寫出的)位置確定後由呼叫端回填。
    let mut floating_slot = None;
    if l.floating {
        o.prop(PROP_FLOATING_SELECTION, &[0; 8]);
        floating_slot = Some(o.pos() - 8);
    }
    o.prop_u32(PROP_OPACITY, (l.opacity.clamp(0.0, 1.0) * 255.0 + 0.5) as u32);
    o.prop(PROP_FLOAT_OPACITY, &l.opacity.clamp(0.0, 1.0).to_be_bytes());
    o.prop_u32(PROP_VISIBLE, l.visible as u32);
    o.prop_u32(PROP_LOCK_CONTENT, l.locked as u32);
    o.prop_u32(PROP_LOCK_ALPHA, l.flags.lock_alpha as u32);
    if l.flags.lock_position {
        o.prop_u32(PROP_LOCK_POSITION, 1);
    }
    if l.flags.lock_visibility {
        o.prop_u32(PROP_LOCK_VISIBILITY, 1);
    }
    if l.flags.color_tag != 0 {
        o.prop_u32(PROP_COLOR_TAG, l.flags.color_tag as u32);
    }
    o.prop_u32(PROP_APPLY_MASK, (mask.is_some() && l.mask_apply) as u32);
    o.prop_u32(PROP_EDIT_MASK, (mask.is_some() && l.mask_edit) as u32);
    o.prop_u32(PROP_SHOW_MASK, (mask.is_some() && l.mask_show) as u32);
    let mut off = Vec::new();
    off.extend_from_slice(&l.offset.x.to_be_bytes());
    off.extend_from_slice(&l.offset.y.to_be_bytes());
    o.prop(PROP_OFFSETS, &off);
    o.prop_u32(PROP_MODE, mode_id(l.blend));
    let composite = match (l.flags.clip_to_backdrop, l.flags.clip_to_layer) {
        (true, false) => Some(COMPOSITE_CLIP_TO_BACKDROP),
        (false, true) => Some(COMPOSITE_CLIP_TO_LAYER),
        (true, true) => Some(COMPOSITE_INTERSECTION),
        (false, false) => l.flags.union.then_some(COMPOSITE_UNION),
    };
    if let Some(mode) = composite {
        o.prop(PROP_COMPOSITE_MODE, &mode.to_be_bytes());
    }
    // 感知混合的文件:每個圖層的兩個空間都寫感知式;否則只寫圖層自己指定的。
    for (prop, own) in [(PROP_BLEND_SPACE, l.flags.blend_space), (PROP_COMPOSITE_SPACE, l.flags.composite_space)] {
        let space = if perceptual { Some(BlendSpace::Perceptual) } else { own };
        if let Some(space) = space {
            let value = if space == BlendSpace::Linear { COLOR_SPACE_LINEAR } else { COLOR_SPACE_PERCEPTUAL };
            o.prop(prop, &value.to_be_bytes());
        }
    }
    // 內嵌的來源 GIMP 不認得,只存點陣(另以 parasite 帶來源,見 `smart.rs`)。
    if let Some(k) = l.link.as_ref().filter(|k| !k.embedded) {
        // 寫絕對路徑(GIMP 兩種都讀)。
        let mut data = Out { b: Vec::new(), rle: false };
        data.u32(if k.modified { LINK_LAYER_MODIFIED } else { 0 });
        data.string(&k.path.to_string_lossy());
        data.u32(k.source.w);
        data.u32(k.source.h);
        o.prop(PROP_LINK_LAYER, &data.b);
        if let Some((m, interpolation)) = k.transform {
            let mut data = Out { b: Vec::new(), rle: false };
            data.u32(0); // offset x / y:矩陣已經包含位置
            data.u32(0);
            data.u32(interpolation as u32);
            for v in [m[0], m[2], m[4], m[1], m[3], m[5], m[6], m[7], m[8]] {
                data.b.extend_from_slice(&(v as f32).to_be_bytes());
            }
            o.prop(PROP_TRANSFORM, &data.b);
        }
    }
    if let (Some(v), Some(tattoo)) = (&l.vector, path_tattoo) {
        write_vector(o, v, tattoo);
    }
    if let Some(t) = &l.text {
        o.prop_u32(PROP_TEXT_LAYER_FLAGS, 0);
        let data = crate::gimptext::to_config(t);
        let mut para = Out { b: Vec::new(), rle: false };
        para.string(GIMP_TEXT_PARASITE);
        para.u32(1);
        para.u32(data.len() as u32 + 1);
        para.b.extend_from_slice(data.as_bytes());
        para.b.push(0);
        if t.padding != 0.0 {
            let pad = t.padding.to_string();
            para.string(TEXT_PADDING_PARASITE);
            para.u32(1);
            para.u32(pad.len() as u32 + 1);
            para.b.extend_from_slice(pad.as_bytes());
            para.b.push(0);
        }
        o.prop(PROP_PARASITES, &para.b);
    }
    if let Some(ranges) = &l.flags.blend_if {
        let text = ranges.as_flattened().iter().map(u8::to_string).collect::<Vec<_>>().join(" ");
        let mut para = Out { b: Vec::new(), rle: false };
        para.string(BLEND_IF_PARASITE);
        para.u32(1);
        para.u32(text.len() as u32 + 1);
        para.b.extend_from_slice(text.as_bytes());
        para.b.push(0);
        o.prop(PROP_PARASITES, &para.b);
    }
    for (name, value) in [(KNOCKOUT_PARASITE, l.flags.knockout), (CLIP_FILL_PARASITE, l.flags.clip_fill)] {
        let Some(fill) = value else { continue };
        let text = fill.to_string();
        let mut para = Out { b: Vec::new(), rle: false };
        para.string(name);
        para.u32(1);
        para.u32(text.len() as u32 + 1);
        para.b.extend_from_slice(text.as_bytes());
        para.b.push(0);
        o.prop(PROP_PARASITES, &para.b);
    }
    // 開檔時保留下來的 tattoo、item set 歸屬與 parasite。
    o.b.extend(kept_props(&format!("{LAYER_PARASITE_KEY}{}:", l.id.0), kept));
    o.prop(PROP_END, &[]);
    // 階層、遮罩、效果的偏移(版本 20 以上有效果偏移;沒有效果時只有一個結尾的 0):階層緊接在三個欄位之後。
    let slot = o.pos();
    let effects = &l.effects[..];
    o.offset(slot + (3 + effects.len() as u64) * 8);
    for _ in 0..2 + effects.len() {
        o.offset(0);
    }
    // 16 位元:XCF 版本 12 以上每個分量是大端(`xcf_write_to_be`),記憶體裡是小端,要逐分量交換。
    // 灰階文件的像素 R = G = B:只寫灰階(第 0 個分量);沒有 Alpha 色版的圖層不寫第 3 個分量。
    let comps: &[usize] = match (gray, l.has_alpha) {
        (false, true) => &[0, 1, 2, 3],
        (false, false) => &[0, 1, 2],
        (true, true) => &[0, 3],
        (true, false) => &[0],
    };
    if let Some(colormap) = colormap {
        // 像素是色表索引(影像的像素已經對回色表)。
        let data: Vec<u8> = rgba
            .data
            .chunks_exact(4)
            .flat_map(|p| {
                let index = colormap.iter().position(|c| c[..] == p[..3]).unwrap_or(0) as u8;
                [index, p[3]].into_iter().take(1 + l.has_alpha as usize)
            })
            .collect();
        write_hierarchy(o, w, h, &data, 1 + l.has_alpha as u32)?;
    }
    let data: Vec<u8> = if colormap.is_some() {
        Vec::new()
    } else if sample == 1 && comps.len() == 4 {
        rgba.data.clone()
    } else {
        rgba.data.chunks_exact(4 * sample).flat_map(|p| comps.iter().flat_map(move |&c| p[c * sample..(c + 1) * sample].iter().rev().copied())).collect()
    };
    if colormap.is_none() {
        write_hierarchy(o, w, h, &data, (comps.len() * sample) as u32)?;
    }
    // 遮罩是圖層結尾的一個通道(`xcf_save_channel`):寬、高、名稱、屬性、階層偏移、一個 0(沒有效果)、階層。
    if let Some((data, bpp)) = mask {
        let at = o.pos();
        o.patch_offset(slot + 8, at);
        write_channel(o, w, h, &format!("{} mask", l.name), &ChannelLook::default(), &data, bpp)?;
    }
    // XCF 由最上層(最後套用)的濾鏡寫起(`xcf_save_layer` 從濾鏡佇列的開頭走)。
    for (i, e) in effects.iter().rev().enumerate() {
        let at = o.pos();
        o.patch_offset(slot + (2 + i as u64) * 8, at);
        // 濾鏡遮罩是影像大小、影像座標(GIMP 以 -圖層位移 對位)。整張 0 = 沒有遮罩(`gimp_channel_is_empty`);
        // 寫成全白的話,超出影像的部分會被 GIMP 裁掉。
        let mut full = vec![0u8; (canvas.w * canvas.h) as usize];
        if let Some(m) = &e.mask {
            for (y, row) in full.chunks_exact_mut(canvas.w as usize).enumerate() {
                let my = y as i64 - l.offset.y as i64;
                if my < 0 || my >= m.size.h as i64 {
                    continue;
                }
                for (x, v) in row.iter_mut().enumerate() {
                    let mx = x as i64 - l.offset.x as i64;
                    if mx >= 0 && mx < m.size.w as i64 {
                        *v = m.data[(my * m.size.w as i64 + mx) as usize];
                    }
                }
            }
        }
        write_effect(o, e, (w, h), canvas, &mask_bytes(&full, precision))?;
    }
    Ok(floating_slot)
}

/// `gimp_drawable_filter` 的混合模式預設是 Replace。
const MODE_REPLACE: u32 = 62;
/// `FilterPropType`(`xcf-private.h`)。
const FILTER_PROP_INT: u32 = 1;
const FILTER_PROP_BOOL: u32 = 2;
const FILTER_PROP_FLOAT: u32 = 3;
const FILTER_PROP_STRING: u32 = 4;
const PROP_FILTER_REGION: u32 = 44;
const PROP_FILTER_ARGUMENT: u32 = 45;
const PROP_FILTER_CLIP: u32 = 46;
const FILTER_PROP_ENUM: u32 = 5;
const FILTER_PROP_CONFIG: u32 = 6;
const FILTER_PROP_UINT: u32 = 7;
const FILTER_PROP_COLOR: u32 = 8;

/// `xcf_save_effect`:名稱、圖示、運算名稱、運算版本、屬性、遮罩偏移、遮罩通道。運算版本寫空字串(GIMP 讀成 NULL,不比對)。
/// 名稱與參數是這個引擎的程序;`gegl:` 開頭且參數同名的 GIMP 讀得回來,其他的 GIMP 會丟掉。
fn write_effect(o: &mut Out, e: &gimp_engine::EffectInfo, (w, h): (u32, u32), canvas: Size, mask: &(Vec<u8>, u32)) -> Result<()> {
    use crate::xcf_filters::Prop;
    let (operation, version, mut props) = crate::xcf_filters::to_gimp(&e.procedure, &e.args);
    // 這些產生器自己決定輸出大小(GEGL 預設 1024×768);沒指定寬高(0)時用圖層大小。
    if matches!(operation.as_str(), "gegl:noise-solid" | "gegl:plasma" | "gegl:sinus" | "gegl:spiral" | "gegl:diffraction-patterns") {
        for (name, size) in [("width", w), ("height", h)] {
            match props.iter_mut().find(|(k, _)| k == name) {
                Some((_, v @ Prop::Int(0))) => *v = Prop::Int(size as i32),
                Some(_) => {}
                None => props.push((name.into(), Prop::Int(size as i32))),
            }
        }
    }
    // Panorama 的 0 是「跟輸入一樣」,GEGL 用預設值 -1 表示。
    props.retain(|(k, v)| !(operation == "gegl:panorama-projection" && (k == "width" || k == "height") && matches!(v, Prop::Int(0))));
    for text in ["", "", operation.as_str(), version] {
        o.string(text);
    }
    o.prop_u32(PROP_VISIBLE, e.enabled as u32);
    o.prop(PROP_FLOAT_OPACITY, &e.opacity.to_be_bytes());
    o.prop_u32(PROP_MODE, e.mode.map_or(MODE_REPLACE, mode_id));
    o.prop_u32(PROP_FILTER_CLIP, e.clip as u32);
    // `GimpFilterRegion`:0 = 選取範圍(GIMP 介面加的濾鏡沒有選取範圍時也是它)。
    o.prop_u32(PROP_FILTER_REGION, 0);
    for (name, value) in &props {
        let mut data = Out { b: Vec::new(), rle: false };
        data.string(name);
        match value {
            Prop::Bool(v) => {
                data.u32(FILTER_PROP_BOOL);
                data.u32(*v as u32);
            }
            Prop::Int(v) => {
                data.u32(FILTER_PROP_INT);
                data.u32(*v as u32);
            }
            Prop::Uint(v) => {
                data.u32(FILTER_PROP_UINT);
                data.u32(*v);
            }
            Prop::Enum(v) => {
                data.u32(FILTER_PROP_ENUM);
                data.u32(*v as u32);
            }
            Prop::Float(v) => {
                data.u32(FILTER_PROP_FLOAT);
                data.f32(*v);
            }
            Prop::String(v) => {
                data.u32(FILTER_PROP_STRING);
                data.string(v);
            }
            Prop::Config(v) => {
                data.u32(FILTER_PROP_CONFIG);
                data.string(v);
            }
            // `xcf_save_color`:babl 編碼名、位元組數、像素(機器位元組序)、描述檔長度(sRGB = 0)。
            Prop::Color(c) => {
                data.u32(FILTER_PROP_COLOR);
                data.string("R'G'B'A float");
                data.u32(16);
                for v in c {
                    data.b.extend_from_slice(&v.to_le_bytes());
                }
                data.u32(0);
            }
        }
        o.prop(PROP_FILTER_ARGUMENT, &data.b);
    }
    o.prop(PROP_END, &[]);
    let at = o.pos() + 8;
    o.offset(at);
    write_channel(o, canvas.w, canvas.h, "effect mask", &ChannelLook::default(), &mask.0, mask.1)?;
    // 通道結尾的「沒有效果」已由 `write_channel` 寫出。
    Ok(())
}

/// `xcf_load_effect`:回傳濾鏡(不含遮罩)與遮罩通道的偏移。
fn read_effect(r: &mut In) -> Result<(gimp_engine::extension::LoadedEffect, u64)> {
    use crate::xcf_filters::Prop;
    let _name = r.string()?;
    let _icon = r.string()?;
    let operation = r.string()?;
    let _version = r.string()?;
    let (mut props, mut enabled, mut opacity, mut mode, mut clip) = (Vec::new(), true, 1.0f32, None, true);
    loop {
        let (kind, size) = (r.u32()?, r.u32()? as usize);
        match kind {
            PROP_END => break,
            PROP_VISIBLE => enabled = r.u32()? != 0,
            PROP_FLOAT_OPACITY => opacity = r.f32()?.clamp(0.0, 1.0),
            PROP_FILTER_CLIP => clip = r.u32()? != 0,
            // Replace 與這裡沒有的模式都當 Replace。
            PROP_MODE => {
                let id = r.u32()?;
                mode = MODES.iter().find(|m| m.1 == id).map(|m| m.0).filter(|&m| m != BlendMode::PassThrough);
            }
            PROP_FILTER_ARGUMENT => {
                let name = r.string()?;
                let value = match r.u32()? {
                    FILTER_PROP_BOOL => Prop::Bool(r.u32()? != 0),
                    FILTER_PROP_FLOAT => Prop::Float(r.f32()?),
                    FILTER_PROP_STRING => Prop::String(r.string()?),
                    FILTER_PROP_CONFIG => Prop::Config(r.string()?),
                    FILTER_PROP_INT => Prop::Int(r.i32()?),
                    FILTER_PROP_UINT => Prop::Uint(r.u32()?),
                    FILTER_PROP_ENUM => Prop::Enum(r.i32()?),
                    FILTER_PROP_COLOR => {
                        let encoding = r.string()?;
                        let n = r.u32()? as usize;
                        let pixel = r.take(n)?.to_vec();
                        let profile = r.u32()? as usize;
                        r.take(profile)?;
                        // 讀不懂的編碼(例如 `colorize` 附帶的 HSL 顏色,參數另外有)只略過這個屬性。
                        match effect_color(&encoding, &pixel) {
                            Ok(c) => Prop::Color(c),
                            Err(_) => continue,
                        }
                    }
                    // 漸層等型態這裡讀不了。
                    _ => return Err(err("a filter argument of this type is not supported")),
                };
                props.push((name, value));
            }
            _ => {
                r.take(size)?;
            }
        }
    }
    let mask_at = r.offset()?;
    let (procedure, args) = crate::xcf_filters::from_gimp(&operation, &props);
    Ok((gimp_engine::extension::LoadedEffect { procedure, args, enabled, opacity, mode, mask: None, clip }, mask_at))
}

/// GIMP 存的顏色:常見的幾種 RGB(A) 編碼。
fn effect_color(encoding: &str, pixel: &[u8]) -> Result<[f32; 4]> {
    let unsupported = || err("a filter color in this format is not supported");
    if !encoding.starts_with('R') {
        return Err(unsupported());
    }
    let mut c = [0.0, 0.0, 0.0, 1.0];
    let n = if encoding.contains("RGBA") || encoding.contains("R'G'B'A") { 4 } else { 3 };
    for (i, v) in c.iter_mut().enumerate().take(n) {
        *v = if encoding.ends_with("float") {
            pixel.get(i * 4..i * 4 + 4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        } else if encoding.ends_with("u8") {
            pixel.get(i).map(|&b| b as f32 / 255.0)
        } else {
            None
        }
        .ok_or_else(unsupported)?;
    }
    // 線性編碼換成感知值。
    if !encoding.starts_with("R'") {
        for v in c.iter_mut().take(3) {
            *v = crate::fcomp::encode(*v);
        }
    }
    Ok(c)
}

/// 通道的疊色屬性(`xcf_save_channel_props`);圖層遮罩用預設值,只有自訂通道寫顏色與 `show_masked`。
struct ChannelLook {
    /// 開檔時保留下來、已編成屬性的資料。
    kept: Vec<u8>,
    opacity: f32,
    visible: bool,
    color_tag: u8,
    /// 自訂通道才有:(顏色 RGB, show_masked, 是編輯目標)。
    custom: Option<([u8; 3], bool, bool)>,
    /// (鎖定像素, 鎖定位置)。
    locks: (bool, bool),
}

impl Default for ChannelLook {
    fn default() -> Self {
        ChannelLook { kept: Vec::new(), opacity: 1.0, visible: true, color_tag: 0, custom: None, locks: (false, false) }
    }
}

/// 錨點類型(`GimpAnchorType`):0 = 錨點,1 = 控制柄。
const ANCHOR_POINT: u32 = 0;
const ANCHOR_CONTROL: u32 = 1;

/// 一條路徑(`xcf_save_path`):名稱、內容大小、屬性、版本 1、筆劃數、各筆劃(貝茲 = 1、封閉、2 軸、控制點數)與控制點
/// (類型 + x、y)。控制點是 handle / anchor / handle 三元組。
fn write_path(o: &mut Out, p: &gimp_engine::PathInfo, active: bool, tattoo: u32, kept: &[u8]) {
    o.string(&p.name);
    let size_at = o.pos();
    o.u32(0);
    let base = o.pos();
    if active {
        o.prop(PROP_SELECTED_PATH, &[]);
    }
    o.prop_u32(PROP_VISIBLE, p.visible as u32);
    if p.color_tag != 0 {
        o.prop_u32(PROP_COLOR_TAG, p.color_tag as u32);
    }
    o.b.extend_from_slice(kept);
    o.prop_u32(PROP_TATTOO, tattoo);
    o.prop(PROP_END, &[]);
    o.u32(1);
    o.u32(p.strokes.len() as u32);
    for s in &p.strokes {
        o.u32(1);
        o.u32(s.closed as u32);
        o.u32(2);
        o.u32(s.nodes.len() as u32 * 3);
        for n in &s.nodes {
            for (kind, at) in [(ANCHOR_CONTROL, n.handle_in), (ANCHOR_POINT, n.pos), (ANCHOR_CONTROL, n.handle_out)] {
                o.u32(kind);
                o.f32(at.0);
                o.f32(at.1);
            }
        }
    }
    let size = (o.pos() - base) as u32;
    o.b[size_at as usize..size_at as usize + 4].copy_from_slice(&size.to_be_bytes());
}

/// `xcf_save_color`:babl 格式名稱、位元組(本機順序,即小端)、ICC 長度(sRGB 是 0)。
fn write_color(o: &mut Out, c: gimp_engine::Rgba) {
    o.string("R'G'B'A float");
    o.u32(16);
    for v in [c.r, c.g, c.b, c.a] {
        o.b.extend_from_slice(&v.to_le_bytes());
    }
    o.u32(0);
}

fn write_vector(o: &mut Out, v: &gimp_engine::VectorParams, tattoo: u32) {
    use gimp_engine::{StrokeCap, StrokeJoin};
    let mut d = Out { b: Vec::new(), rle: false };
    d.u32(0); // 沒有點陣化
    d.u32(tattoo);
    d.u32(v.fill.is_some() as u32);
    d.u32(v.stroke.is_some() as u32);
    let black = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    // 樣式(0 = 純色、1 = 圖樣)、抗鋸齒、顏色、圖樣的名稱(與集合、是否內建)。
    let pattern_ref = |d: &mut Out, p: Option<&gimp_engine::pattern::Pattern>| match p {
        Some(p) => {
            d.string(&p.name);
            d.string("");
            d.u32(0);
        }
        None => d.u32(0),
    };
    d.u32(v.fill_pattern.is_some() as u32);
    d.u32(1);
    write_color(&mut d, v.fill.unwrap_or(black));
    pattern_ref(&mut d, v.fill_pattern.as_deref());
    let s = v.stroke.clone().unwrap_or(gimp_engine::VectorStroke { width: 6.0, color: black, style: Default::default() });
    d.u32(s.style.pattern.is_some() as u32);
    d.u32(1);
    write_color(&mut d, s.color);
    pattern_ref(&mut d, s.style.pattern.as_deref());
    d.f32(s.width);
    d.u32(match s.style.cap {
        StrokeCap::Butt => 0,
        StrokeCap::Round => 1,
        StrokeCap::Square => 2,
    });
    d.u32(match s.style.join {
        StrokeJoin::Miter => 0,
        StrokeJoin::Round => 1,
        StrokeJoin::Bevel => 2,
    });
    d.f32(s.style.miter_limit);
    d.u32(s.style.dashes.len() as u32);
    for &v in &s.style.dashes {
        d.f32(v);
    }
    o.prop(PROP_VECTOR_LAYER, &d.b);
}

/// `xcf_load_color`:只認 RGB / 灰階的 u8、float、double;`RGB`(線性)換成 sRGB 編碼值。ICC 描述檔略過(未對齊)。
fn read_color(r: &mut In) -> Result<Option<gimp_engine::Rgba>> {
    let encoding = r.string()?;
    if encoding.is_empty() {
        return Ok(None);
    }
    let n = r.u32()? as usize;
    let data = r.take(n)?;
    let profile = r.u32()? as usize;
    r.take(profile)?;
    let Some((model, kind)) = encoding.split_once(' ') else { return Ok(None) };
    let values: Vec<f32> = match kind {
        "u8" => data.iter().map(|&v| v as f32 / 255.0).collect(),
        "float" => data.chunks_exact(4).map(|v| f32::from_le_bytes(v.try_into().unwrap())).collect(),
        "double" => data.chunks_exact(8).map(|v| f64::from_le_bytes(v.try_into().unwrap()) as f32).collect(),
        _ => return Ok(None),
    };
    let linear = !model.contains('\'');
    let encode = |v: f32| match linear {
        true if v <= 0.003_130_8 => v * 12.92,
        true => 1.055 * v.powf(1.0 / 2.4) - 0.055,
        false => v,
    };
    Ok(match (model.replace('\'', "").as_str(), &values[..]) {
        ("RGB", &[r, g, b]) => Some(gimp_engine::Rgba { r: encode(r), g: encode(g), b: encode(b), a: 1.0 }),
        ("RGBA", &[r, g, b, a]) => Some(gimp_engine::Rgba { r: encode(r), g: encode(g), b: encode(b), a }),
        ("Y", &[y]) => Some(gimp_engine::Rgba { r: encode(y), g: encode(y), b: encode(y), a: 1.0 }),
        ("YA", &[y, a]) => Some(gimp_engine::Rgba { r: encode(y), g: encode(y), b: encode(y), a }),
        _ => None,
    })
}

/// 回傳 `None`:已點陣化(只留像素)。`path` 欄位先放路徑的 tattoo,讀完路徑後由 [`resolve_vectors`] 換成序號。
fn read_vector(r: &mut In) -> Result<Option<gimp_engine::VectorParams>> {
    use gimp_engine::{StrokeCap, StrokeJoin};
    let (rasterized, tattoo, fill, stroke) = (r.u32()? != 0, r.u32()?, r.u32()? != 0, r.u32()? != 0);
    let black = gimp_engine::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    let options = |r: &mut In| -> Result<gimp_engine::Rgba> {
        let (_style, _antialias) = (r.u32()?, r.u32()?);
        let color = read_color(r)?.unwrap_or(black);
        // 圖樣(名稱、集合、是否內建):讀檔時拿不到圖樣資料,改用純色(未對齊)。
        if !r.string()?.is_empty() {
            r.string()?;
            r.u32()?;
        }
        Ok(color)
    };
    let fill_color = options(r)?;
    let color = options(r)?;
    let width = r.f32()?;
    let cap = [StrokeCap::Butt, StrokeCap::Round, StrokeCap::Square].get(r.u32()? as usize).copied().unwrap_or(StrokeCap::Butt);
    let join = [StrokeJoin::Miter, StrokeJoin::Round, StrokeJoin::Bevel].get(r.u32()? as usize).copied().unwrap_or(StrokeJoin::Miter);
    let miter_limit = r.f32()?;
    let mut dashes = Vec::new();
    for _ in 0..r.u32()? {
        dashes.push(r.f32()?);
    }
    let style = gimp_engine::StrokeStyle { cap, join, miter_limit, dashes, dash_offset: 0.0, pattern: None };
    Ok((!rasterized).then(|| gimp_engine::VectorParams {
        path: gimp_engine::PathId(tattoo as u64),
        fill: fill.then_some(fill_color),
        fill_pattern: None,
        stroke: stroke.then_some(gimp_engine::VectorStroke { width, color, style }),
    }))
}

/// 向量圖層記的路徑 tattoo 換成路徑清單的序號 + 1(找不到 = 0,載入後就是一般圖層)。
fn resolve_vectors(layers: &mut [LoadedLayer], tattoos: &[u32]) {
    for l in layers {
        match &mut l.content {
            LoadedContent::Group(children) => resolve_vectors(children, tattoos),
            LoadedContent::Vector { params, .. } => {
                let at = tattoos.iter().position(|&t| t as u64 == params.path.0);
                params.path = gimp_engine::PathId(at.map_or(0, |i| i as u64 + 1));
            }
            _ => {}
        }
    }
}

/// 一個通道(`xcf_save_channel`):寬、高、名稱、屬性、階層偏移、一個 0(沒有效果)、階層。
fn write_channel(o: &mut Out, w: u32, h: u32, name: &str, look: &ChannelLook, data: &[u8], bpp: u32) -> Result<()> {
    o.u32(w);
    o.u32(h);
    o.string(name);
    if let Some((_, _, true)) = look.custom {
        o.prop(PROP_ACTIVE_CHANNEL, &[]);
    }
    o.prop_u32(PROP_OPACITY, (look.opacity * 255.0 + 0.5) as u32);
    o.prop(PROP_FLOAT_OPACITY, &look.opacity.to_be_bytes());
    o.prop_u32(PROP_VISIBLE, look.visible as u32);
    if look.color_tag != 0 {
        o.prop_u32(PROP_COLOR_TAG, look.color_tag as u32);
    }
    if let Some((rgb, show_masked, _)) = look.custom {
        o.prop_u32(PROP_SHOW_MASKED, show_masked as u32);
        o.prop(PROP_COLOR, &rgb);
    }
    if look.locks.0 {
        o.prop_u32(PROP_LOCK_CONTENT, 1);
    }
    if look.locks.1 {
        o.prop_u32(PROP_LOCK_POSITION, 1);
    }
    o.b.extend_from_slice(&look.kept);
    o.prop(PROP_END, &[]);
    let here = o.pos();
    o.offset(here + 16);
    o.offset(0);
    write_hierarchy(o, w, h, data, bpp)
}

impl FormatCapabilities_ {
    fn caps() -> FormatCapabilities {
        FormatCapabilities { layers: true, blend_modes: true, ..Default::default() }
    }
}
struct FormatCapabilities_;

impl FileFormat for XcfFormat {
    fn name(&self) -> &str {
        "xcf"
    }

    fn extensions(&self) -> &[&str] {
        &["xcf"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"gimp xcf ")
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities_::caps()
    }

    fn can_write(&self) -> bool {
        true
    }

    fn is_native(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, path_hint: Option<&Path>) -> Result<LoadedImage> {
        let mut bytes = Vec::new();
        source.read_to_end(&mut bytes).map_err(err)?;
        let mut image = load(&bytes)?;
        // GIMP 存的是相對於 XCF 所在資料夾的路徑。
        if let Some(folder) = path_hint.and_then(Path::parent) {
            resolve_links(&mut image.layers, folder);
        }
        Ok(image)
    }

    /// 選項 `compression`:`zlib`(預設)或 `rle`。
    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let info = input.info;
        if !(info.format.is_float() || matches!(info.format.precision, gimp_engine::Precision::U8 | gimp_engine::Precision::U16)) {
            return Err(err("this precision cannot be saved as XCF"));
        }
        let rle = matches!(options.get("compression"), Some(gimp_engine::Value::String(v)) if v == "rle");
        let mut o = Out { b: Vec::new(), rle };
        // 連結圖層要版本 25(`gimp_image_get_xcf_version`)。
        fn linked(layers: &[gimp_engine::LayerInfo]) -> bool {
            layers.iter().any(|l| l.link.is_some() || linked(&l.children))
        }
        let version = if linked(&info.layers) { VERSION.max(25) } else { VERSION };
        o.b.extend_from_slice(format!("gimp xcf v{version:03}").as_bytes());
        o.b.push(0);
        o.u32(info.size.w);
        o.u32(info.size.h);
        o.u32(if info.colormap.is_some() { 2 } else if info.format.is_gray() { 1 } else { 0 }); // GIMP_INDEXED / GIMP_GRAY / GIMP_RGB
        // GIMP_PRECISION_{U8,U16}_{LINEAR,NON_LINEAR}
        let linear = info.color_space.transfer == gimp_engine::TransferFunction::Linear;
        o.u32(match (info.format.precision, linear) {
            (gimp_engine::Precision::F16, true) => 500, // GIMP_PRECISION_HALF_LINEAR
            (gimp_engine::Precision::F16, false) => 550, // GIMP_PRECISION_HALF_NON_LINEAR
            (gimp_engine::Precision::F32, true) => 600, // GIMP_PRECISION_FLOAT_LINEAR
            (gimp_engine::Precision::F32, false) => 650, // GIMP_PRECISION_FLOAT_NON_LINEAR
            (gimp_engine::Precision::U32, true) => 300, // GIMP_PRECISION_U32_LINEAR
            (gimp_engine::Precision::U32, false) => 350, // GIMP_PRECISION_U32_NON_LINEAR
            (gimp_engine::Precision::F64, true) => 700, // GIMP_PRECISION_DOUBLE_LINEAR
            (gimp_engine::Precision::F64, false) => 750, // GIMP_PRECISION_DOUBLE_NON_LINEAR
            (gimp_engine::Precision::U16, false) => 250,
            (gimp_engine::Precision::U16, true) => 200,
            (_, false) => 150,
            (_, true) => 100,
        });

        // `xcf_save_image_props`
        o.prop(PROP_COMPRESSION, &[if o.rle { COMPRESS_RLE } else { COMPRESS_ZLIB }]);
        if let Some(colormap) = &info.colormap {
            let mut d = (colormap.len() as u32).to_be_bytes().to_vec();
            d.extend(colormap.iter().flatten());
            o.prop(PROP_COLORMAP, &d);
        }
        let guides: Vec<_> = info.guides.iter().filter(|g| g.style == gimp_engine::GuideStyle::Normal).collect();
        if !guides.is_empty() {
            let mut d = Vec::new();
            for g in guides {
                d.extend_from_slice(&g.position.to_be_bytes());
                d.push(if g.orientation == Orientation::Horizontal { 1 } else { 2 });
            }
            o.prop(PROP_GUIDES, &d);
        }
        if !info.sample_points.is_empty() {
            // 先寫新屬性(x、y、顯示模式、兩個保留的 0),再寫舊屬性(x、y),載入時看到新的就略過舊的。
            let (mut new, mut old) = (Vec::new(), Vec::new());
            for p in &info.sample_points {
                for v in [p.x as u32, p.y as u32, p.pick_mode.index(), 0, 0] {
                    new.extend_from_slice(&v.to_be_bytes());
                }
                for v in [p.x as u32, p.y as u32] {
                    old.extend_from_slice(&v.to_be_bytes());
                }
            }
            o.prop(PROP_SAMPLE_POINTS, &new);
            o.prop(PROP_OLD_SAMPLE_POINTS, &old);
        }
        let mut res = Vec::new();
        res.extend_from_slice(&(info.resolution.x as f32).to_be_bytes());
        res.extend_from_slice(&(info.resolution.y as f32).to_be_bytes());
        o.prop(PROP_RESOLUTION, &res);
        match info.unit {
            Unit::Pixel => o.prop_u32(PROP_UNIT, 0),
            Unit::Inch => o.prop_u32(PROP_UNIT, 1),
            Unit::Millimeter => o.prop_u32(PROP_UNIT, 2),
            Unit::Point => o.prop_u32(PROP_UNIT, 3),
            Unit::Pica => o.prop_u32(PROP_UNIT, 4),
            user => {
                // 其餘是使用者單位:寫完整的單位定義(版本 21 以上:因數、位數、識別名稱 / 符號 / 縮寫)。
                let (factor, digits, identifier, symbol, abbreviation) = user.user_definition().expect("a unit that is not built in");
                let mut d = Out { b: Vec::new(), rle: false };
                d.f32(factor);
                d.u32(digits);
                for s in [identifier, symbol, abbreviation] {
                    d.string(s);
                }
                o.prop(PROP_USER_UNIT, &d.b);
            }
        }
        // 格線在 parasite 清單裡:名稱、旗標(持久 = 1)、大小、資料。
        let text = grid_text(&info.grid);
        let mut para = Out { b: Vec::new(), rle: false };
        para.string(GRID_PARASITE);
        para.u32(1);
        para.u32(text.len() as u32 + 1);
        para.b.extend_from_slice(text.as_bytes());
        para.b.push(0);
        // 影像註解:含結尾的 NUL,旗標 PERSISTENT。
        if !info.comment.is_empty() {
            para.string(COMMENT_PARASITE);
            para.u32(1);
            para.u32(info.comment.len() as u32 + 1);
            para.b.extend_from_slice(info.comment.as_bytes());
            para.b.push(0);
        }
        // 描述檔 parasite(`GIMP_ICC_PROFILE_PARASITE_NAME`,旗標 PERSISTENT | UNDOABLE = 3),原樣寫回。
        if let Some(icc) = &info.icc_profile {
            para.string(ICC_PARASITE);
            para.u32(3);
            para.u32(icc.len() as u32);
            para.b.extend_from_slice(icc);
        }
        // 軟校樣設定:只寫與預設不同的(GIMP 只在 set 改變值時才附加 parasite)。
        let sim = &info.simulation;
        if let Some(p) = &sim.profile {
            para.string(SIMULATION_ICC_PARASITE);
            para.u32(3);
            para.u32(p.len() as u32);
            para.b.extend_from_slice(p);
        }
        if sim.intent != gimp_engine::RenderingIntent::default() {
            para.string(SIMULATION_INTENT_PARASITE);
            para.u32(1);
            para.u32(1);
            para.b.push(intent_byte(sim.intent));
        }
        if sim.black_point_compensation {
            para.string(SIMULATION_BPC_PARASITE);
            para.u32(1);
            para.u32(1);
            para.b.push(1);
        }
        // 開檔時保留下來的 parasite:內容是旗標(4 位元組)加資料。
        for block in input.extra {
            let (name, flags, data) = if block.key.starts_with("meta:") {
                (format!("{OWN_METADATA_PARASITE}{}", block.key), 1, &block.data[..])
            } else {
                let (Some(name), Some((flags, data))) = (block.key.strip_prefix(IMAGE_PARASITE_KEY), block.data.split_first_chunk::<4>()) else { continue };
                (name.to_owned(), u32::from_be_bytes(*flags), data)
            };
            para.string(&name);
            para.u32(flags);
            para.u32(data.len() as u32);
            para.b.extend_from_slice(data);
        }
        o.prop(PROP_PARASITES, &para.b);
        o.b.extend(kept_props(IMAGE_KEY, input.extra));
        o.prop(PROP_END, &[]);

        // 圖層偏移表:圖層 + 結尾的 0,通道結尾的 0,路徑結尾的 0(版本 18 以上有路徑表)。
        let mut flat = Vec::new();
        walk(&info.layers, &mut Vec::new(), &mut flat);
        let n = flat.len();
        let table = o.pos();
        for _ in 0..n + info.channels.len() + info.paths.len() + 3 {
            o.offset(0);
        }
        let perceptual = info.blend_space == BlendSpace::Perceptual;
        let mut floating_slot = None;
        for (i, (l, place)) in flat.iter().enumerate() {
            let at = o.pos();
            o.patch_offset(table + i as u64 * 8, at);
            if let Some(slot) = floating_slot.take() {
                o.patch_offset(slot, at);
            }
            let mut pixels = (input.read_layer)(Some(l.id))?;
            // 空的群組沒有像素:寫一個 1×1 的透明緩衝(讀回來時群組的像素不看)。
            let sized;
            let l = if place.group && l.size.w == 0 {
                let sample = sample_bytes(info.format.precision);
                pixels = PixelBuffer { size: Size { w: 1, h: 1 }, format: pixels.format, data: vec![0; 4 * sample] };
                sized = gimp_engine::LayerInfo { size: Size { w: 1, h: 1 }, ..(*l).clone() };
                &sized
            } else {
                *l
            };
            // 非線性浮點:記憶體裡是線性值,檔案裡是 sRGB 編碼值(`State::float_storage_is_encoded`)。
            if info.format.is_float() && info.color_space.transfer != gimp_engine::TransferFunction::Linear {
                crate::fcomp::map_rgb_f32(&mut pixels.data, crate::fcomp::encode_ext);
            }
            // 半精度文件在記憶體裡是 f32(已量化到半精度可表示的值),寫檔時換成 2 位元組。
            if info.format.precision == gimp_engine::Precision::F16 {
                pixels.data = pixels.data.chunks_exact(4).flat_map(|b| crate::fcomp::f32_to_half(f32::from_le_bytes([b[0], b[1], b[2], b[3]])).to_le_bytes()).collect();
            }
            // 32 位元整數與 64 位元浮點也是在寫檔時換成檔案的型別;整數截在 0..1。
            let value = |b: &[u8]| f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64;
            if info.format.precision == gimp_engine::Precision::U32 {
                pixels.data = pixels.data.chunks_exact(4).flat_map(|b| ((value(b).clamp(0.0, 1.0) * u32::MAX as f64).round() as u32).to_le_bytes()).collect();
            }
            if info.format.precision == gimp_engine::Precision::F64 {
                pixels.data = pixels.data.chunks_exact(4).flat_map(|b| value(b).to_le_bytes()).collect();
            }
            let mask = if l.has_mask { (input.read_mask)(l.id)?.map(|m| deep_mask_bytes(&m, info.format.precision)) } else { None };
            floating_slot = write_layer(&mut o, l, &pixels, mask, info.active_layer == Some(l.id), place, perceptual, info.format.is_gray(), info.colormap.as_deref(), info.format.precision, l.vector.as_ref().and_then(|v| info.paths.iter().position(|p| p.id == v.path)).map(|i| i as u32 + 1), input.extra, info.size)?;
        }
        // 自訂通道接在圖層後面(偏移表裡圖層的 0 之後)。
        for (i, c) in info.channels.iter().enumerate() {
            let at = o.pos();
            o.patch_offset(table + (n + 1 + i) as u64 * 8, at);
            let (data, bpp) = deep_mask_bytes(&(input.read_channel)(c.id)?, info.format.precision);
            let rgb = [c.color.r, c.color.g, c.color.b].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            let look = ChannelLook { kept: kept_props(&format!("{CHANNEL_KEY}{}:", c.id.0), input.extra), opacity: c.color.a.clamp(0.0, 1.0), visible: c.visible, color_tag: c.color_tag, custom: Some((rgb, c.show_masked, info.active_channel == Some(c.id))), locks: (c.lock_pixels, c.lock_position) };
            write_channel(&mut o, info.size.w, info.size.h, &c.name, &look, &data, bpp)?;
        }
        // 路徑接在通道後面(通道結尾的 0 之後)。
        for (i, p) in info.paths.iter().enumerate() {
            let at = o.pos();
            o.patch_offset(table + (n + 2 + info.channels.len() + i) as u64 * 8, at);
            write_path(&mut o, p, info.active_path == Some(p.id), i as u32 + 1, &kept_props(&format!("{PATH_KEY}{}:", p.id.0), input.extra));
        }
        sink.write_all(&o.b).map_err(err)?;
        Ok(())
    }
}

// ───────────────────────── 讀入 ─────────────────────────

struct In<'a> {
    b: &'a [u8],
    p: usize,
    /// 偏移欄位的位元組數(版本 11 以上是 8)。
    off: usize,
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.p.checked_add(n).filter(|&e| e <= self.b.len()).ok_or_else(|| err("unexpected end of file"))?;
        let s = &self.b[self.p..end];
        self.p = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }
    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn offset(&mut self) -> Result<u64> {
        if self.off == 8 {
            Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
        } else {
            Ok(self.u32()? as u64)
        }
    }
    fn seek(&mut self, to: u64) -> Result<()> {
        if to as usize > self.b.len() {
            return Err(err("offset past the end of the file"));
        }
        self.p = to as usize;
        Ok(())
    }
    fn string(&mut self) -> Result<String> {
        let n = self.u32()? as usize;
        if n == 0 {
            return Ok(String::new());
        }
        let s = self.take(n)?;
        Ok(String::from_utf8_lossy(s.strip_suffix(&[0]).unwrap_or(s)).into_owned())
    }
}

/// `GIMP_PRECISION_*`(整數的 8 與 16 位元;浮點與 32 位元整數還不支援)。回傳 `(是否線性, 是否 16 位元)`。
/// 感知(175、275)沿用非線性的做法:像素值本來就是編碼值。
/// 一個分量在檔案裡的位元組數。
fn sample_bytes(precision: gimp_engine::Precision) -> usize {
    use gimp_engine::Precision::{F16, F32, F64, U16, U32};
    match precision {
        U16 | F16 => 2,
        F32 | U32 => 4,
        F64 => 8,
        _ => 1,
    }
}

impl Header {
    fn sample(&self) -> usize {
        match self.wide {
            Some(p) => sample_bytes(p),
            None if self.deep => 2,
            None => 1,
        }
    }

    /// 以 f32 儲存的精度的一個分量(版本 12 以上是大端)。
    fn value(&self, b: &[u8]) -> f32 {
        use gimp_engine::Precision::{F16, F64, U32};
        let mut big = [0u8; 8];
        for (i, &v) in b.iter().enumerate() {
            let at = if self.version >= 12 { i } else { b.len() - 1 - i };
            big[8 - b.len() + at] = v;
        }
        let bits = u64::from_be_bytes(big);
        match self.wide {
            Some(F16) => crate::fcomp::half_to_f32(bits as u16),
            Some(F64) => f64::from_bits(bits) as f32,
            Some(U32) => (bits as u32 as f64 / u32::MAX as f64) as f32,
            _ => f32::from_bits(bits as u32),
        }
    }
}

/// 精度編號 → (線性, 16 位元整數, 以 f32 儲存的精度)。
fn precision(version: u32, p: u32) -> Result<(bool, bool, Option<gimp_engine::Precision>)> {
    use gimp_engine::Precision::{F16, F32, F64, U32};
    let linear = match (version, p) {
        (0..=3, _) => (false, false, None),
        (4, 0) => (false, false, None),
        (4, 1) => (false, true, None),
        (5 | 6, 100) | (7.., 100) => (true, false, None),
        (5 | 6, 150) | (7.., 150) => (false, false, None),
        (7.., 175) => (false, false, None),
        (5 | 6, 200) | (7.., 200) => (true, true, None),
        (5 | 6, 250) | (7.., 250) => (false, true, None),
        (7.., 275) => (false, true, None),
        (7.., 300) => (true, false, Some(U32)),
        (7.., 350 | 375) => (false, false, Some(U32)),
        (7.., 500) => (true, false, Some(F16)),
        // 浮點的非線性(550、650)與感知(575、675)都是 sRGB 編碼值,同整數的 150 / 175 的做法。
        (7.., 550 | 575) => (false, false, Some(F16)),
        (7.., 600) => (true, false, Some(F32)),
        (7.., 650 | 675) => (false, false, Some(F32)),
        (7.., 700) => (true, false, Some(F64)),
        (7.., 750 | 775) => (false, false, Some(F64)),
        _ => return Err(err(format!("unsupported precision {p}"))),
    };
    Ok(linear)
}

/// `xcf_load_tile_rle`:每個位元組平面各自的 RLE。
fn rle_tile(data: &[u8], bpp: usize, size: usize) -> Result<Vec<u8>> {
    let bad = || err("corrupt RLE tile");
    let mut out = vec![0u8; size * bpp];
    let mut p = 0usize;
    for plane in 0..bpp {
        let mut left = size;
        let mut at = plane;
        while left > 0 {
            let val = *data.get(p).ok_or_else(bad)?;
            p += 1;
            let mut length = val as usize;
            if length >= 128 {
                length = 255 - (length - 1);
                if length == 128 {
                    let hi = *data.get(p).ok_or_else(bad)? as usize;
                    let lo = *data.get(p + 1).ok_or_else(bad)? as usize;
                    length = (hi << 8) + lo;
                    p += 2;
                }
                if length > left || p + length > data.len() {
                    return Err(bad());
                }
                for _ in 0..length {
                    out[at] = data[p];
                    p += 1;
                    at += bpp;
                }
            } else {
                length += 1;
                if length == 128 {
                    let hi = *data.get(p).ok_or_else(bad)? as usize;
                    let lo = *data.get(p + 1).ok_or_else(bad)? as usize;
                    length = (hi << 8) + lo;
                    p += 2;
                }
                if length > left {
                    return Err(bad());
                }
                let v = *data.get(p).ok_or_else(bad)?;
                p += 1;
                for _ in 0..length {
                    out[at] = v;
                    at += bpp;
                }
            }
            left -= length;
        }
    }
    Ok(out)
}

struct Header {
    version: u32,
    width: u32,
    height: u32,
    base: u32,
    linear: bool,
    /// 16 位元整數(`version >= 12` 時每個分量是大端,更早的版本是主機位元組序)。
    deep: bool,
    float: bool,
    /// 以 f32 儲存的精度(`float` 成立時)。
    wide: Option<gimp_engine::Precision>,
    /// 索引色影像的色表。
    colormap: Vec<[u8; 3]>,
}

struct ImageProps {
    /// 版本 18 以前存在影像屬性裡的路徑(與它的 tattoo),以及目前路徑的位置。
    old_paths: Vec<(gimp_engine::PathInfo, u32)>,
    old_active: usize,
    comment: String,
    extra: Vec<gimp_engine::extension::ExtraBlock>,
    colormap: Vec<[u8; 3]>,
    compression: u8,
    guides: Vec<(Orientation, i32)>,
    sample_points: Vec<gimp_engine::SamplePoint>,
    resolution: Option<Resolution>,
    unit: Option<Unit>,
    grid: Option<Grid>,
    icc_profile: Option<Vec<u8>>,
    simulation: gimp_engine::Simulation,
}

fn load(bytes: &[u8]) -> Result<LoadedImage> {
    let mut r = In { b: bytes, p: 0, off: 4 };
    let tag = r.take(14)?;
    if !tag.starts_with(b"gimp xcf ") {
        return Err(err("not an XCF file"));
    }
    let version = if &tag[9..13] == b"file" {
        0
    } else if tag[9] == b'v' && tag[13] == 0 {
        std::str::from_utf8(&tag[10..13]).ok().and_then(|s| s.parse().ok()).ok_or_else(|| err("bad version tag"))?
    } else {
        return Err(err("bad version tag"));
    };
    if version > 27 {
        return Err(err(format!("version {version} is newer than this program understands")));
    }
    if version >= 11 {
        r.off = 8;
    }
    let (width, height, base) = (r.u32()?, r.u32()?, r.u32()?);
    if base > 2 {
        return Err(err("invalid image type"));
    }
    let (linear, deep, wide) = if version >= 4 { precision(version, r.u32()?)? } else { (false, false, None) };
    let float = wide.is_some();
    // 不合法的尺寸要報錯:悄悄換成 1×1 會讓之後的存檔把原檔覆寫成空畫布。
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(err(format!("invalid image size {width}x{height}")));
    }
    let mut head = Header { version, width, height, base, linear, deep, float, wide, colormap: Vec::new() };
    if base == 2 && (linear || deep || float) {
        return Err(err("only 8-bit non-linear indexed images can be opened"));
    }

    let mut props = read_image_props(&mut r, &head)?;
    head.colormap = std::mem::take(&mut props.colormap);
    let mut layer_offsets = Vec::new();
    loop {
        let o = r.offset()?;
        if o == 0 {
            break;
        }
        layer_offsets.push(o);
    }
    let mut channel_offsets = Vec::new();
    loop {
        let o = r.offset()?;
        if o == 0 {
            break;
        }
        channel_offsets.push(o);
    }
    // 版本 18 以上,通道後面還有路徑偏移表。
    let mut path_offsets = Vec::new();
    if version >= 18 {
        loop {
            let o = r.offset()?;
            if o == 0 {
                break;
            }
            path_offsets.push(o);
        }
    }
    let mut layers = Vec::new();
    for o in layer_offsets {
        r.seek(o)?;
        let (layer, path) = read_layer(&mut r, &head, props.compression, props.resolution.map_or(72.0, |res| res.y as f32))?;
        // 檔案是前序:群組一定在它的子層前面。`PROP_ITEM_PATH` 的最後一個索引是它在同層的位置,前面的是各層祖先。
        let mut list: &mut Vec<LoadedLayer> = &mut layers;
        for &i in path.split_last().map_or(&[][..], |(_, parents)| parents) {
            match list.get_mut(i as usize).map(|l| &mut l.content) {
                Some(LoadedContent::Group(children)) => list = children,
                _ => return Err(err("a layer's group is missing")),
            }
        }
        list.push(layer);
    }
    let size = Size { w: head.width, h: head.height };
    // 自訂通道;影像的選取範圍(`PROP_SELECTION`)也存成通道,這裡不載入。
    let mut channels = Vec::new();
    for o in channel_offsets {
        let (look, buf) = read_channel(&mut r, &head, o, head.width, head.height, props.compression, mask_sample(&head))?;
        if !look.is_selection {
            // 引擎依清單順序從 1 配發通道 ID(路徑同)。
            let prefix = format!("{CHANNEL_KEY}{}:", channels.len() + 1);
            props.extra.extend(look.kept.into_iter().map(|b| gimp_engine::extension::ExtraBlock { key: format!("{prefix}{}", b.key), data: b.data }));
            channels.push(gimp_engine::extension::LoadedChannel {
                name: look.name,
                mask: buf,
                color: gimp_engine::Rgba { r: look.rgb[0] as f32 / 255.0, g: look.rgb[1] as f32 / 255.0, b: look.rgb[2] as f32 / 255.0, a: look.opacity },
                visible: look.visible,
                show_masked: look.show_masked,
                color_tag: look.color_tag,
                lock_pixels: look.locks.0,
                lock_position: look.locks.1,
                active: look.active,
            });
        }
    }
    let mut paths = Vec::new();
    let mut active_path = None;
    let mut tattoos = Vec::new();
    for (path, tattoo) in std::mem::take(&mut props.old_paths) {
        if paths.len() == props.old_active {
            active_path = Some(paths.len());
        }
        tattoos.push(tattoo);
        paths.push(path);
    }
    for o in path_offsets {
        let mut kept = Vec::new();
        if let Some((path, active, tattoo)) = read_path(&mut r, o, &mut kept)? {
            let prefix = format!("{PATH_KEY}{}:", paths.len() + 1);
            props.extra.extend(kept.into_iter().map(|b| gimp_engine::extension::ExtraBlock { key: format!("{prefix}{}", b.key), data: b.data }));
            tattoos.push(tattoo);
            if active {
                active_path = Some(paths.len());
            }
            paths.push(path);
        }
    }
    resolve_vectors(&mut layers, &tattoos);
    // 全部圖層都是感知式的 8 位元非線性影像當成感知混合的文件,圖層自己的指定就不用留。16 位元、浮點與線性儲存的
    // 文件只能在線性光合成,保留各圖層的指定(合成器逐層換空間,同 GIMP)。
    let perceptual = !(head.deep || head.float || head.linear) && !layers.is_empty() && all_perceptual(&layers);
    if perceptual {
        clear_spaces(&mut layers);
    }
    // 線性精度的像素原樣保留(引擎也存線性值)。
    let float_precision = head.wide.unwrap_or(gimp_engine::Precision::F32);
    let format = match (head.base == 1, head.deep, head.float) {
        (false, _, true) => PixelFormat::new(gimp_engine::ColorModel::Rgb, float_precision, gimp_engine::AlphaMode::Straight),
        (true, _, true) => PixelFormat::new(gimp_engine::ColorModel::Gray, float_precision, gimp_engine::AlphaMode::Straight),
        (false, false, _) => PixelFormat::RGBA8,
        (true, false, _) => PixelFormat::GRAY_A8,
        (false, true, _) => PixelFormat::RGBA16,
        (true, true, _) => PixelFormat::GRAY_A16,
    };
    let colormap = (head.base == 2).then(|| std::mem::take(&mut head.colormap));
    Ok(LoadedImage {
        colormap,
        size,
        format,
        color_space: if head.linear { ColorSpace::LINEAR_SRGB } else { ColorSpace::SRGB },
        icc_profile: props.icc_profile,
        simulation: props.simulation,
        blend_space: if perceptual { BlendSpace::Perceptual } else { BlendSpace::Linear },
        layers,
        selection: None,
        channels,
        paths,
        active_path,
        sample_points: props.sample_points,
        metadata: BTreeMap::new(),
        resolution: props.resolution,
        unit: props.unit,
        guides: props.guides,
        grid: props.grid,
        comment: props.comment,
        extra: props.extra,
    })
}

/// `xcf_load_image_props`:認得的屬性取值,其餘依大小略過。
fn read_image_props(r: &mut In, head: &Header) -> Result<ImageProps> {
    let mut p = ImageProps { old_paths: Vec::new(), old_active: 0, extra: Vec::new(), comment: String::new(), colormap: vec![], compression: COMPRESS_NONE, guides: vec![], sample_points: vec![], resolution: None, unit: None, grid: None, icc_profile: None, simulation: Default::default() };
    loop {
        let (kind, size) = (r.u32()?, r.u32()? as usize);
        let end = r.p + size;
        match kind {
            PROP_END => break,
            PROP_PATHS => read_old_paths(r, &mut p)?,
            PROP_VECTORS => read_old_vectors(r, &mut p)?,
            PROP_TATTOO | PROP_ITEM_SET => {
                let data = r.take(size)?;
                p.extra.push(gimp_engine::extension::ExtraBlock { key: format!("{IMAGE_KEY}{RAW_PROP}{kind}"), data: data.to_vec() });
            }
            PROP_COMPRESSION => p.compression = r.u8()?,
            PROP_COLORMAP => {
                let n = r.u32()? as usize;
                if n > 256 {
                    return Err(err("the colormap is too large"));
                }
                p.colormap = r.take(n * 3)?.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            }
            PROP_SAMPLE_POINTS => {
                for _ in 0..size / 20 {
                    let (x, y, mode) = (r.i32()?, r.i32()?, r.u32()?);
                    r.take(8)?;
                    p.sample_points.push(gimp_engine::SamplePoint { id: gimp_engine::SamplePointId(0), x, y, pick_mode: gimp_engine::ColorPickMode::from_index(mode) });
                }
            }
            // 舊屬性只在沒有新屬性時才讀(新的先寫)。
            PROP_OLD_SAMPLE_POINTS if p.sample_points.is_empty() => {
                for _ in 0..size / 8 {
                    let (x, y) = (r.i32()?, r.i32()?);
                    p.sample_points.push(gimp_engine::SamplePoint { id: gimp_engine::SamplePointId(0), x, y, pick_mode: Default::default() });
                }
            }
            PROP_GUIDES => {
                for _ in 0..size / 5 {
                    let (pos, o) = (r.i32()?, r.u8()?);
                    // `xcf_load_image_props`:版本 15 以前畫布外的參考線不收(它們當時是壞資料)。
                    let outside = pos < 0 || pos > if o == 1 { head.height } else { head.width } as i32;
                    if head.version < 15 && outside {
                        continue;
                    }
                    match o {
                        1 => p.guides.push((Orientation::Horizontal, pos)),
                        2 => p.guides.push((Orientation::Vertical, pos)),
                        _ => {}
                    }
                }
            }
            PROP_RESOLUTION => {
                let (x, y) = (r.f32()? as f64, r.f32()? as f64);
                // `gimp_image_set_resolution` 不收範圍外的值;檔案裡的壞值就用預設。
                if (gimp_engine::model::MIN_RESOLUTION..=gimp_engine::model::MAX_RESOLUTION).contains(&x)
                    && (gimp_engine::model::MIN_RESOLUTION..=gimp_engine::model::MAX_RESOLUTION).contains(&y)
                {
                    p.resolution = Some(Resolution { x, y });
                }
            }
            PROP_UNIT => {
                p.unit = Some(match r.u32()? {
                    0 => Unit::Pixel,
                    2 => Unit::Millimeter,
                    3 => Unit::Point,
                    4 => Unit::Pica,
                    _ => Unit::Inch,
                });
            }
            PROP_USER_UNIT => {
                let factor = r.f32()?;
                let _digits = r.u32()?;
                let n = if head.version < 21 { 5 } else { 3 };
                let mut names = Vec::new();
                for _ in 0..n {
                    names.push(r.string()?);
                }
                // 認得 `unitrc` 隨附的那幾個:縮寫相同且因數吻合(`unitrc` 的因數只存六位小數);其他使用者單位退回英吋。
                p.unit = Some(
                    Unit::ALL
                        .into_iter()
                        .find(|u| {
                            u.user_definition().is_some_and(|(f, _, _, _, abbreviation)| {
                                names.get(2).is_some_and(|s| s == abbreviation) && (factor - f).abs() <= f * 1e-4
                            })
                        })
                        .unwrap_or(Unit::Inch),
                );
            }
            PROP_PARASITES => {
                while r.p < end {
                    let name = r.string()?;
                    let flags = r.u32()?;
                    let n = r.u32()? as usize;
                    let data = r.take(n)?;
                    if name == GRID_PARASITE {
                        p.grid = Some(parse_grid(&String::from_utf8_lossy(data)));
                    } else if name == COMMENT_PARASITE {
                        p.comment = String::from_utf8_lossy(data.split(|&b| b == 0).next().unwrap_or(&[])).into_owned();
                    } else if name == ICC_PARASITE {
                        p.icc_profile = Some(data.to_vec());
                    } else if name == SIMULATION_ICC_PARASITE {
                        p.simulation.profile = Some(std::sync::Arc::new(data.to_vec()));
                    } else if name == SIMULATION_INTENT_PARASITE && data.len() == 1 {
                        // `xcf_load_image_props`:不認得的值(0..=3 以外)不套用。
                        if let Some(i) = intent_from_byte(data[0]) {
                            p.simulation.intent = i;
                        }
                    } else if name == SIMULATION_BPC_PARASITE && data.len() == 1 {
                        p.simulation.black_point_compensation = data[0] != 0;
                    } else if let Some(key) = name.strip_prefix(OWN_METADATA_PARASITE) {
                        p.extra.push(gimp_engine::extension::ExtraBlock { key: key.to_owned(), data: data.to_vec() });
                    } else if ![SIMULATION_INTENT_PARASITE, SIMULATION_BPC_PARASITE].contains(&name.as_str()) {
                        let data = flags.to_be_bytes().into_iter().chain(data.iter().copied()).collect();
                        p.extra.push(gimp_engine::extension::ExtraBlock { key: format!("{IMAGE_PARASITE_KEY}{name}"), data });
                    }
                }
            }
            _ => {}
        }
        r.seek(end as u64)?;
    }
    Ok(p)
}

/// 階層與遮罩偏移之後的效果偏移(版本 20 起),以 0 結尾。
fn read_effect_offsets(r: &mut In, head: &Header) -> Result<Vec<u64>> {
    let mut offsets = Vec::new();
    if head.version >= 20 {
        loop {
            match r.offset()? {
                0 => break,
                at => offsets.push(at),
            }
        }
    }
    Ok(offsets)
}

fn read_effects(r: &mut In, head: &Header, offsets: Vec<u64>, offset: Point, (w, h): (u32, u32), compression: u8) -> Vec<gimp_engine::extension::LoadedEffect> {
    // 讀不懂的濾鏡丟掉(GIMP 對不支援的運算也是丟掉)。
    let mut effects = Vec::new();
    for at in offsets {
        let Some((mut e, mask_at)) = r.seek(at).ok().and_then(|()| read_effect(r).ok()) else { continue };
        // 遮罩讀不了就當沒有遮罩。
        e.mask = (mask_at != 0).then(|| read_effect_mask(r, head, mask_at, offset, (w, h), compression).ok()).flatten().flatten();
        effects.push(e);
    }
    // 檔案裡最上層的濾鏡在前;這裡由最先套用的排起。
    effects.reverse();
    effects
}

/// 濾鏡遮罩換成圖層座標。檔案裡是影像大小(圖層超出影像的部分是 0)。整張 0(GIMP 對沒有選取範圍的濾鏡
/// 就是這樣存)或全白都是沒有遮罩。本程式舊版存的是圖層大小,照原樣讀。
fn read_effect_mask(r: &mut In, head: &Header, at: u64, offset: Point, (w, h): (u32, u32), compression: u8) -> Result<Option<PixelBuffer>> {
    r.seek(at)?;
    let (cw, ch) = (r.u32()?, r.u32()?);
    let canvas = (cw, ch) == (head.width, head.height);
    let (cw, ch) = if canvas { (cw, ch) } else { (w, h) };
    let mut mask = read_mask(r, head, at, cw, ch, compression)?;
    if mask.data.iter().all(|&v| v == 0) || mask.data.iter().all(|&v| v == 255) {
        return Ok(None);
    }
    if canvas {
        let data = (0..h as i64)
            .flat_map(|y| (0..w as i64).map(move |x| (x + offset.x as i64, y + offset.y as i64)))
            .map(|(x, y)| if x >= 0 && y >= 0 && x < cw as i64 && y < ch as i64 { mask.data[(y * cw as i64 + x) as usize] } else { 0 })
            .collect();
        (mask.size, mask.data) = (Size { w, h }, data);
    }
    // 圖層範圍內全白(選取蓋住整個圖層)也不需要遮罩。
    Ok(Some(mask).filter(|m| m.data.iter().any(|&v| v != 255)))
}

/// `xcf_load_layer`:回傳圖層與它是否用感知混合空間。
/// 回傳圖層、是否用感知混合空間,以及 `PROP_ITEM_PATH`(最上層的圖層沒有)。群組只讀屬性,像素是子層的合成結果,不看。
fn read_layer(r: &mut In, head: &Header, compression: u8, dpi_y: f32) -> Result<(LoadedLayer, Vec<u32>)> {
    let (mut blend_if, mut knockout, mut clip_fill) = (None, None, None);
    let mut kept = Vec::new();
    let (w, h, kind) = (r.u32()?, r.u32()?, r.u32()?);
    let name = r.string()?;
    if kind > 5 || (kind > 3) != (head.base == 2) {
        return Err(err("a layer type does not match the image"));
    }
    let (mut visible, mut locked, mut opacity, mut float_opacity) = (true, false, 1.0f32, None::<f32>);
    let (mut blend, mut offset) = (BlendMode::Normal, Point { x: 0, y: 0 });
    let mut active = false;
    let (mut mask_apply, mut mask_edit, mut mask_show) = (false, false, false);
    let (mut group, mut path) = (false, Vec::new());
    let mut text = None;
    let mut link = None;
    let mut vector = None;
    let mut padding = None;
    let mut flags = gimp_engine::LayerFlags::default();
    loop {
        let (prop, size) = (r.u32()?, r.u32()? as usize);
        let end = r.p + size;
        match prop {
            PROP_END => break,
            PROP_LINK_LAYER => {
                let flags = r.u32()?;
                let path = r.string()?;
                let source = gimp_engine::Size { w: r.u32()?, h: r.u32()? };
                if !path.is_empty() {
                    link = Some(gimp_engine::LinkInfo { path: path.into(), modified: flags & LINK_LAYER_MODIFIED != 0, embedded: false, source, transform: None });
                }
            }
            PROP_TRANSFORM => {
                // 矩陣套用前圖層放在 (x, y):併進矩陣。
                let (x, y, i) = (r.i32()? as f64, r.i32()? as f64, r.u32()?);
                let mut c = [0.0f64; 9];
                for v in &mut c {
                    *v = r.f32()? as f64;
                }
                use gimp_engine::Interpolation as I;
                let interpolation = [I::None, I::Linear, I::Cubic, I::NoHalo, I::LoHalo].get(i as usize).copied().unwrap_or(I::Cubic);
                if let Some(k) = &mut link {
                    let m = [c[0], c[3], c[1], c[4], c[2], c[5], c[6], c[7], c[8]];
                    let shifted = [m[0], m[1], m[2], m[3], m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5], m[6], m[7], m[6] * x + m[7] * y + m[8]];
                    k.transform = Some((shifted, interpolation));
                }
            }
            PROP_VECTOR_LAYER => vector = read_vector(r)?,
            PROP_ACTIVE_LAYER => active = true,
            PROP_ITEM_PATH => {
                while r.p + 4 <= end {
                    path.push(r.u32()?);
                }
            }
            PROP_APPLY_MASK => mask_apply = r.u32()? != 0,
            PROP_EDIT_MASK => mask_edit = r.u32()? != 0,
            PROP_SHOW_MASK => mask_show = r.u32()? != 0,
            PROP_OPACITY => opacity = (r.u32()?.min(255)) as f32 / 255.0,
            PROP_FLOAT_OPACITY => float_opacity = Some(r.f32()?.clamp(0.0, 1.0)),
            PROP_VISIBLE => visible = r.u32()? != 0,
            PROP_LOCK_CONTENT => locked = r.u32()? != 0,
            PROP_LOCK_ALPHA => flags.lock_alpha = r.u32()? != 0,
            PROP_LOCK_POSITION => flags.lock_position = r.u32()? != 0,
            PROP_LOCK_VISIBILITY => flags.lock_visibility = r.u32()? != 0,
            PROP_COLOR_TAG => flags.color_tag = r.u32()?.min(8) as u8,
            PROP_OFFSETS => offset = Point { x: r.i32()?, y: r.i32()? },
            PROP_MODE => {
                let m = r.u32()?;
                // 0 是 Normal (legacy)、22 是 Color erase (legacy),當成對應的新模式(未對齊:前者的合成空間);其他不認得的當 Normal。
                blend = MODES.iter().find(|x| x.1 == m || x.2 == m).map_or(BlendMode::Normal, |x| x.0);
            }
            // 正值是明確指定的空間;負值是 Auto。
            PROP_BLEND_SPACE => flags.blend_space = space_of(r.i32()?),
            PROP_COMPOSITE_SPACE => flags.composite_space = space_of(r.i32()?),
            // 負值是「Auto」(絕對值是當時 Auto 對到的模式),這裡沒有旗標就是 Auto。
            PROP_COMPOSITE_MODE => {
                let mode = r.i32()?;
                flags.clip_to_backdrop = mode == COMPOSITE_CLIP_TO_BACKDROP || mode == COMPOSITE_INTERSECTION;
                flags.clip_to_layer = mode == COMPOSITE_CLIP_TO_LAYER || mode == COMPOSITE_INTERSECTION;
                flags.union = mode == COMPOSITE_UNION;
            }
            PROP_GROUP_ITEM => group = true,
            PROP_FLOATING_SELECTION => {
                r.take(size)?;
                kept.push(gimp_engine::extension::ExtraBlock { key: FLOATING_KEY.into(), data: Vec::new() });
            }
            PROP_TATTOO | PROP_ITEM_SET_ITEM => kept.push(raw_block(prop, r.take(size)?)),
            PROP_PARASITES => {
                while r.p < end {
                    let name = r.string()?;
                    let flags = r.u32()?;
                    let n = r.u32()? as usize;
                    let data = r.take(n)?;
                    let body = data.strip_suffix(&[0]).unwrap_or(data);
                    if name == GIMP_TEXT_PARASITE {
                        text = crate::gimptext::from_config(body, dpi_y);
                    } else if name == BLEND_IF_PARASITE {
                        let values: Vec<u8> = String::from_utf8_lossy(body).split_whitespace().filter_map(|v| v.parse().ok()).collect();
                        if values.len() == 32 {
                            blend_if = Some(std::array::from_fn(|i| std::array::from_fn(|j| values[i * 8 + j])));
                        }
                    } else if name == CLIP_FILL_PARASITE {
                        clip_fill = String::from_utf8_lossy(body).trim().parse().ok();
                    } else if name == KNOCKOUT_PARASITE {
                        knockout = String::from_utf8_lossy(body).trim().parse().ok();
                    } else if name == TEXT_PADDING_PARASITE {
                        padding = String::from_utf8_lossy(body).trim().parse::<f32>().ok();
                    } else if name == TEXT_PARASITE && text.is_none() {
                        text = text_from_parasite(&String::from_utf8_lossy(data.strip_suffix(&[0]).unwrap_or(data)));
                    } else if ![GIMP_TEXT_PARASITE, TEXT_PADDING_PARASITE, TEXT_PARASITE].contains(&name.as_str()) {
                        kept.push(gimp_engine::extension::ExtraBlock { key: name, data: [&flags.to_be_bytes()[..], data].concat() });
                    }
                }
            }
            _ => {}
        }
        r.seek(end as u64)?;
    }
    (flags.blend_if, flags.knockout, flags.clip_fill) = (blend_if, knockout, clip_fill);
    if let (Some(t), Some(p)) = (text.as_mut(), padding) {
        t.padding = p;
    }
    if group {
        // 群組也有遮罩(階層偏移之後的第二個偏移);範圍是檔案裡群組的矩形。
        let _hierarchy = r.offset()?;
        let mask_offset = r.offset()?;
        let effect_offsets = read_effect_offsets(r, head)?;
        let mask = if mask_offset != 0 { Some(read_layer_mask(r, head, mask_offset, w, h, compression)?) } else { None };
        let effects = read_effects(r, head, effect_offsets, offset, (w, h), compression);
        let layer = LoadedLayer {
            extra: kept,
            name,
            visible,
            locked,
            flags,
            opacity: float_opacity.unwrap_or(opacity),
            blend,
            offset,
            has_alpha: true,
            mask,
            mask_show,
            mask_edit,
            mask_apply,
            effects,
            active,
            text: None,
            link: None,
            content: LoadedContent::Group(Vec::new()),
        };
        return Ok((layer, path));
    }
    let hierarchy = r.offset()?;
    let mask_offset = r.offset()?;
    let effect_offsets = read_effect_offsets(r, head)?;
    // 圖層的像素:第一層級的分塊。
    r.seek(hierarchy)?;
    let (hw, hh, bpp) = (r.u32()?, r.u32()?, r.u32()? as usize);
    if (hw, hh) != (w, h) {
        return Err(err("a layer's hierarchy does not match its size"));
    }
    let channels = match kind {
        0 => 3,
        1 => 4,
        2 | 4 => 1,
        _ => 2,
    };
    let sample = head.sample();
    if bpp != channels * sample {
        return Err(err(format!("a layer has {bpp} bytes per pixel but its type needs {}", channels * sample)));
    }
    let out_bpp = if head.float { 16 } else if head.deep { 8 } else { 4 };
    let level = r.offset()?;
    r.seek(level)?;
    let (lw, lh) = (r.u32()?, r.u32()?);
    if (lw, lh) != (w, h) {
        return Err(err("a layer's level does not match its size"));
    }
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(err(format!("invalid layer size {w}x{h}")));
    }
    let (cols, rows) = (w.div_ceil(TILE), h.div_ceil(TILE));
    let n_tiles = (cols as usize) * (rows as usize);
    // 檔案放得下這張分塊表才配置:大小是檔案自己說的,不能直接信。
    if n_tiles.saturating_mul(r.off) > r.b.len().saturating_sub(r.p) {
        return Err(err("not enough tiles in a level"));
    }
    let mut offsets = Vec::with_capacity(n_tiles + 1);
    for _ in 0..n_tiles {
        let o = r.offset()?;
        if o == 0 {
            return Err(err("not enough tiles in a level"));
        }
        offsets.push(o);
    }
    let end_of_table = r.p;
    let _ = end_of_table;
    let max_len = (TILE * TILE) as usize * bpp * 3 / 2;
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * out_bpp]; // 至多 524288² × 8 位元組,且分塊表已證明檔案有這麼多分塊
    for t in 0..n_tiles {
        let start = offsets[t] as usize;
        // 資料長度 = 下一個偏移 − 這個偏移;最後一個沒有下一個,就用上限(允許負壓縮)。
        let next = offsets.get(t + 1).map(|&o| o as usize).unwrap_or(start + max_len);
        if next < start || start > bytes_len(r) {
            return Err(err("invalid tile data"));
        }
        let data = &r.b[start..next.min(r.b.len())];
        let (tx, ty) = ((t as u32 % cols) * TILE, (t as u32 / cols) * TILE);
        let (tw, th) = (TILE.min(w - tx) as usize, TILE.min(h - ty) as usize);
        let tile = match compression {
            COMPRESS_NONE => {
                let n = tw * th * bpp;
                data.get(..n).ok_or_else(|| err("truncated tile"))?.to_vec()
            }
            COMPRESS_RLE => rle_tile(data, bpp, tw * th)?,
            COMPRESS_ZLIB => {
                let mut out = Vec::with_capacity(tw * th * bpp);
                ZlibDecoder::new(data).take((tw * th * bpp) as u64).read_to_end(&mut out).map_err(err)?;
                if out.len() != tw * th * bpp {
                    return Err(err("a zlib tile is shorter than its size"));
                }
                out
            }
            c => return Err(err(format!("unsupported compression {c}"))),
        };
        for y in 0..th {
            for x in 0..tw {
                let s = (y * tw + x) * bpp;
                let d = (((ty as usize + y) * w as usize) + tx as usize + x) * out_bpp;
                let px = &tile[s..s + bpp];
                if head.float {
                    let v = |c: usize| head.value(&px[c * sample..(c + 1) * sample]);
                    let (c, a) = match channels {
                        3 => ([v(0), v(1), v(2)], 1.0),
                        4 => ([v(0), v(1), v(2)], v(3)),
                        1 => ([v(0); 3], 1.0),
                        _ => ([v(0); 3], v(1)),
                    };
                    // 非線性浮點:檔案裡是 sRGB 編碼值,記憶體裡存線性值。
                    let c = if head.linear { c } else { c.map(|v| { let d = crate::fcomp::decode_ext(v); if head.wide == Some(gimp_engine::Precision::F16) { crate::fcomp::quantize_half(d) } else { d } }) };
                    for (i, s) in c.into_iter().chain([a]).enumerate() {
                        rgba[d + i * 4..d + i * 4 + 4].copy_from_slice(&s.to_le_bytes());
                    }
                    continue;
                }
                if head.deep {
                    let v = |c: usize| {
                        let b = [px[c * 2], px[c * 2 + 1]];
                        if head.version >= 12 { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) }
                    };
                    let (c, a) = match channels {
                        3 => ([v(0), v(1), v(2)], 65535),
                        4 => ([v(0), v(1), v(2)], v(3)),
                        1 => ([v(0); 3], 65535),
                        _ => ([v(0); 3], v(1)),
                    };
                    for (i, s) in c.into_iter().chain([a]).enumerate() {
                        rgba[d + i * 2..d + i * 2 + 2].copy_from_slice(&s.to_le_bytes());
                    }
                    continue;
                }
                if matches!(kind, 4 | 5) {
                    let c = head.colormap.get(px[0] as usize).copied().ok_or_else(|| err("a pixel is outside the colormap"))?;
                    rgba[d..d + 3].copy_from_slice(&c);
                    rgba[d + 3] = if kind == 5 { px[1] } else { 255 };
                    continue;
                }
                let (c, a) = match bpp {
                    3 => ([px[0], px[1], px[2]], 255),
                    4 => ([px[0], px[1], px[2]], px[3]),
                    1 => ([px[0]; 3], 255),
                    _ => ([px[0]; 3], px[1]),
                };
                rgba[d..d + 3].copy_from_slice(&c);
                rgba[d + 3] = a;
            }
        }
    }
    let size = Size { w, h };
    // 讀不懂的濾鏡丟掉(GIMP 對不支援的運算也是丟掉)。
    let effects = read_effects(r, head, effect_offsets, offset, (w, h), compression);
    let mask = if mask_offset != 0 { Some(read_layer_mask(r, head, mask_offset, w, h, compression)?) } else { None };
    let layer = LoadedLayer {
        extra: kept,
        name,
        visible,
        locked,
        flags,
        opacity: float_opacity.unwrap_or(opacity),
        blend,
        offset,
        has_alpha: matches!(kind, 1 | 3),
        mask,
        mask_show,
        mask_edit,
        mask_apply,
        effects,
        active,
        text,
        link,
        content: {
            let raster = PixelBuffer { size, format: if head.float { PixelFormat::RGBA_F32 } else if head.deep { PixelFormat::RGBA16 } else { PixelFormat::RGBA8 }, data: rgba };
            match vector {
                Some(params) => LoadedContent::Vector { params, raster },
                None => LoadedContent::Raster(raster),
            }
        },
    };
    let _ = head.base;
    let _ = head.height;
    Ok((layer, path))
}

fn space_of(value: i32) -> Option<BlendSpace> {
    match value {
        COLOR_SPACE_LINEAR => Some(BlendSpace::Linear),
        COLOR_SPACE_NON_LINEAR | COLOR_SPACE_PERCEPTUAL => Some(BlendSpace::Perceptual),
        _ => None,
    }
}

/// 每個圖層(含群組裡的)的兩個空間都明確是感知式,整份文件才當成感知混合。
fn all_perceptual(layers: &[LoadedLayer]) -> bool {
    layers.iter().all(|l| {
        (l.flags.blend_space, l.flags.composite_space) == (Some(BlendSpace::Perceptual), Some(BlendSpace::Perceptual))
            && match &l.content {
                LoadedContent::Group(children) => all_perceptual(children),
                _ => true,
            }
    })
}

fn clear_spaces(layers: &mut [LoadedLayer]) {
    for l in layers {
        (l.flags.blend_space, l.flags.composite_space) = (None, None);
        if let LoadedContent::Group(children) = &mut l.content {
            clear_spaces(children);
        }
    }
}

/// `xcf_load_path`:名稱、內容大小、屬性、版本、各筆劃。認不得的版本或筆劃類型略過(`None` / 略過該筆劃)。
fn path_info(name: String, visible: bool, strokes: Vec<gimp_engine::PathStroke>) -> gimp_engine::PathInfo {
    gimp_engine::PathInfo { id: gimp_engine::PathId(0), name, visible, strokes, color_tag: 0, locks: Default::default() }
}

/// 貝茲控制點是 handle / anchor / handle 三元組。
fn bezier_stroke(points: &[(f32, f32)], closed: bool) -> gimp_engine::PathStroke {
    let nodes = points.chunks_exact(3).map(|t| gimp_engine::PathNode { handle_in: t[0], pos: t[1], handle_out: t[2] }).collect();
    gimp_engine::PathStroke { nodes, closed }
}

/// `xcf_load_old_paths` + `gimp_path_compat_new`。這種格式的路徑都是隱藏的,不存 parasite。
fn read_old_paths(r: &mut In, p: &mut ImageProps) -> Result<()> {
    let (active, count) = (r.u32()?, r.u32()?);
    p.old_active = active as usize;
    for _ in 0..count {
        let name = r.string()?;
        let _linked = r.u32()?;
        let _state = r.u8()?;
        let closed = r.u32()? != 0;
        let n = r.u32()? as usize;
        let version = r.u32()?;
        let mut tattoo = 0;
        match version {
            1 => {}
            2 => {
                r.u32()?;
            }
            3 => {
                r.u32()?;
                tattoo = r.u32()?;
            }
            _ => return Err(err("unknown path version")),
        }
        if n == 0 || n > r.b.len() / 12 {
            return Err(err("bad number of points in a path"));
        }
        // 開頭空一格放第一個控制點。型態 3 = 新筆劃開始。
        let mut coords = vec![(0.0f32, 0.0f32); n + 1];
        let mut strokes = Vec::new();
        let (mut start, mut at) = (0, 1);
        for _ in 0..n {
            let kind = r.u32()?;
            coords[at] = if version == 1 { (r.i32()? as f32, r.i32()? as f32) } else { (r.f32()?, r.f32()?) };
            if at == start + 1 {
                coords[start] = coords[at];
            }
            if kind == 3 {
                coords[start] = coords[at - 1];
                strokes.push(bezier_stroke(&coords[start..at - 1], true));
                start = at - 1;
                coords[start] = coords[at];
            }
            at += 1;
        }
        if closed {
            at -= 1;
            coords[start] = coords[at];
        }
        strokes.push(bezier_stroke(&coords[start..at], closed));
        p.old_paths.push((path_info(name, false, strokes), tattoo));
    }
    Ok(())
}

/// `xcf_load_old_vectors`。
fn read_old_vectors(r: &mut In, p: &mut ImageProps) -> Result<()> {
    if r.u32()? != 1 {
        return Err(err("unknown path version"));
    }
    let (active, count) = (r.u32()?, r.u32()?);
    p.old_active = active as usize;
    for _ in 0..count {
        let name = r.string()?;
        let (tattoo, visible, _linked) = (r.u32()?, r.u32()? != 0, r.u32()?);
        let (parasites, stroke_count) = (r.u32()?, r.u32()?);
        let prefix = format!("{PATH_KEY}{}:", p.old_paths.len() + 1);
        for _ in 0..parasites {
            let parasite = r.string()?;
            let flags = r.u32()?;
            let n = r.u32()? as usize;
            let data = [&flags.to_be_bytes()[..], r.take(n)?].concat();
            p.extra.push(gimp_engine::extension::ExtraBlock { key: format!("{prefix}{parasite}"), data });
        }
        let mut strokes = Vec::new();
        for _ in 0..stroke_count {
            let (kind, closed, axes, n) = (r.u32()?, r.u32()? != 0, r.u32()? as usize, r.u32()? as usize);
            if !(2..=6).contains(&axes) || n > r.b.len() / 12 {
                return Err(err("bad path stroke"));
            }
            let mut points = Vec::with_capacity(n);
            for _ in 0..n {
                let _anchor_type = r.u32()?;
                let mut v = [0f32; 6];
                for a in v.iter_mut().take(axes) {
                    *a = r.f32()?;
                }
                points.push((v[0], v[1]));
            }
            if kind == 1 {
                strokes.push(bezier_stroke(&points, closed));
            }
        }
        p.old_paths.push((path_info(name, visible, strokes), tattoo));
    }
    Ok(())
}

fn read_path(r: &mut In, at: u64, kept: &mut Vec<gimp_engine::extension::ExtraBlock>) -> Result<Option<(gimp_engine::PathInfo, bool, u32)>> {
    r.seek(at)?;
    let name = r.string()?;
    let len = r.u32()? as usize;
    let base = r.p;
    let (mut visible, mut active, mut tattoo, mut color_tag) = (true, false, 0, 0);
    loop {
        let (prop, size) = (r.u32()?, r.u32()? as usize);
        if prop == PROP_END {
            break;
        }
        let end = r.p + size;
        match prop {
            PROP_PARASITES => read_kept_parasites(r, end, kept)?,
            PROP_SELECTED_PATH => active = true,
            PROP_VISIBLE if size >= 4 => visible = r.u32()? != 0,
            PROP_TATTOO if size >= 4 => tattoo = r.u32()?,
            PROP_COLOR_TAG if size >= 4 => color_tag = r.u32()?.min(8) as u8,
            _ => {}
        }
        r.seek(end as u64)?;
    }
    if r.u32()? != 1 {
        return Ok(None);
    }
    let mut strokes = Vec::new();
    for _ in 0..r.u32()? {
        let (kind, closed, axes, count) = (r.u32()?, r.u32()? != 0, r.u32()? as usize, r.u32()? as usize);
        if !(2..=6).contains(&axes) {
            return Err(err("bad number of axes in a path stroke"));
        }
        let mut points = Vec::with_capacity(count);
        for _ in 0..count {
            let _anchor_type = r.u32()?;
            let mut v = [0f32; 6];
            for a in v.iter_mut().take(axes) {
                *a = r.f32()?;
            }
            points.push((v[0], v[1]));
        }
        // 只認貝茲筆劃;控制點是 handle / anchor / handle 三元組。
        if kind == 1 {
            let nodes = points.chunks_exact(3).map(|t| gimp_engine::PathNode { handle_in: t[0], pos: t[1], handle_out: t[2] }).collect();
            strokes.push(gimp_engine::PathStroke { nodes, closed });
        }
    }
    r.seek((base + len) as u64)?;
    Ok(Some((gimp_engine::PathInfo { id: gimp_engine::PathId(0), name, visible, strokes, color_tag, locks: Default::default() }, active, tattoo)))
}

/// `xcf_load_channel`(圖層遮罩):8 位元灰階的第一層級分塊 → `GRAY8`。
fn read_mask(r: &mut In, head: &Header, at: u64, w: u32, h: u32, compression: u8) -> Result<PixelBuffer> {
    read_channel(r, head, at, w, h, compression, 1).map(|(_, buf)| buf)
}

/// 圖層遮罩:保留文件精度(浮點儲存的文件回傳 f32,16 位元回傳 u16,小端)。
fn read_layer_mask(r: &mut In, head: &Header, at: u64, w: u32, h: u32, compression: u8) -> Result<PixelBuffer> {
    read_channel(r, head, at, w, h, compression, mask_sample(head)).map(|(_, buf)| buf)
}

/// 遮罩與通道保留的樣本大小(位元組):浮點儲存的文件是 f32,16 位元是 u16。
fn mask_sample(head: &Header) -> usize {
    if head.wide.is_some() { 4 } else if head.deep { 2 } else { 1 }
}

/// 讀到的通道屬性(`xcf_load_channel_props`);沒寫的用 GIMP 的預設:黑色、不透明、不可見。
struct ChannelProps {
    kept: Vec<gimp_engine::extension::ExtraBlock>,
    name: String,
    is_selection: bool,
    rgb: [u8; 3],
    opacity: f32,
    visible: bool,
    show_masked: bool,
    color_tag: u8,
    locks: (bool, bool),
    active: bool,
}

/// 同 `read_mask`,另回傳通道名稱與它是不是影像的選取範圍(`PROP_SELECTION`)。
/// `bytes` 是回傳樣本的位元組數(1、2、4)。
fn read_channel(r: &mut In, head: &Header, at: u64, w: u32, h: u32, compression: u8, bytes: usize) -> Result<(ChannelProps, PixelBuffer)> {
    r.seek(at)?;
    if (r.u32()?, r.u32()?) != (w, h) {
        return Err(err("a channel does not match its image's or layer's size"));
    }
    let name = r.string()?;
    let mut p = ChannelProps { kept: Vec::new(), name, is_selection: false, rgb: [0; 3], opacity: 1.0, visible: false, show_masked: false, color_tag: 0, locks: (false, false), active: false };
    let mut float_opacity = None;
    loop {
        let (prop, size) = (r.u32()?, r.u32()? as usize);
        if prop == PROP_END {
            break;
        }
        let end = r.p + size;
        match prop {
            PROP_SELECTION => p.is_selection = true,
            PROP_ACTIVE_CHANNEL => p.active = true,
            PROP_TATTOO | PROP_ITEM_SET_ITEM => p.kept.push(raw_block(prop, r.take(size)?)),
            PROP_PARASITES => read_kept_parasites(r, end, &mut p.kept)?,
            PROP_OPACITY if size >= 4 => p.opacity = r.u32()?.min(255) as f32 / 255.0,
            PROP_FLOAT_OPACITY if size >= 4 => float_opacity = Some(r.f32()?.clamp(0.0, 1.0)),
            PROP_VISIBLE if size >= 4 => p.visible = r.u32()? != 0,
            PROP_SHOW_MASKED if size >= 4 => p.show_masked = r.u32()? != 0,
            PROP_COLOR_TAG if size >= 4 => p.color_tag = r.u32()?.min(8) as u8,
            PROP_LOCK_CONTENT if size >= 4 => p.locks.0 = r.u32()? != 0,
            PROP_LOCK_POSITION if size >= 4 => p.locks.1 = r.u32()? != 0,
            PROP_COLOR if size >= 3 => p.rgb = [r.u8()?, r.u8()?, r.u8()?],
            _ => {}
        }
        r.seek(end as u64)?;
    }
    if let Some(f) = float_opacity {
        p.opacity = f;
    }
    let hierarchy = r.offset()?;
    r.seek(hierarchy)?;
    let (hw, hh, bpp) = (r.u32()?, r.u32()?, r.u32()? as usize);
    let sample = head.sample();
    if (hw, hh) != (w, h) || bpp != sample {
        return Err(err("a layer mask's hierarchy does not match"));
    }
    let level = r.offset()?;
    r.seek(level)?;
    if (r.u32()?, r.u32()?) != (w, h) {
        return Err(err("a layer mask's level does not match"));
    }
    let (cols, rows) = (w.div_ceil(TILE), h.div_ceil(TILE));
    let n_tiles = (cols as usize) * (rows as usize);
    if n_tiles.saturating_mul(r.off) > r.b.len().saturating_sub(r.p) {
        return Err(err("not enough tiles in a level"));
    }
    let mut offsets = Vec::with_capacity(n_tiles);
    for _ in 0..n_tiles {
        let o = r.offset()?;
        if o == 0 {
            return Err(err("not enough tiles in a level"));
        }
        offsets.push(o);
    }
    let max_len = (TILE * TILE) as usize * sample * 3 / 2;
    let mut data = vec![0u8; (w as usize) * (h as usize) * bytes];
    for t in 0..n_tiles {
        let start = offsets[t] as usize;
        let next = offsets.get(t + 1).map(|&o| o as usize).unwrap_or(start + max_len);
        if next < start || start > r.b.len() {
            return Err(err("invalid tile data"));
        }
        let src = &r.b[start..next.min(r.b.len())];
        let (tx, ty) = ((t as u32 % cols) * TILE, (t as u32 / cols) * TILE);
        let (tw, th) = (TILE.min(w - tx) as usize, TILE.min(h - ty) as usize);
        let tile = match compression {
            COMPRESS_NONE => src.get(..tw * th * sample).ok_or_else(|| err("truncated tile"))?.to_vec(),
            COMPRESS_RLE => rle_tile(src, sample, tw * th)?,
            COMPRESS_ZLIB => {
                let mut out = Vec::with_capacity(tw * th * sample);
                ZlibDecoder::new(src).take((tw * th * sample) as u64).read_to_end(&mut out).map_err(err)?;
                if out.len() != tw * th * sample {
                    return Err(err("a zlib tile is shorter than its size"));
                }
                out
            }
            c => return Err(err(format!("unsupported compression {c}"))),
        };
        for y in 0..th {
            let d = (ty as usize + y) * w as usize + tx as usize;
            for x in 0..tw {
                let p = &tile[(y * tw + x) * sample..(y * tw + x + 1) * sample];
                let be = head.version >= 12;
                let v = match (head.float, sample) {
                    (true, _) => head.value(p).clamp(0.0, 1.0),
                    (false, 2) => (if be { u16::from_be_bytes([p[0], p[1]]) } else { u16::from_le_bytes([p[0], p[1]]) }) as f32 / 65535.0,
                    _ => p[0] as f32 / 255.0,
                };
                match bytes {
                    1 => data[d + x] = (v * 255.0 + 0.5) as u8,
                    2 => data[(d + x) * 2..(d + x) * 2 + 2].copy_from_slice(&((v * 65535.0 + 0.5) as u16).to_le_bytes()),
                    _ => data[(d + x) * 4..(d + x) * 4 + 4].copy_from_slice(&v.to_le_bytes()),
                }
            }
        }
    }
    Ok((p, PixelBuffer { size: Size { w, h }, format: crate::layermask::gray_format(bytes), data }))
}

fn bytes_len(r: &In) -> usize {
    r.b.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rle_round_trips_runs_and_literals() {
        // 一個平面:3 個相同的 7、再 2 個不同的 1 2,共 5 個像素(bpp = 1)。
        // 重複:長度 3 → 位元組 2,值 7;字面:長度 2 → 255 - (2 - 1) = 254,接著 1 2。
        let data = [2u8, 7, 254, 1, 2];
        assert_eq!(rle_tile(&data, 1, 5).unwrap(), vec![7, 7, 7, 1, 2]);
        // 兩個平面交錯:平面 0 全是 9(重複 4),平面 1 全是 5。
        let data = [3u8, 9, 3, 5];
        assert_eq!(rle_tile(&data, 2, 4).unwrap(), vec![9, 5, 9, 5, 9, 5, 9, 5]);
        // 資料不夠長:壞檔,不 panic。
        assert!(rle_tile(&[2u8, 7], 1, 5).is_err());
    }

    #[test]
    fn the_grid_parasite_round_trips() {
        let g = Grid { style: GridStyle::Dots, xspacing: 12.5, yspacing: 8.0, xoffset: -3.0, yoffset: 2.0, color: [255, 34, 9], bgcolor: [1, 2, 3] };
        assert_eq!(parse_grid(&grid_text(&g)), g);
        // 沒有的欄位用預設。
        assert_eq!(parse_grid("(xspacing 20)\n"), Grid { xspacing: 20.0, ..Default::default() });
    }

    #[test]
    fn mip_levels_match_gimp() {
        assert_eq!([levels(1), levels(64), levels(65), levels(128), levels(129), levels(257), levels(4000)], [1, 1, 2, 2, 2, 3, 7]);
    }
}
