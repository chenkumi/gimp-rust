// SPDX-License-Identifier: GPL-3.0-or-later
//! PSD:實作 `FileFormat`。
//!
//! 行為照 GIMP `plug-ins/file-psd`:`psd-load.c`(圖層、群組、遮罩、合併影像)、`psd-util.c`
//! (`layer_mode_map`、`convert_psd_mode`、`gimp_to_psd_blend_mode`)、`psd-image-res-load.c`(解析度、ICC)、
//! `psd-export.c`(匯出用 RLE)。支援灰階、索引色、RGB、CMYK 的 8 / 16 位元,讀取另支援 PSB(版本 2)。
//! CMYK 開成 sRGB 的 RGB 影像(`psd_convert_cmyk_to_srgb`):有 CMYK 描述檔時用它(相對色度),沒有就用
//! 線性光的 R = (1-C)(1-K)。
//!
//! 未對齊:
//! - 寫 CMYK 只用簡式,不用軟打樣的 CMYK 描述檔(`gimp_image_get_simulation_profile`);1 / 32 位元與 Lab 只讀不寫(Lab 轉成浮點 sRGB);CMYK 轉換後維持原位元深度(GIMP 用浮點);
//! - 剪裁圖層讀成 clip-to-backdrop 並與底層包成群組(`psd-load.c` 的剪裁群組);匯出時把旗標寫成剪裁位元,
//!   群組以外的排列在 Photoshop 裡剪裁的對象可能不同;
//! - 文字與圖層樣式見 `psd_layerdata.rs`,調整圖層見 `psd_adjustments.rs`(不支援的種類略過);
//! - 向量圖層與智慧型物件只取點陣內容(`gimp-master` 的 `get_vector_layer`、`get_linked_layer` 未移植);
//! - 填色不透明度只做一部分情況(見 `docs/psd-gaps.md`);儲存的色版只有多色版模式會讀;
//! - 匯出寫路徑與剪裁路徑,圖層濾鏡烘進像素,選項 `editable-filters` 可改寫成可編輯資料(`psd_export.rs`),不寫參考線與色版;混合模式表沒列的(Grain
//!   extract / merge、Erase 類)寫成 Normal。匯出的其他缺口見 `docs/psd-support-report.md`。

use std::io::{Read, Write};
use std::path::Path;
use std::collections::HashMap;

use gimp_engine::extension::{Args, LoadedContent, LoadedImage, LoadedLayer, PixelBuffer, SaveInput};
use gimp_engine::{AlphaMode, BlendSpace, ColorModel, BlendMode, EngineError, FileFormat, FormatCapabilities, LayerInfo, LayerKind, PixelFormat, Point, Precision, Rect, Resolution, Result, Size, Value};

use crate::colormgmt::cmyk_to_srgb;
use crate::psd_adjustments;
use crate::psd_export::{LayerData, GLOBAL_KEY, LAYER_KEY};
use crate::psd_layerdata as layerdata;
use crate::psd_patterns::{self, Pattern};
use crate::psd_resources::{self, Resources};
use crate::psd_smart;
use crate::psd_vector;
use crate::raster_formats::{err, read_all, single_layer};

pub struct PsdFormat;
/// PSB(大型文件,版本 2):只負責寫出;讀取由 [`PsdFormat`] 認檔頭。
pub struct PsbFormat;

/// 單邊上限(PSD 版本 1)與這裡能配置的總像素數。
const MAX_SIDE: u32 = 30_000;
const MAX_PIXELS: u64 = 1 << 28;

/// PSB 的單邊上限。
const MAX_PSB_SIDE: u32 = 300_000;

/// PSB 裡長度是 64 位元的區塊(`psd-layer-res-load.c`)。
fn wide_key(key: &[u8]) -> bool {
    matches!(key, b"LMsk" | b"Lr16" | b"Lr32" | b"Layr" | b"Mt16" | b"Mt32" | b"Mtrn" | b"Alph" | b"FMsk" | b"lnk2" | b"FEid" | b"FXid" | b"PxSD" | b"lnkE" | b"pths")
}

/// 讀檔時取第一個相符的;寫檔時找自己的那一列。
const MODES: &[(BlendMode, &[u8; 4])] = &[
    (BlendMode::Normal, b"norm"),
    (BlendMode::Dissolve, b"diss"),
    (BlendMode::Multiply, b"mul "),
    (BlendMode::Screen, b"scrn"),
    (BlendMode::Overlay, b"over"),
    (BlendMode::Difference, b"diff"),
    (BlendMode::Addition, b"lddg"),
    (BlendMode::Subtract, b"fsub"),
    (BlendMode::Darken, b"dark"),
    (BlendMode::Lighten, b"lite"),
    (BlendMode::LchHue, b"hue "),
    (BlendMode::HsvHue, b"hue "),
    (BlendMode::LchChroma, b"sat "),
    (BlendMode::HsvSaturation, b"sat "),
    (BlendMode::LchColor, b"colr"),
    (BlendMode::HslColor, b"colr"),
    (BlendMode::LchLightness, b"lum "),
    (BlendMode::HsvValue, b"lum "),
    (BlendMode::Luminance, b"lum "),
    (BlendMode::Divide, b"fdiv"),
    (BlendMode::Dodge, b"div "),
    (BlendMode::Burn, b"idiv"),
    (BlendMode::HardLight, b"hLit"),
    (BlendMode::SoftLight, b"sLit"),
    (BlendMode::VividLight, b"vLit"),
    (BlendMode::PinLight, b"pLit"),
    (BlendMode::LinearLight, b"lLit"),
    (BlendMode::HardMix, b"hMix"),
    (BlendMode::Exclusion, b"smud"),
    (BlendMode::LinearBurn, b"lbrn"),
    (BlendMode::LumaDarken, b"dkCl"),
    (BlendMode::LumaLighten, b"lgCl"),
    (BlendMode::PassThrough, b"pass"),
    // 舊版模式只在寫檔時用到(`layer_mode_map`;讀檔取上面第一個相符的)。
    (BlendMode::LegacyMultiply, b"mul "),
    (BlendMode::LegacyScreen, b"scrn"),
    (BlendMode::LegacyDifference, b"diff"),
    (BlendMode::LegacyAddition, b"lddg"),
    (BlendMode::LegacySubtract, b"fsub"),
    (BlendMode::LegacyDarken, b"dark"),
    (BlendMode::LegacyLighten, b"lite"),
    (BlendMode::LegacyHsvHue, b"hue "),
    (BlendMode::LegacyHsvSaturation, b"sat "),
    (BlendMode::LegacyHslColor, b"colr"),
    (BlendMode::LegacyHsvValue, b"lum "),
    (BlendMode::LegacyDivide, b"fdiv"),
    (BlendMode::LegacyDodge, b"div "),
    (BlendMode::LegacyBurn, b"idiv"),
    (BlendMode::LegacyHardLight, b"hLit"),
    (BlendMode::LegacySoftLight, b"sLit"),
    (BlendMode::LegacyOverlay, b"sLit"),
];

fn mode_from(key: &[u8]) -> BlendMode {
    MODES.iter().find(|m| m.1.eq_ignore_ascii_case(key)).map_or(BlendMode::Normal, |m| m.0)
}

/// 寫得出對應模式(不會退回 Normal)。
pub(crate) fn writes_mode(mode: BlendMode) -> bool {
    MODES.iter().any(|m| m.0 == mode)
}

fn mode_key(mode: BlendMode) -> &'static [u8; 4] {
    MODES.iter().find(|m| m.0 == mode).map_or(b"norm", |m| m.1)
}

fn bad() -> EngineError {
    err("not a valid PSD file")
}

// ───────────── 讀取 ─────────────

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let s = self.data.get(self.at..self.at.saturating_add(n)).ok_or_else(bad)?;
        self.at += n;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().map_err(|_| bad())?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().map_err(|_| bad())?))
    }

    /// 前面帶 32 位元長度的區塊。
    fn block(&mut self) -> Result<Reader<'a>> {
        self.sized_block(false)
    }

    /// PSB 的部分長度是 64 位元(`wide`)。
    fn length(&mut self, wide: bool) -> Result<usize> {
        let high = if wide { self.u32()? as u64 } else { 0 };
        usize::try_from((high << 32) | self.u32()? as u64).map_err(|_| bad())
    }

    fn sized_block(&mut self, wide: bool) -> Result<Reader<'a>> {
        let n = self.length(wide)?;
        Ok(Reader { data: self.take(n)?, at: 0 })
    }

    fn left(&self) -> usize {
        self.data.len() - self.at
    }
}

fn unpackbits(src: &[u8], out: &mut Vec<u8>, len: usize) {
    let end = out.len() + len;
    let mut i = 0;
    while i < src.len() && out.len() < end {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let to = (i + n as usize + 1).min(src.len());
            out.extend_from_slice(&src[i..to]);
            i = to;
        } else if n != -128 {
            let Some(&v) = src.get(i) else { break };
            out.resize(out.len() + (1 - n as isize) as usize, v);
            i += 1;
        }
    }
    out.resize(end, 0);
}

/// 解出 `planes` 個 `w × h` 的色版(大端樣本);`r` 停在壓縮方式之後。
/// `psb`:RLE 的每列長度是 32 位元。
fn channel_data(r: &mut Reader, compression: u16, w: usize, h: usize, sample: usize, planes: usize, psb: bool) -> Result<Vec<u8>> {
    let row = w * sample;
    let len = row * h * planes;
    Ok(match compression {
        0 => {
            let mut out = r.data[r.at..].iter().take(len).copied().collect::<Vec<_>>();
            out.resize(len, 0);
            out
        }
        1 => {
            let counts: Vec<usize> = (0..h * planes).map(|_| if psb { r.length(false) } else { r.u16().map(usize::from) }).collect::<Result<_>>()?;
            let mut out = Vec::with_capacity(len);
            for n in counts {
                let src = r.take(n.min(r.left()))?;
                unpackbits(src, &mut out, row);
            }
            out
        }
        2 | 3 => {
            let mut out = Vec::new();
            let _ = flate2::read::ZlibDecoder::new(&r.data[r.at..]).take(len as u64).read_to_end(&mut out);
            out.resize(len, 0);
            if compression == 3 && sample == 4 && row > 0 {
                // `decode_32_bit_predictor`:整列逐位元組累加,再把四個位元組平面交錯回大端的樣本。
                for line in out.chunks_exact_mut(row) {
                    for i in 1..row {
                        line[i] = line[i].wrapping_add(line[i - 1]);
                    }
                    let planes = line.to_vec();
                    for (i, v) in line.iter_mut().enumerate() {
                        *v = planes[i % 4 * w + i / 4];
                    }
                }
            } else if compression == 3 && row > 0 {
                // 每一列是與左邊樣本的差。
                for line in out.chunks_exact_mut(row) {
                    if sample == 2 {
                        for i in 1..w {
                            let v = u16::from_be_bytes([line[i * 2], line[i * 2 + 1]]).wrapping_add(u16::from_be_bytes([line[i * 2 - 2], line[i * 2 - 1]]));
                            line[i * 2..i * 2 + 2].copy_from_slice(&v.to_be_bytes());
                        }
                    } else {
                        for i in 1..w {
                            line[i] = line[i].wrapping_add(line[i - 1]);
                        }
                    }
                }
            }
            out
        }
        _ => return Err(err("unsupported compression in PSD file")),
    })
}

struct Header {
    channels: usize,
    size: Size,
    deep: bool,
    /// 32 位元浮點(檔案裡是非線性的)。
    float: bool,
    /// 0 黑白(當索引色)、1 灰階、2 索引色、3 RGB、4 CMYK、7 多色版、8 雙色調(當灰階)、9 Lab。
    mode: u16,
    colormap: Option<Vec<[u8; 3]>>,
    psb: bool,
    /// 內嵌的 CMYK 描述檔。
    cmyk: Option<Vec<u8>>,
    /// 作用中圖層的紀錄索引(影像資源 1024)。
    active: Option<usize>,
}

impl Header {
    fn gray(&self) -> bool {
        matches!(self.mode, 1 | 7 | 8)
    }

    fn colors(&self) -> usize {
        match self.mode {
            3 | 9 => 3,
            4 => 4,
            _ => 1,
        }
    }

    /// CMYK 色版(檔案裡是反的:全滿 = 沒有墨)轉成三個 RGB 色版,樣本寬度不變。
    fn cmyk_to_rgb(&self, colors: &[Vec<u8>]) -> Vec<Vec<u8>> {
        let pixels = colors[0].len() / self.sample();
        let stored = |k: usize, i: usize| if self.deep { u16::from_be_bytes([colors[k][i * 2], colors[k][i * 2 + 1]]) } else { colors[k][i] as u16 * 257 };
        // 檔案存的是反值,轉回墨量。
        let ink: Vec<[u16; 4]> = (0..pixels).map(|i| std::array::from_fn(|k| u16::MAX - stored(k, i))).collect();
        let rgb = cmyk_to_srgb(&ink, self.cmyk.as_deref());
        (0..3)
            .map(|c| {
                if self.deep {
                    rgb.iter().flat_map(|p| p[c].to_be_bytes()).collect()
                } else {
                    rgb.iter().map(|p| ((p[c] as u32 + 128) / 257) as u8).collect()
                }
            })
            .collect()
    }

    fn sample(&self) -> usize {
        match (self.float, self.deep) {
            (true, _) => 4,
            (_, true) => 2,
            _ => 1,
        }
    }

    /// 讀成浮點文件:32 位元,以及 Lab(`psd-load.c` 轉成非線性浮點的 sRGB)。
    fn to_float(&self) -> bool {
        self.float || self.mode == 9
    }

    fn format(&self) -> PixelFormat {
        if self.to_float() {
            let model = if self.gray() { ColorModel::Gray } else { ColorModel::Rgb };
            return PixelFormat::new(model, Precision::F32, AlphaMode::Straight);
        }
        match (self.deep, self.gray()) {
            (false, false) => PixelFormat::RGBA8,
            (true, false) => PixelFormat::RGBA16,
            (false, true) => PixelFormat::GRAY_A8,
            (true, true) => PixelFormat::GRAY_A16,
        }
    }

    /// 浮點文件的色版組成線性 f32 RGBA(引擎裡浮點一律存線性值)。
    fn linear_rgba(&self, pixels: usize, colors: &[Vec<u8>], alpha: Option<&[u8]>) -> Vec<u8> {
        // 一個樣本:32 位元是浮點值,整數換算到 0..=1。
        let read = |plane: &[u8], i: usize| match self.sample() {
            4 => f32::from_be_bytes([plane[i * 4], plane[i * 4 + 1], plane[i * 4 + 2], plane[i * 4 + 3]]),
            2 => u16::from_be_bytes([plane[i * 2], plane[i * 2 + 1]]) as f32 / 65535.0,
            _ => plane[i] as f32 / 255.0,
        };
        let mut out = Vec::with_capacity(pixels * 16);
        for i in 0..pixels {
            let c = if self.mode == 9 {
                // Lab:L 是 0..=100,a、b 的 0..=1 對應 -128..=127。
                let [l, a, b] = std::array::from_fn(|k| read(&colors[k], i));
                gimp_engine::color::lab_to_rgb([l * 100.0, a * 255.0 - 128.0, b * 255.0 - 128.0])
            } else {
                std::array::from_fn(|k| crate::fcomp::decode_ext(read(&colors[k.min(colors.len() - 1)], i)))
            };
            let a = alpha.map_or(1.0, |p| read(p, i));
            for v in c.into_iter().chain([a]) {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out
    }

    /// 色版組成非預乘 RGBA(16 位元是小端)。
    fn rgba(&self, pixels: usize, colors: &[Vec<u8>], alpha: Option<&[u8]>) -> Vec<u8> {
        if self.to_float() {
            return self.linear_rgba(pixels, colors, alpha);
        }
        let converted = (self.mode == 4).then(|| self.cmyk_to_rgb(colors));
        let colors = converted.as_deref().unwrap_or(colors);
        let s = self.sample();
        let mut out = vec![0u8; pixels * 4 * s];
        for i in 0..pixels {
            let read = |plane: &[u8]| {
                if self.deep {
                    u16::from_be_bytes([plane[i * 2], plane[i * 2 + 1]])
                } else {
                    plane[i] as u16
                }
            };
            let a = alpha.map_or(if self.deep { u16::MAX } else { 255 }, &read);
            let c = match (&self.colormap, colors.len()) {
                (Some(map), _) => map.get(colors[0][i] as usize).map_or([0; 3], |c| c.map(u16::from)),
                (None, 1) => [read(&colors[0]); 3],
                _ => [read(&colors[0]), read(&colors[1]), read(&colors[2])],
            };
            for (k, v) in c.into_iter().chain([a]).enumerate() {
                if self.deep {
                    out[i * 8 + k * 2..i * 8 + k * 2 + 2].copy_from_slice(&v.to_le_bytes());
                } else {
                    out[i * 4 + k] = v as u8;
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy)]
struct Area {
    top: i64,
    left: i64,
    w: usize,
    h: usize,
}

fn area(r: &mut Reader, total: &mut u64) -> Result<Area> {
    let [top, left, bottom, right] = [r.u32()?, r.u32()?, r.u32()?, r.u32()?].map(|v| v as i32 as i64);
    let (w, h) = ((right - left).max(0), (bottom - top).max(0));
    if w > MAX_SIDE as i64 || h > MAX_SIDE as i64 || top.abs() > 1 << 20 || left.abs() > 1 << 20 {
        return Err(bad());
    }
    *total += (w * h) as u64;
    if *total > MAX_PIXELS {
        return Err(err("the PSD file is too large"));
    }
    Ok(Area { top, left, w: w as usize, h: h as usize })
}

struct Record {
    area: Area,
    /// (色版編號, 資料長度)
    channels: Vec<(i16, usize)>,
    mode: BlendMode,
    opacity: u8,
    visible: bool,
    /// 旗標第 0 位:透明鎖定。
    lock_alpha: bool,
    /// `lclr`,換成 `GimpColorTag`。
    color_tag: u8,
    /// `lsct` 2:收合的群組。
    collapsed: bool,
    /// 剪裁到下方第一個沒有剪裁的圖層。
    clipping: bool,
    /// (範圍, 預設值, 旗標)
    mask: Option<(Area, u8, u8)>,
    /// 遮罩的濃度(0..255)與羽化(像素)。
    soft: (u8, f64),
    /// 調整圖層的區塊(名稱, 內容)。
    adjust: Option<([u8; 4], Vec<u8>)>,
    /// 沒有向量遮罩的純色填色圖層(`SoCo`);形狀圖層的形狀在自己的 alpha 裡,不可鋪滿。
    solid: bool,
    name: String,
    /// `lsct`:1 / 2 是群組本身,3 是群組下緣的分隔。
    section: u32,
    section_mode: Option<BlendMode>,
    /// `TySh` 與 `lfx2` 區塊的原始資料。
    type_tool: Option<Vec<u8>>,
    styles: Option<Vec<u8>>,
    /// `lmgm`:圖層遮色片隱藏效果(樣式不依遮罩後的形狀算)。
    mask_hides_effects: bool,
    /// 向量遮罩與形狀圖層的區塊。
    vector: psd_vector::Blocks,
    /// `lrFX`(舊式樣式),沒有 `lfx2` 時才用。
    legacy_styles: Option<Vec<u8>>,
    /// 智慧型物件的 `SoLd`。
    placed: Option<Vec<u8>>,
    /// 畫板群組的 `artb` 資料。
    artboard: Option<Vec<u8>>,
    /// `iOpa`(填色不透明度)與 `knko`(挖空)。
    fill: u8,
    knockout: bool,
    /// `clbl`:剪裁上來的圖層是否和這個底層整組混合(預設是)。
    clip_as_group: bool,
    blend_if: Option<gimp_engine::BlendIf>,
}

fn record(r: &mut Reader, total: &mut u64, psb: bool) -> Result<Record> {
    let rect = area(r, total)?;
    let n = r.u16()?;
    if n > 64 {
        return Err(bad());
    }
    let channels = (0..n).map(|_| Ok((r.u16()? as i16, r.length(psb)?))).collect::<Result<Vec<_>>>()?;
    if r.take(4)? != b"8BIM" {
        return Err(bad());
    }
    let mode = mode_from(r.take(4)?);
    let opacity = r.u8()?;
    let clipping = r.u8()? != 0;
    let flags = r.u8()?;
    r.u8()?;
    let mut extra = r.block()?;
    let mut m = extra.block()?;
    let mask = if m.left() >= 18 {
        let rect = area(&mut m, total)?;
        let default = m.u8()?;
        Some((rect, default, m.u8()?))
    } else {
        None
    };
    let soft = match mask {
        Some((_, _, flags)) if flags & 16 != 0 => mask_parameters(&mut m, flags, channels.iter().any(|c| c.0 == -3))?,
        _ => (255, 0.0),
    };
    // 混合範圍:灰階的本圖層、下方各 4 位元組,接著每個色版同樣一對;全部不限制時不記。
    let mut ranges = extra.block()?;
    let mut blend_if: gimp_engine::BlendIf = [[0, 0, 255, 255, 0, 0, 255, 255]; 4];
    for group in &mut blend_if {
        if ranges.left() < 8 {
            break;
        }
        group.copy_from_slice(ranges.take(8)?);
    }
    let blend_if = (blend_if != [[0, 0, 255, 255, 0, 0, 255, 255]; 4]).then_some(blend_if);
    let len = extra.u8()? as usize;
    let mut name = String::from_utf8_lossy(extra.take(len)?).into_owned();
    extra.take((4 - (len + 1) % 4) % 4)?;
    let (mut section, mut section_mode) = (0, None);
    let (mut type_tool, mut styles, mut solid) = (None, None, false);
    let (mut vector, mut legacy_styles) = (psd_vector::Blocks::default(), None);
    let mut mask_hides_effects = false;
    let mut placed = None;
    let mut artboard = None;
    let (mut color_tag, mut collapsed) = (0, false);
    let mut adjust: Option<([u8; 4], Vec<u8>)> = None;
    let (mut fill, mut knockout, mut clip_as_group) = (255, false, true);
    while extra.left() >= 12 {
        if !matches!(extra.take(4)?, b"8BIM" | b"8B64") {
            break;
        }
        let key = extra.take(4)?;
        let mut body = extra.sized_block(psb && wide_key(key))?;
        match key {
            b"TySh" => type_tool = Some(body.data.to_vec()),
            // `lfxs` 是群組的樣式、`lmfx` 是同一種樣式有多個時(清單)的版本,內容格式同 `lfx2`;`lmfx` 最完整,優先。
            b"lmfx" => styles = Some(body.data.to_vec()),
            b"lfx2" | b"lfxs" if styles.is_none() => styles = Some(body.data.to_vec()),
            b"artb" | b"artd" | b"abdd" => artboard = Some(body.data.to_vec()),
            // 新版亮度 / 對比:`brit` 只是相容用的舊值,不套。其他調整圖層也帶 `CgEd`(預設集名稱),和它們無關。
            b"CgEd" if adjust.as_ref().is_some_and(|a| &a.0 == b"brit") => {
                if body.data.windows(14).any(|w| w == b"useLegacybool\x01") {
                    // 舊版模式的數值在 `CgEd` 裡,這時 `brit` 是歸零的。
                    let value = |key: &[u8; 8]| body.data.windows(12).find(|w| w[..8] == key[..]).map(|w| [w[10], w[11]]);
                    if let (Some(b), Some(c), Some((_, data))) = (value(b"Brghlong"), value(b"Cntrlong"), adjust.as_mut()) {
                        *data = [b, c, [0, 127], [0, 0]].concat();
                    }
                } else if let (Some(d), Some((_, data))) = (layerdata::versioned(body.data), adjust.as_mut()) {
                    // 新版:亮度、對比之後加一個標記字組(見 `psd_adjustments`)。
                    let value = |key: &str| (d.get(key).and_then(layerdata::Data::num).unwrap_or(0.0) as i16).to_be_bytes();
                    *data = [value("Brgh"), value("Cntr"), [0, 127], [0, 0], [0, 1]].concat();
                } else {
                    adjust = None;
                }
            }
            b"lclr" if body.left() >= 2 => color_tag = color_tag_from(body.u16()?),
            b"lmgm" => mask_hides_effects = body.u8()? != 0,
            b"SoLd" => placed = Some(body.data.to_vec()),
            b"SoCo" => {
                solid = true;
                vector.solid = Some(body.data.to_vec());
            }
            k if psd_adjustments::KEYS.iter().any(|a| a[..] == *k) => adjust = Some((k.try_into().map_err(|_| bad())?, body.data.to_vec())),
            b"vmsk" | b"vsms" => vector.mask = Some(body.data.to_vec()),
            b"vscg" => vector.content = Some(body.data.to_vec()),
            b"vstk" => vector.stroke = Some(body.data.to_vec()),
            b"lrFX" => legacy_styles = Some(body.data.to_vec()),
            b"iOpa" => fill = body.u8()?,
            b"knko" => knockout = body.u8()? != 0,
            b"clbl" => clip_as_group = body.u8()? != 0,
            b"luni" => {
                let n = body.u32()? as usize;
                let units: Vec<u16> = (0..n.min(body.left() / 2)).map(|_| body.u16()).collect::<Result<_>>()?;
                name = String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned();
            }
            b"lsct" | b"lsdk" => {
                section = body.u32()?;
                collapsed = section == 2;
                if body.left() >= 8 {
                    body.take(4)?;
                    section_mode = Some(mode_from(body.take(4)?));
                }
            }
            _ => {}
        }
        // 區塊長度是奇數時有一個補位。
        if body.data.len() % 2 == 1 && extra.left() > 0 {
            extra.take(1)?;
        }
    }
    Ok(Record { area: rect, channels, mode, opacity, visible: flags & 2 == 0, lock_alpha: flags & 1 != 0, color_tag, collapsed, clipping, mask, soft, adjust, solid: solid && vector.mask.is_none(), vector, legacy_styles, artboard, name, section, section_mode, type_tool, styles, mask_hides_effects, placed, fill, knockout, clip_as_group, blend_if })
}

/// 一層的像素與遮罩組成 `LoadedLayer`(群組的內容之後換掉)。
fn layer(header: &Header, r: &mut Reader, rec: &Record) -> Result<LoadedLayer> {
    let Area { w, h, .. } = rec.area;
    let s = header.sample();
    let mut colors: Vec<Vec<u8>> = vec![vec![0; w * h * s]; header.colors()];
    let (mut alpha, mut mask) = (None, None);
    for &(id, len) in &rec.channels {
        let mut data = Reader { data: r.take(len.min(r.left()))?, at: 0 };
        if data.left() < 2 {
            continue;
        }
        let compression = data.u16()?;
        let (cw, ch) = match (id, rec.mask) {
            (-2, Some((m, _, _))) => (m.w, m.h),
            (-3, _) => continue,
            _ => (w, h),
        };
        let plane = channel_data(&mut data, compression, cw, ch, s, 1, header.psb)?;
        match id {
            -2 => mask = Some(plane),
            -1 => alpha = Some(plane),
            i if i >= 0 && (i as usize) < colors.len() => colors[i as usize] = plane,
            _ => {}
        }
    }
    let has_alpha = alpha.is_some();
    let mut rgba = header.rgba(w * h, &colors, alpha.as_deref());
    // 遮罩鋪成圖層大小:範圍外是預設值。群組紀錄的矩形是空的,遮罩和畫布同大(`psd-load.c` 的群組 `l_w`、`l_h`)。
    // 純色填色圖層的點陣只有遮罩大小;遮罩有羽化時鋪滿畫布,才有地方向外淡出。
    let canvas = Area { top: 0, left: 0, w: header.size.w as usize, h: header.size.h as usize };
    let spread = rec.solid && rec.mask.is_some_and(|m| m.2 & 8 == 0) && rec.soft.1 > 0.0 && w > 0 && h > 0;
    if spread {
        rgba = rgba[..rgba.len() / (w * h)].repeat(canvas.w * canvas.h);
    }
    // 會換成濾鏡的調整圖層只需要它的遮罩(鋪成畫布大小來檢查);像素不會用到。
    let adjusting = rec.adjust.as_ref().is_some_and(|(key, data)| psd_adjustments::filter(key, data).is_some());
    if adjusting {
        rgba = vec![0; canvas.w * canvas.h * 4 * header.sample()];
    }
    let target = match rec.section {
        1 | 2 => canvas,
        _ if spread || adjusting => canvas,
        _ => rec.area,
    };
    let Area { w, h, .. } = target;
    let size = Size { w: if rec.section == 0 { w } else { rec.area.w } as u32, h: if rec.section == 0 { h } else { rec.area.h } as u32 };
    let mut out = single_layer(size, rgba, has_alpha, None, None).layers.remove(0);
    if let LoadedContent::Raster(b) = &mut out.content {
        b.format = header.format();
    }
    if let (Some((m, default, flags)), Some(plane)) = (rec.mask, mask) {
        let relative = flags & 1 != 0;
        let (dx, dy) = if relative { (m.left, m.top) } else { (m.left - target.left, m.top - target.top) };
        let mut data = vec![default; w * h];
        for y in 0..m.h as i64 {
            for x in 0..m.w as i64 {
                let (tx, ty) = (x + dx, y + dy);
                if tx >= 0 && ty >= 0 && tx < w as i64 && ty < h as i64 {
                    let at = (y as usize * m.w + x as usize) * s;
                    data[ty as usize * w + tx as usize] = if s == 4 { (f32::from_be_bytes([plane[at], plane[at + 1], plane[at + 2], plane[at + 3]]).clamp(0.0, 1.0) * 255.0 + 0.5) as u8 } else { plane[at] };
                }
            }
        }
        soften_mask(&mut data, w, h, rec.soft);
        out.mask = Some(PixelBuffer { size: Size { w: w as u32, h: h as u32 }, format: PixelFormat::GRAY8, data });
        out.mask_apply = flags & 2 == 0;
    }
    out.name = rec.name.clone();
    out.visible = rec.visible;
    out.opacity = rec.opacity as f32 / 255.0;
    out.blend = rec.section_mode.unwrap_or(rec.mode);
    out.flags.blend_if = rec.blend_if;
    out.flags.lock_alpha = rec.lock_alpha;
    out.flags.color_tag = rec.color_tag;
    if rec.collapsed {
        out.extra.push(gimp_engine::extension::ExtraBlock { key: COLLAPSED.into(), data: Vec::new() });
    }
    out.flags.knockout = rec.knockout.then_some(rec.fill);
    out.flags.clip_to_backdrop = rec.clipping;
    out.flags.union = !rec.clipping;
    perceptual(&mut out);
    out.offset = Point { x: target.left as i32, y: target.top as i32 };
    Ok(out)
}

/// 遮罩參數(`flags` 第 4 位):有真實使用者遮罩(-3 色版)時先跳過它的欄位。由向量遮罩產生的點陣(第 3 位)用向量的
/// 那組參數。`gimp-master` 直接跳過這些參數。
fn mask_parameters(m: &mut Reader, flags: u8, real: bool) -> Result<(u8, f64)> {
    if real && m.left() >= 18 {
        m.take(18)?;
    }
    let present = m.u8()?;
    let mut values = [(255u8, 0.0f64); 2];
    for (i, v) in values.iter_mut().enumerate() {
        if present & (1 << (2 * i)) != 0 {
            v.0 = m.u8()?;
        }
        if present & (2 << (2 * i)) != 0 {
            v.1 = f64::from_be_bytes(m.take(8)?.try_into().map_err(|_| bad())?);
        }
    }
    Ok(values[usize::from(flags & 8 != 0)])
}

/// 先羽化、再套濃度(濃度越低,遮住的地方越透出來)。羽化的像素值當高斯模糊的 σ,圖層邊界夾住(和 Photoshop 合成圖一致)。
fn soften_mask(data: &mut [u8], w: usize, h: usize, (density, feather): (u8, f64)) {
    if feather > 0.0 && w > 0 && h > 0 {
        crate::nbhd::blur_gray(data, w, h, feather.min(1000.0) as f32);
    }
    if density < 255 {
        for v in data {
            *v = 255 - ((255 - *v as u32) * density as u32 / 255) as u8;
        }
    }
}

/// 文字與圖層樣式;有畫到圖層外的樣式時,點陣與遮罩四周補透明邊界。
fn layer_data(out: &mut LoadedLayer, rec: &Record, dpi: f32, global_angle: f64) {
    out.effects = rec.styles.as_deref().and_then(layerdata::parse_effects).map_or_else(Vec::new, |d| layerdata::effects(&d, global_angle));
    if rec.styles.is_none() && let Some(block) = &rec.legacy_styles {
        out.effects = layerdata::legacy_effects(block, global_angle, mode_from);
    }
    out.flags.mask_before_effects = rec.mask.is_some() && !out.effects.is_empty() && !rec.mask_hides_effects;
    let LoadedContent::Raster(buf) = &mut out.content else { return };
    if rec.area.w == 0 || rec.area.h == 0 {
        return;
    }
    out.text = rec.type_tool.as_deref().and_then(layerdata::parse_type_tool).and_then(|d| layerdata::text_params(&d, dpi));
    let m = layerdata::margin(&out.effects);
    let (w, h) = (buf.size.w, buf.size.h);
    if pad_raster(out, m, rec.mask.map_or(255, |(_, default, _)| default)) {
        frame_gradients(&mut out.effects, Rect::new(m as i32, m as i32, w, h));
    }
}

/// 點陣圖層(和它的遮罩)四周補 `m` 像素的透明邊界,位置跟著往左上移;沒有補就回傳 `false`。
fn pad_raster(out: &mut LoadedLayer, m: u32, mask_fill: u8) -> bool {
    let LoadedContent::Raster(buf) = &mut out.content else { return false };
    let (w, h) = (buf.size.w as usize, buf.size.h as usize);
    let (nw, nh) = (w + 2 * m as usize, h + 2 * m as usize);
    if m == 0 || w == 0 || h == 0 || nw as u64 * nh as u64 > MAX_PIXELS {
        return false;
    }
    let pad = |buf: &mut PixelBuffer, fill: u8| {
        let bpp = buf.data.len() / (w * h);
        let mut data = vec![fill; nw * nh * bpp];
        for (y, row) in buf.data.chunks_exact(w * bpp).enumerate() {
            let at = ((y + m as usize) * nw + m as usize) * bpp;
            data[at..at + row.len()].copy_from_slice(row);
        }
        buf.data = data;
        buf.size = Size { w: nw as u32, h: nh as u32 };
    };
    pad(buf, 0);
    if let Some(mask) = &mut out.mask {
        pad(mask, mask_fill);
    }
    out.has_alpha = true;
    out.offset = Point { x: out.offset.x - m as i32, y: out.offset.y - m as i32 };
    if let Some(text) = &mut out.text {
        text.padding += m as f32;
    }
    true
}

/// 群組的範圍是後代的聯集,引擎的濾鏡不會畫到範圍外:群組有畫到外面的樣式時,幫裡面的點陣圖層補邊。
/// 補出來的像素是透明的,遮罩填什麼都不影響畫面。
fn pad_group(layers: &mut [LoadedLayer], m: u32) {
    for l in layers {
        if let LoadedContent::Group(children) = &mut l.content {
            pad_group(children, m);
            continue;
        }
        if pad_raster(l, m, 0) {
            for e in l.effects.iter_mut().filter(|e| e.args.contains_key("colors")) {
                for key in ["frame-x", "frame-y"] {
                    if let Some(Value::Float(v)) = e.args.get_mut(key) {
                        *v += m as f64;
                    }
                }
            }
        }
    }
}

/// 漸層覆蓋以圖層內容的框定位;點陣四周補邊或換了座標系時,把框記到參數裡。
fn frame_gradients(effects: &mut [gimp_engine::extension::LoadedEffect], frame: Rect) {
    for e in effects.iter_mut().filter(|e| e.args.contains_key("colors")) {
        for (key, v) in [("frame-x", frame.x as f64), ("frame-y", frame.y as f64), ("frame-width", frame.w as f64), ("frame-height", frame.h as f64)] {
            e.args.insert(key.into(), Value::Float(v));
        }
    }
}

/// PSD 圖層一律在感知(非線性)空間混合與合成(`psd_to_gimp_blend_mode`)。
fn perceptual(layer: &mut LoadedLayer) {
    (layer.flags.blend_space, layer.flags.composite_space) = (Some(BlendSpace::Perceptual), Some(BlendSpace::Perceptual));
}

/// 智慧型物件:濾鏡放到效果堆疊最前面,內嵌檔案連同擺放方式交給引擎(`smart.rs`)。
fn smart_object(out: &mut LoadedLayer, rec: &Record, smart: &SmartData) {
    let Some(mut placed) = rec.placed.as_deref().and_then(|b| psd_smart::placed(b, &smart.white)) else { return };
    let Some((name, file)) = smart.files.get(&placed.id) else { return };
    // 樣式畫到濾鏡結果外面,距離相加。
    placed.pending.margin += layerdata::margin(&out.effects);
    out.effects.splice(0..0, placed.filters);
    out.extra.push(crate::smart::place_block(name, &placed.pending, file));
}

/// 只在讀檔期間用的標記:這個剪裁底層不和剪裁圖層整組混合。
const CLIP_INDEPENDENT: &str = "psd-clip-independent";

/// 沒有任何像素也沒有濾鏡的點陣圖層。
fn is_empty(l: &LoadedLayer) -> bool {
    l.effects.is_empty() && matches!(&l.content, LoadedContent::Raster(p) if p.size.w == 0 || p.size.h == 0)
}

/// 圖層(群組的話含子孫)有沒有像素。
fn has_pixels(l: &LoadedLayer) -> bool {
    match &l.content {
        LoadedContent::Raster(p) => p.size.w > 0 && p.size.h > 0,
        LoadedContent::Group(children) => children.iter().any(has_pixels),
        _ => true,
    }
}

/// Photoshop 的剪裁圖層只畫在底層上:把它們(由上到下排在底層之前)和底層包進一個群組,裡面的剪裁圖層是
/// clip-to-backdrop(`psd-load.c` 的 `add_clipping_group`)。整個群組剛好就是一串剪裁時不再包一層
/// (`check_duplicate_clipping_group`)。
fn clipping_groups(layers: Vec<LoadedLayer>, in_group: bool) -> Vec<LoadedLayer> {
    let total = layers.len();
    let (mut out, mut run) = (Vec::with_capacity(total), Vec::new());
    for mut l in layers {
        let independent = l.extra.iter().any(|b| b.key == CLIP_INDEPENDENT);
        l.extra.retain(|b| b.key != CLIP_INDEPENDENT);
        if l.flags.clip_to_backdrop {
            run.push(l);
            continue;
        }
        if run.is_empty() {
            out.push(l);
        } else if in_group && run.len() + 1 == total {
            out.append(&mut run);
            out.push(l);
        } else {
            let mut group = single_layer(Size { w: 0, h: 0 }, vec![], true, None, None).layers.remove(0);
            group.name = "Group added by GIMP".into();
            perceptual(&mut group);
            group.flags.union = true;
            // Photoshop 先在底層上疊剪裁圖層,整組再用底層的混合模式與不透明度混到下方;底層藏起來時整組都不見。
            if independent {
                run.push(l);
                group.content = LoadedContent::Group(std::mem::take(&mut run));
                out.push(group);
                continue;
            }
            // 剪裁上去的圖層全是空的:沒有東西要剪裁,穿透的底層照舊穿透,不因包一層而隔離。只含調整圖層的
            // 底層例外:Photoshop 的合成圖裡這些調整沒有作用,照下面隔離。
            if l.blend == BlendMode::PassThrough && run.iter().all(is_empty) && has_pixels(&l) {
                group.blend = BlendMode::PassThrough;
            } else {
                group.blend = std::mem::replace(&mut l.blend, BlendMode::Normal);
                group.opacity = std::mem::replace(&mut l.opacity, 1.0);
                group.visible = std::mem::replace(&mut l.visible, true);
                if group.blend == BlendMode::PassThrough {
                    group.blend = BlendMode::Normal;
                }
            }
            // 底層的圖層樣式畫在剪裁圖層之上:移到整組上(調整濾鏡留在原處)。
            let (styles, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut l.effects).into_iter().partition(|e| !ADJUSTMENTS.contains(&e.procedure.as_str()));
            l.effects = kept;
            group.effects = styles;
            run.push(l);
            let margin = layerdata::margin(&group.effects);
            pad_group(&mut run, margin);
            group.content = LoadedContent::Group(std::mem::take(&mut run));
            out.push(group);
        }
    }
    // 下面沒有底層的剪裁圖層照一般圖層。
    for mut l in run {
        (l.flags.clip_to_backdrop, l.flags.union) = (false, true);
        out.push(l);
    }
    out
}

/// 調整圖層在引擎裡是沒有子圖層的穿透群組加一個濾鏡(`State::project_range` 直接套在累加結果上),結構和原檔一樣。
fn adjustment_layer(adjustment: &LoadedLayer, procedure: &str, args: Args, rec: &Record, canvas: Size) -> LoadedLayer {
    let mut group = single_layer(Size { w: 0, h: 0 }, vec![], true, None, None).layers.remove(0);
    group.name = adjustment.name.clone();
    group.flags.union = true;
    group.blend = BlendMode::PassThrough;
    group.visible = adjustment.visible;
    group.opacity = adjustment.opacity;
    perceptual(&mut group);
    group.content = LoadedContent::Group(Vec::new());
    let outside = rec.mask.map_or(255, |(_, default, _)| default);
    group.effects = vec![gimp_engine::extension::LoadedEffect {
        procedure: procedure.to_owned(),
        args,
        enabled: true,
        opacity: 1.0,
        mode: None,
        mask: crop_mask(adjustment, Rect::new(0, 0, canvas.w, canvas.h), outside),
        clip: true,
    }];
    group
}

/// 調整作用在同一層裡它下面的所有圖層:把它們收進一個群組,調整是群組的非破壞性濾鏡(連續的調整疊在同一個群組)。
/// 剪裁的調整只掛在下面那一個圖層上。調整的不透明度、混合模式與遮罩就是濾鏡的。
fn adjust_below(level: &mut Vec<LoadedLayer>, adjustment: &LoadedLayer, procedure: &str, args: Args, rec: &Record, pass_canvas: Option<Size>) {
    // 穿透群組裡的調整也作用在群組外的下方圖層:包裝群組用穿透模式,遮罩保持畫布大小。
    let pass_canvas = pass_canvas.filter(|_| !rec.clipping && rec.mode == BlendMode::Normal);
    if level.is_empty() && pass_canvas.is_none() {
        return;
    }
    let mut effect = gimp_engine::extension::LoadedEffect {
        procedure: procedure.to_owned(),
        args,
        enabled: adjustment.visible,
        opacity: adjustment.opacity,
        mode: (rec.mode != BlendMode::Normal).then_some(rec.mode),
        mask: None,
        clip: true,
    };
    let outside = rec.mask.map_or(255, |(_, default, _)| default);
    if rec.clipping {
        if let Some(base) = level.last_mut() {
            effect.mask = bounds(base).and_then(|area| crop_mask(adjustment, area, outside));
            // Photoshop 的圖層樣式畫在剪裁的調整圖層之上:排在樣式轉成的濾鏡之前。
            let at = base.effects.iter().position(|e| !ADJUSTMENTS.contains(&e.procedure.as_str())).unwrap_or(base.effects.len());
            base.effects.insert(at, effect);
        }
        return;
    }
    let merged = level.len() == 1 && matches!(&level[0].content, LoadedContent::Group(c) if !c.is_empty()) && !level[0].effects.is_empty() && level[0].effects.iter().all(|e| ADJUSTMENTS.contains(&e.procedure.as_str()));
    if !merged {
        let mut group = single_layer(Size { w: 0, h: 0 }, vec![], true, None, None).layers.remove(0);
        group.name = adjustment.name.clone();
        group.flags.union = true;
        if pass_canvas.is_some() {
            group.blend = BlendMode::PassThrough;
        }
        perceptual(&mut group);
        let mut below = std::mem::take(level);
        below.reverse();
        group.content = LoadedContent::Group(clipping_groups(below, true));
        level.push(group);
    }
    let target = level.len() - 1;
    let area = match pass_canvas {
        Some(size) => Some(Rect::new(0, 0, size.w, size.h)),
        None => bounds(&level[target]),
    };
    effect.mask = area.and_then(|area| crop_mask(adjustment, area, outside));
    level[target].effects.push(effect);
}

/// 圖層在畫布上的範圍;群組是後代範圍的聯集(和引擎的 `refresh_groups` 相同)。
fn bounds(layer: &LoadedLayer) -> Option<Rect> {
    let size = match &layer.content {
        LoadedContent::Group(children) => {
            return children.iter().filter_map(bounds).reduce(|a, b| {
                let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                let (right, bottom) = ((a.x + a.w as i32).max(b.x + b.w as i32), (a.y + a.h as i32).max(b.y + b.h as i32));
                Rect::new(x, y, (right - x) as u32, (bottom - y) as u32)
            });
        }
        LoadedContent::Raster(buf) => buf.size,
        _ => return None,
    };
    (size.w > 0 && size.h > 0).then(|| Rect::new(layer.offset.x, layer.offset.y, size.w, size.h))
}

/// 畫布大小的調整遮罩裁成濾鏡所在圖層的範圍(畫布外是遮罩的預設值);全白或停用時不需要遮罩。
fn crop_mask(adjustment: &LoadedLayer, area: Rect, outside: u8) -> Option<PixelBuffer> {
    let mask = adjustment.mask.as_ref().filter(|_| adjustment.mask_apply)?;
    let (w, h) = (mask.size.w as i64, mask.size.h as i64);
    let data: Vec<u8> = (0..area.h as i64 * area.w as i64)
        .map(|i| {
            let (x, y) = (area.x as i64 + i % area.w as i64, area.y as i64 + i / area.w as i64);
            if x >= 0 && y >= 0 && x < w && y < h { mask.data[(y * w + x) as usize] } else { outside }
        })
        .collect();
    data.iter().any(|&v| v != 255).then_some(PixelBuffer { size: Size { w: area.w, h: area.h }, format: PixelFormat::GRAY8, data })
}

/// `psd_adjustments::filter` 會給出的程序。
const ADJUSTMENTS: [&str; 14] = ["gimp:psd-color-lookup", "gimp:psd-black-white", "gimp:psd-brightness-contrast", "gimp:psd-exposure", "gimp:colorize", "gimp:levels", "gimp:posterize", "gimp:threshold", "gimp:curves", "gimp:exposure", "gimp:hue-saturation", "gimp:color-balance", "gimp:psd-channel-mixer", "gimp:gradient-map"];

/// 只有覆蓋類樣式的一般圖層,在填色不透明度或混合模式讓「先混圖層、再疊覆蓋」和濾鏡的結果不同時拆開。圖樣覆蓋沒有對應的
/// 濾鏡,只要可以拆就拆(另有陰影也行,陰影留在原圖層)。其他樣式要看原形狀,和剪裁中的圖層一樣維持濾鏡。
fn splits_overlays(rec: &Record, l: &LoadedLayer) -> bool {
    if rec.section != 0 || rec.clipping || rec.knockout {
        return false;
    }
    let overlay = |name: &str| matches!(name, "gimp:color-overlay" | "gimp:gradient-overlay" | layerdata::PATTERN_OVERLAY);
    if l.effects.iter().any(|e| e.procedure == layerdata::PATTERN_OVERLAY) {
        return l.effects.iter().all(|e| overlay(&e.procedure) || e.procedure == "gimp:drop-shadow");
    }
    !l.effects.is_empty() && l.effects.iter().all(|e| overlay(&e.procedure)) && (rec.fill < 255 || l.blend != BlendMode::Normal)
}

/// 把圖層的像素換成平鋪的圖樣,形狀(alpha)與遮罩不變。`linked` 時圖樣原點跟著圖層左上角,否則是畫布原點。
/// 找不到圖樣或不是 8 位元圖層時回 `false`。
fn fill_with_pattern(out: &mut LoadedLayer, rec: &Record, args: &Args, patterns: &HashMap<String, Pattern>) -> bool {
    let number = |key: &str| if let Some(Value::Float(v)) = args.get(key) { *v as f32 } else { 0.0 };
    let Some(Value::String(id)) = args.get("id") else { return false };
    let (Some(pattern), LoadedContent::Raster(buf)) = (patterns.get(id), &mut out.content) else { return false };
    if buf.format != PixelFormat::RGBA8 || buf.size.w == 0 {
        return false;
    }
    let linked = args.get("linked") == Some(&Value::Bool(true));
    let (ox, oy) = if linked { (rec.area.left as f32, rec.area.top as f32) } else { (0.0, 0.0) };
    let (ox, oy) = (ox + number("phase-x"), oy + number("phase-y"));
    let scale = (number("scale") / 100.0).max(0.01);
    let (sin, cos) = number("angle").to_radians().sin_cos();
    // 縮小時每個像素取多個樣本平均,避免摺疊。
    let n = (1.0 / scale).ceil().clamp(1.0, 8.0) as usize;
    let width = buf.size.w as usize;
    for (i, px) in buf.data.chunks_exact_mut(4).enumerate() {
        let x = out.offset.x as f32 + (i % width) as f32;
        let y = out.offset.y as f32 + (i / width) as f32;
        let mut c = [0.0f32; 4];
        for j in 0..n * n {
            let (dx, dy) = (x + ((j % n) as f32 + 0.5) / n as f32 - ox, y + ((j / n) as f32 + 0.5) / n as f32 - oy);
            let s = psd_patterns::sample(pattern, (dx * cos - dy * sin) / scale, (dx * sin + dy * cos) / scale);
            for k in 0..3 {
                c[k] += s[k] * s[3];
            }
            c[3] += s[3];
        }
        if c[3] > 0.0 {
            for k in 0..3 {
                c[k] /= c[3];
            }
            c[3] /= (n * n) as f32;
        }
        let alpha = px[3] as f32 * c[3];
        for k in 0..3 {
            px[k] = (c[k] * 255.0 + 0.5) as u8;
        }
        px[3] = (alpha + 0.5) as u8;
    }
    out.has_alpha = true;
    true
}

/// 圖層資訊區段後面的全域區塊裡的圖樣。`section` 停在圖層資訊區段之後。
fn read_patterns(section: Reader, psb: bool) -> HashMap<String, Pattern> {
    let mut found = HashMap::new();
    for (key, data) in global_blocks(section, psb) {
        if matches!(&key, b"Patt" | b"Pat2" | b"Pat3") {
            psd_patterns::parse(data, &mut found);
        }
    }
    found
}

/// 智慧型物件要的全域資料:內嵌檔案(依 GUID)與各濾鏡遮罩是否全白。
#[derive(Default)]
struct SmartData<'a> {
    files: HashMap<String, (String, &'a [u8])>,
    white: HashMap<String, bool>,
}

fn read_smart(section: Reader<'_>, psb: bool) -> SmartData<'_> {
    let mut found = SmartData::default();
    let decode = |compression: u16, data: &[u8], w: usize, h: usize| {
        (w.saturating_mul(h) as u64 <= MAX_PIXELS).then(|| channel_data(&mut Reader { data, at: 0 }, compression, w, h, 1, 1, false).ok()).flatten()
    };
    for (key, data) in global_blocks(section, psb) {
        match &key {
            b"lnk2" | b"lnkD" | b"lnk3" => psd_smart::linked_files(data, &mut found.files),
            b"FEid" | b"FXid" => psd_smart::filter_masks(data, &mut found.white, &decode),
            _ => {}
        }
    }
    found
}

/// 圖層資訊之後的全域區塊(`section` 停在圖層資訊之後)。
fn global_blocks(mut section: Reader<'_>, psb: bool) -> Vec<([u8; 4], &[u8])> {
    let mut found = Vec::new();
    // 全域圖層遮罩。
    if section.left() < 4 || section.block().is_err() {
        return found;
    }
    while section.left() >= 12 {
        if !matches!(section.take(4), Ok(b"8BIM" | b"8B64")) {
            break;
        }
        let Ok(key) = section.take(4) else { break };
        let Ok(body) = section.sized_block(psb && wide_key(key)) else { break };
        let Ok(key) = <[u8; 4]>::try_from(key) else { break };
        found.push((key, body.data));
        let pad = (4 - body.data.len() % 4) % 4;
        if section.take(pad.min(section.left())).is_err() {
            break;
        }
    }
    found
}

/// Photoshop 在這些模式下,填色不透明度是把來源色往「混合後不改變下方」的中性色拉,不是淡化透明度
/// (例如 Linear Dodge 是 `B + f·S`)。只做和 Photoshop 比對過的五種(清單同 psd-tools 的 `_FILL_SCALED_MODES`);
/// Linear Light 的樣本和一般算法相符,Difference、Hard Mix 沒有樣本。直接改像素,之後 `alpha` 照舊;下方沒有東西的地方會露出中性色(最下層不套)。
/// 其他模式、浮點文件或沒有像素時回 `false`。
fn fill_towards_neutral(l: &mut LoadedLayer, fill: u8) -> bool {
    let neutral = match l.blend {
        BlendMode::Addition | BlendMode::Dodge => 0.0,
        BlendMode::Burn | BlendMode::LinearBurn => 1.0,
        BlendMode::VividLight => 0.5,
        _ => return false,
    };
    let LoadedContent::Raster(buf) = &mut l.content else { return false };
    let f = fill as f32 / 255.0;
    let mix = |v: f32, max: f32| (neutral * max + f * (v - neutral * max)).round().clamp(0.0, max);
    let format = buf.format;
    if format == PixelFormat::RGBA8 || format == PixelFormat::GRAY_A8 {
        let n = if format == PixelFormat::RGBA8 { 4 } else { 2 };
        for px in buf.data.chunks_exact_mut(n) {
            for v in &mut px[..n - 1] {
                *v = mix(*v as f32, 255.0) as u8;
            }
        }
    } else if format == PixelFormat::RGBA16 || format == PixelFormat::GRAY_A16 {
        let n = if format == PixelFormat::RGBA16 { 4 } else { 2 };
        for px in buf.data.chunks_exact_mut(n * 2) {
            for v in px[..(n - 1) * 2].chunks_exact_mut(2) {
                v.copy_from_slice(&(mix(u16::from_le_bytes([v[0], v[1]]) as f32, 65535.0) as u16).to_le_bytes());
            }
        }
    } else {
        return false;
    }
    true
}

/// 圖層資訊區段(由下到上)組成圖層樹(由上到下)。
fn layer_tree(header: &Header, r: &mut Reader, total: &mut u64, dpi: f32, global_angle: f64, patterns: &HashMap<String, Pattern>, smart: &SmartData, paths: &mut Vec<gimp_engine::PathInfo>) -> Result<(Vec<LoadedLayer>, bool)> {
    if r.left() < 2 {
        return Ok((vec![], false));
    }
    let count = r.u16()? as i16;
    let merged_alpha = count < 0;
    let records: Vec<Record> = (0..count.unsigned_abs()).map(|_| record(r, total, header.psb)).collect::<Result<_>>()?;
    // 每筆記錄是否直接在穿透群組裡(記錄由下到上:分隔、子圖層、群組本身,所以倒著走)。
    let mut in_pass = vec![false; records.len()];
    let mut groups = Vec::new();
    for (i, rec) in records.iter().enumerate().rev() {
        in_pass[i] = groups.last() == Some(&true);
        match rec.section {
            // Photoshop:穿透群組的填色不到 100% 時,裡面的調整只作用在群組內(`passthrough_fill_adjustment`)。
            1 | 2 => groups.push(rec.section_mode.unwrap_or(rec.mode) == BlendMode::PassThrough && rec.fill == 255),
            3 => {
                groups.pop();
            }
            _ => {}
        }
    }
    let mut stack: Vec<Vec<LoadedLayer>> = vec![vec![]];
    for (i, rec) in records.iter().enumerate() {
        let at = r.at;
        let mut l = layer(header, r, rec)?;
        layer_data(&mut l, rec, dpi, global_angle);
        l.active = header.active == Some(i);
        // 向量遮罩存成和圖層同名的路徑;純色的形狀圖層讀成向量圖層(`get_layer_path`、`get_vector_layer`)。
        if let Some(mask) = &rec.vector.mask {
            let strokes = read_path(psd_vector::path_records(mask), header.size);
            if !strokes.is_empty() {
                let id = gimp_engine::PathId(paths.len() as u64 + 1);
                paths.push(gimp_engine::PathInfo { id, name: l.name.clone(), visible: false, strokes, color_tag: 0, locks: Default::default() });
                // 由向量資料產生的點陣遮罩(旗標第 3 位)和圖層的透明色版是同一個形狀,留著會裁掉改過的路徑,丟掉。
                // 同時有使用者遮罩(-3 色版)時兩者併在一起,維持點陣。
                let derived = rec.mask.is_some_and(|m| m.2 & 8 != 0);
                let mixed = derived && rec.channels.iter().any(|c| c.0 == -3);
                if rec.section == 0 && !mixed && l.text.is_none() && l.link.is_none() && rec.adjust.is_none() && let Some(params) = psd_vector::params(&rec.vector, id) {
                    l.content = match l.content {
                        LoadedContent::Raster(raster) => {
                            if derived {
                                l.mask = None;
                            }
                            LoadedContent::Vector { params, raster }
                        }
                        other => other,
                    };
                }
            }
        }
        if rec.section == 0 {
            smart_object(&mut l, rec, smart);
        }
        // 填色不透明度只淡化圖層自己的像素:沒有樣式時就等於不透明度(GIMP 不讀,這裡照 Photoshop)。
        // 不適用的情況維持原樣:有樣式、是剪裁底層(剪裁上來的圖層不跟著淡)、挖空(淡掉的部分是挖穿的量)。
        // Color Burn、Linear Light 等模式的填色不透明度另有算法(`fill_towards_neutral`)。
        let clipping_base = records.get(i + 1).is_some_and(|above| above.clipping);
        let mut overlays = Vec::new();
        if !rec.styles.as_deref().and_then(layerdata::parse_effects).is_some_and(|d| layerdata::any_enabled(&d)) && !rec.knockout && !clipping_base {
            let bottom = stack.len() == 1 && stack[0].is_empty();
            if rec.section != 0 || bottom || !fill_towards_neutral(&mut l, rec.fill) {
                l.opacity *= rec.fill as f32 / 255.0;
            }
        } else if !clipping_base && splits_overlays(rec, &l) {
            // Photoshop 先把圖層(套填色不透明度)混到下方,覆蓋再照原形狀混上去:拆成上方同形狀的圖層。
            let (split, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut l.effects).into_iter().partition(|e| e.procedure != "gimp:drop-shadow");
            l.effects = keep;
            for e in split {
                let end = r.at;
                r.at = at;
                let mut over = layer(header, r, rec)?;
                layer_data(&mut over, rec, dpi, global_angle);
                r.at = end;
                over.text = None;
                over.blend = e.mode.unwrap_or(BlendMode::Normal);
                over.opacity = l.opacity * e.opacity;
                let label = match e.procedure.as_str() {
                    layerdata::PATTERN_OVERLAY => {
                        if !fill_with_pattern(&mut over, rec, &e.args, patterns) {
                            continue;
                        }
                        over.effects.clear();
                        "Pattern Overlay"
                    }
                    name => {
                        let label = if name == "gimp:color-overlay" { "Color Overlay" } else { "Gradient Overlay" };
                        // 漸層框以這份點陣的 `layer_data` 為準,所以沿用拆出來的參數。
                        over.effects = vec![gimp_engine::extension::LoadedEffect { opacity: 1.0, mode: None, ..e }];
                        label
                    }
                };
                over.name = format!("{} ({label})", l.name);
                overlays.push(over);
            }
            // 底下還有陰影時不淡化:填色不透明度不影響樣式。
            if l.effects.is_empty() {
                l.opacity *= rec.fill as f32 / 255.0;
            }
        }
        // 剪裁底層:Color Burn 等模式的填色烘進像素(覆蓋率不變);其他模式記下來,合成時只淡化底層自己。
        if clipping_base && rec.fill < 255 && l.effects.is_empty() && !rec.knockout && !(rec.clip_as_group && fill_towards_neutral(&mut l, rec.fill)) {
            l.flags.clip_fill = Some(rec.fill);
        }
        l.effects.retain(|e| e.procedure != layerdata::PATTERN_OVERLAY);
        if clipping_base && !rec.clip_as_group {
            l.extra.push(gimp_engine::extension::ExtraBlock { key: CLIP_INDEPENDENT.into(), data: Vec::new() });
        }
        if let Some((key, data)) = &rec.adjust {
            // 調整圖層沒有像素:換成濾鏡掛在它影響的圖層上,本身不加進圖層樹。
            if let Some((procedure, mut args)) = psd_adjustments::filter(key, data) {
                // 灰階文件的曝光用 Dot Gain 20% 的近似冪次。
                if procedure == "gimp:psd-exposure" && header.mode == 1 {
                    args.insert("color-gamma".to_owned(), Value::Float(1.75));
                }
                let level = stack.last_mut().ok_or_else(bad)?;
                // 有圖層剪裁在調整圖層上時,它要有自己的範圍,只能走包裝群組。
                let base_of_clipping = records.get(i + 1).is_some_and(|r| r.clipping && r.adjust.is_none());
                let in_place = !rec.clipping && rec.mode == BlendMode::Normal && !base_of_clipping && !header.format().is_float() && crate::colorprocs::point_function(procedure, &args).is_some();
                if in_place {
                    level.push(adjustment_layer(&l, procedure, args, rec, header.size));
                } else {
                    adjust_below(level, &l, procedure, args, rec, in_pass[i].then_some(header.size));
                }
                continue;
            }
        }
        match rec.section {
            3 => stack.push(vec![]),
            1 | 2 => {
                let mut children = if stack.len() > 1 { stack.pop().unwrap_or_default() } else { vec![] };
                children.reverse();
                pad_group(&mut children, layerdata::margin(&l.effects));
                // 畫板的背景色鋪成群組最下面的圖層(GIMP 不讀畫板,這裡照 Photoshop;畫板的裁切沒做)。
                if let Some((area, color)) = rec.artboard.as_deref().and_then(layerdata::artboard_background)
                    && header.format() == PixelFormat::RGBA8
                    && area.w as u64 * area.h as u64 <= MAX_PIXELS
                {
                    let size = Size { w: area.w, h: area.h };
                    let pixel = [color.r, color.g, color.b, color.a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                    let mut fill = single_layer(size, pixel.repeat(size.w as usize * size.h as usize), true, None, None).layers.remove(0);
                    fill.name = format!("{} (Background)", l.name);
                    fill.offset = Point { x: area.x, y: area.y };
                    perceptual(&mut fill);
                    children.push(fill);
                }
                l.content = LoadedContent::Group(clipping_groups(children, true));
                stack.last_mut().ok_or_else(bad)?.push(l);
            }
            _ => {
                let level = stack.last_mut().ok_or_else(bad)?;
                level.push(l);
                level.extend(overlays);
            }
        }
    }
    // 沒有收尾的群組分隔:內容併回上一層。
    while stack.len() > 1 {
        let children = stack.pop().unwrap_or_default();
        stack.last_mut().ok_or_else(bad)?.extend(children);
    }
    let mut layers = stack.pop().unwrap_or_default();
    layers.reverse();
    Ok((clipping_groups(layers, false), merged_alpha))
}

fn decode(bytes: &[u8]) -> Result<LoadedImage> {
    let mut r = Reader { data: bytes, at: 0 };
    if r.take(4)? != b"8BPS" {
        return Err(bad());
    }
    let psb = match r.u16()? {
        1 => false,
        2 => true,
        _ => return Err(bad()),
    };
    r.take(6)?;
    let channels = r.u16()? as usize;
    let (h, w) = (r.u32()?, r.u32()?);
    let depth = r.u16()?;
    let mode = r.u16()?;
    let supported = match mode {
        0 => depth == 1,
        2 => depth == 8,
        4 | 7 | 9 => matches!(depth, 8 | 16),
        1 | 3 | 8 => matches!(depth, 8 | 16 | 32),
        _ => false,
    };
    if !supported {
        return Err(err("this PSD color mode or bit depth is not supported"));
    }
    let max_side = if psb { MAX_PSB_SIDE } else { MAX_SIDE };
    if w == 0 || h == 0 || w > max_side || h > max_side || w as u64 * h as u64 > MAX_PIXELS || channels == 0 || channels > 56 {
        return Err(bad());
    }
    let color_data = r.block()?.data;
    let colormap = (mode == 2 && color_data.len() >= 768).then(|| (0..256).map(|i| [color_data[i], color_data[256 + i], color_data[512 + i]]).collect::<Vec<_>>());
    // 黑白影像當兩色的索引色(`psd-load.c`)。
    let colormap = if mode == 0 { Some(vec![[0; 3], [255; 3]]) } else { colormap };
    if mode == 2 && colormap.is_none() {
        return Err(bad());
    }
    let mut header = Header { channels, size: Size { w, h }, deep: depth == 16, float: depth == 32, mode, colormap, psb, cmyk: None, active: None };
    if mode == 4 && channels < 4 {
        return Err(bad());
    }

    let (mut resolution, mut icc, mut used_colors) = (None, None, None);
    // 全域光源角度(影像資源 1037),沒有時是 Photoshop 的預設 30 度。
    let mut global_angle = 30.0;
    let mut resources = r.block()?;
    let mut paths = Vec::new();
    let mut kept = Vec::new();
    let mut extras = Resources::default();
    // 雙色調以灰階開啟,油墨資料原樣帶著(GIMP 存成 parasite)。
    if mode == 8 {
        kept.push(gimp_engine::extension::ExtraBlock { key: DUOTONE_KEY.into(), data: color_data.to_vec() });
    }
    while resources.left() >= 12 {
        if resources.take(4)? != b"8BIM" {
            break;
        }
        let id = resources.u16()?;
        let name = resources.u8()? as usize;
        let title = resources.take(name + (name + 1) % 2)?[..name].to_vec();
        let mut body = resources.block()?;
        if body.data.len() % 2 == 1 && resources.left() > 0 {
            resources.take(1)?;
        }
        extras.read(id, body.data);
        match id {
            1005 if body.left() >= 16 => {
                // 16.16 定點數,一律是每英吋像素。
                let x = body.u32()? as f64 / 65536.0;
                body.take(4)?;
                let y = body.u32()? as f64 / 65536.0;
                resolution = (x > 0.0 && y > 0.0).then_some(Resolution { x, y });
            }
            1037 if body.left() >= 4 => global_angle = body.u32()? as i32 as f64,
            1039 => icc = Some(body.data.to_vec()),
            // 儲存的路徑(2000 起)與工作路徑(1025)。
            1025 | 2000..=2997 => {
                let name = if id == 1025 { "Working Path".to_owned() } else { title.iter().map(|&c| char::from(c)).collect() };
                let strokes = read_path(body.data, header.size);
                if !strokes.is_empty() {
                    paths.push(gimp_engine::PathInfo { id: gimp_engine::PathId(paths.len() as u64 + 1), name, visible: false, strokes, color_tag: 0, locks: Default::default() });
                }
            }
            // 剪裁路徑的名稱與平坦度:原樣帶著,匯出時寫回。
            2999 => kept.push(gimp_engine::extension::ExtraBlock { key: CLIPPING_KEY.into(), data: body.data.to_vec() }),
            // 索引色實際用到的色數。
            1046 if body.left() >= 2 => used_colors = Some(body.u16()? as usize),
            _ => {}
        }
    }

    header.active = extras.active;

    // 轉成 RGB 之後,檔案的 CMYK 描述檔不能留在影像上。
    if mode == 4 {
        header.cmyk = icc.take();
    }

    // 文字大小換算用;沒有解析度時同引擎預設。
    let dpi = resolution.map_or(300.0, |r| r.y as f32);
    let mut total = w as u64 * h as u64;
    let mut section = r.sized_block(psb)?;
    let (mut layers, mut merged_alpha) = (vec![], false);
    if section.left() >= 4 {
        let mut info = section.sized_block(psb)?;
        let patterns = read_patterns(Reader { data: section.data, at: section.at }, psb);
        let smart = read_smart(Reader { data: section.data, at: section.at }, psb);
        (layers, merged_alpha) = layer_tree(&header, &mut info, &mut total, dpi, global_angle, &patterns, &smart, &mut paths)?;
        // 16 位元檔的圖層放在後面的 `Lr16` 區塊。
        if layers.is_empty() && section.left() >= 4 {
            section.block()?;
            while section.left() >= 12 {
                if !matches!(section.take(4)?, b"8BIM" | b"8B64") {
                    break;
                }
                let key = section.take(4)?;
                let mut body = section.sized_block(psb && wide_key(key))?;
                if key == b"Lr16" || key == b"Lr32" {
                    (layers, merged_alpha) = layer_tree(&header, &mut body, &mut total, dpi, global_angle, &patterns, &smart, &mut paths)?;
                    break;
                }
                let pad = (4 - body.data.len() % 4) % 4;
                section.take(pad.min(section.left()))?;
            }
        }
    }

    // 沒有圖層時用合併影像;顏色與透明之後的色版是通道。
    let mut extra_channels = vec![];
    let n = header.colors();
    let flat = layers.is_empty();
    // 多色版的每個色版(含第一個)都另存成通道。
    let first = if header.mode == 7 { 0 } else { n };
    if flat || (header.mode != 0 && header.channels > n + usize::from(merged_alpha)) {
        // 有圖層時合併影像只用來取通道,讀不出來就當沒有。
        match merged_planes(&header, &mut r) {
            Ok(data) => {
                let len = w as usize * h as usize * header.sample();
                let colors: Vec<Vec<u8>> = (0..n).map(|i| data[i * len..(i + 1) * len].to_vec()).collect();
                let transparency = header.channels > n && (merged_alpha || (flat && extras.has_transparency()));
                let skip = if header.mode == 7 { first } else { n + usize::from(transparency) };
                extra_channels = extras.channels(header.size, data.chunks_exact(len).skip(skip).take(header.channels - skip), header.sample(), transparency);
                if flat {
                    let alpha = transparency.then(|| &data[n * len..(n + 1) * len]);
                    let rgba = header.rgba(w as usize * h as usize, &colors, alpha);
                    let mut l = single_layer(header.size, rgba, alpha.is_some(), None, None).layers.remove(0);
                    if let LoadedContent::Raster(b) = &mut l.content {
                        b.format = header.format();
                    }
                    layers.push(l);
                }
            }
            Err(e) if flat => return Err(e),
            Err(_) => {}
        }
    }

    let mut image = single_layer(header.size, vec![], false, icc, resolution);
    image.format = header.format();
    image.colormap = header.colormap.take().map(|mut m| {
        m.truncate(used_colors.filter(|&n| n > 0).unwrap_or(256));
        m
    });
    image.layers = layers;
    image.channels = extra_channels;
    image.paths = paths;
    image.unit = extras.unit;
    image.guides = std::mem::take(&mut extras.guides);
    image.extra.extend(kept);
    image.extra.append(&mut extras.extra);
    Ok(image)
}

/// 合併影像的所有色版,依序接在一起。
fn merged_planes(header: &Header, r: &mut Reader) -> Result<Vec<u8>> {
    let Size { w, h } = header.size;
    // 通道多的大圖不解開。
    if header.channels < header.colors() || (header.channels as u64) * u64::from(w) * u64::from(h) > MAX_PIXELS * 4 {
        return Err(bad());
    }
    let compression = r.u16()?;
    let data = if header.mode == 0 {
        // 每列補齊到整個位元組;位元 1 是黑(`convert_1_bit`)。
        let row = (w as usize).div_ceil(8);
        let bits = channel_data(r, compression, row, h as usize, 1, header.channels, header.psb)?;
        bits[..row * h as usize].chunks_exact(row).flat_map(|line| (0..w as usize).map(|x| u8::from(line[x / 8] & 0x80 >> (x % 8) == 0))).collect()
    } else {
        channel_data(r, compression, w as usize, h as usize, header.sample(), header.channels, header.psb)?
    };
    Ok(data)
}

/// 群組收合的圖層附加資料鍵。
const COLLAPSED: &str = "psd-collapsed";

/// `psd_to_gimp_layer_color_tag`,結果是 `GimpColorTag` 的編號。
fn color_tag_from(v: u16) -> u8 {
    [0, 6, 4, 3, 2, 1, 7, 8].get(usize::from(v)).copied().unwrap_or(0)
}

/// `gimp_to_psd_layer_color_tag`:PSD 沒有棕色。
fn color_tag_to(tag: u8) -> u16 {
    [0, 5, 4, 3, 2, 0, 1, 6, 7].get(usize::from(tag)).copied().unwrap_or(0)
}

const CLIPPING_KEY: &str = "psd-clipping-path";
const DUOTONE_KEY: &str = "psd-duotone";

/// 路徑資源:26 位元組一筆;座標是影像寬高的比例(8.24 定點數,先垂直後水平),每個節點依序是進控制點、錨點、出控制點。
fn read_path(data: &[u8], size: Size) -> Vec<gimp_engine::PathStroke> {
    let mut strokes: Vec<gimp_engine::PathStroke> = Vec::new();
    for r in data.chunks_exact(26) {
        let point = |at: usize| {
            let f = |i: usize| i32::from_be_bytes([r[i], r[i + 1], r[i + 2], r[i + 3]]) as f64 / f64::from(1 << 24);
            ((f(at + 4) * f64::from(size.w)) as f32, (f(at) * f64::from(size.h)) as f32)
        };
        match u16::from_be_bytes([r[0], r[1]]) {
            kind @ (0 | 3) => strokes.push(gimp_engine::PathStroke { nodes: Vec::new(), closed: kind == 0 }),
            1 | 2 | 4 | 5 => {
                if let Some(s) = strokes.last_mut() {
                    s.nodes.push(gimp_engine::PathNode { handle_in: point(2), pos: point(10), handle_out: point(18) });
                }
            }
            _ => {}
        }
    }
    strokes.retain(|s| !s.nodes.is_empty());
    strokes
}

/// `save_paths`:先寫填色規則紀錄,再逐筆劃寫長度與節點(控制點不連動)。
fn write_path(strokes: &[gimp_engine::PathStroke], size: Size) -> Vec<u8> {
    let mut out = Vec::new();
    let record = |out: &mut Vec<u8>, kind: u16, body: &[u8]| {
        out.extend(kind.to_be_bytes());
        out.extend(body);
        out.resize(out.len() + 24 - body.len(), 0);
    };
    record(&mut out, 6, &[]);
    for s in strokes {
        record(&mut out, if s.closed { 0 } else { 3 }, &(s.nodes.len() as u16).to_be_bytes());
        for n in &s.nodes {
            let body: Vec<u8> = [n.handle_in, n.pos, n.handle_out]
                .iter()
                .flat_map(|&(x, y)| [f64::from(y) / f64::from(size.h), f64::from(x) / f64::from(size.w)])
                .flat_map(|v| ((v * f64::from(1 << 24)).round() as i32).to_be_bytes())
                .collect();
            record(&mut out, if s.closed { 2 } else { 5 }, &body);
        }
    }
    out
}

/// 剪裁路徑資源(2999)的內容:Pascal 字串名稱(含它自己湊成偶數)、16.16 的平坦度、填色規則。
fn clipping_path(name: &str, flatness: f64) -> Vec<u8> {
    let name: Vec<u8> = name.chars().take(255).map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect();
    let mut out = vec![name.len() as u8];
    out.extend(name);
    if out.len() % 2 == 1 {
        out.push(0);
    }
    out.extend(((flatness * 65536.0).round() as u32).to_be_bytes());
    out.extend([0, 1]);
    out
}

// ───────────── 寫出 ─────────────

fn packbits(row: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < row.len() {
        let run = row[i..].iter().take(128).take_while(|&&v| v == row[i]).count();
        if run >= 3 {
            out.extend_from_slice(&[(1 - run as i32) as u8, row[i]]);
            i += run;
            continue;
        }
        let start = i;
        while i < row.len() && i - start < 128 && !(i + 2 < row.len() && row[i] == row[i + 1] && row[i] == row[i + 2]) {
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&row[start..i]);
    }
}

/// 一個色版:各列的位元組數(PSB 是 4 位元組),接著各列的 PackBits 資料。
fn rle(plane: &[u8], row: usize, psb: bool) -> (Vec<u8>, Vec<u8>) {
    let (mut counts, mut data) = (Vec::new(), Vec::new());
    for line in plane.chunks(row.max(1)) {
        let start = data.len();
        packbits(line, &mut data);
        let n = data.len() - start;
        if psb {
            counts.extend_from_slice(&(n as u32).to_be_bytes());
        } else {
            counts.extend_from_slice(&(n as u16).to_be_bytes());
        }
    }
    (counts, data)
}

struct Writer<'a> {
    input: &'a SaveInput<'a>,
    /// 色版寫成 CMYK。
    cmyk: bool,
    deep: bool,
    /// 版本 2:區段、色版資料的長度與 RLE 的列長度加寬(`psd-export.c` 的 `options->psb`)。
    psb: bool,
    records: Vec<u8>,
    pixels: Vec<u8>,
    count: u16,
    /// 作用中圖層寫到第幾筆紀錄。
    active_index: Option<u16>,
}

/// 匯出用的 8 或 16 位元非預乘 RGBA(浮點是線性值,先編成 sRGB)。
fn integer_rgba(p: PixelBuffer) -> Result<Vec<u8>> {
    Ok(match p.format.precision {
        Precision::U8 | Precision::U16 => p.data,
        _ if p.format.is_float() => p
            .data
            .chunks_exact(16)
            .flat_map(|px| {
                let f = |c: usize| f32::from_le_bytes([px[c * 4], px[c * 4 + 1], px[c * 4 + 2], px[c * 4 + 3]]);
                let e = |v: f32| ((v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes();
                [e(crate::fcomp::encode(f(0))), e(crate::fcomp::encode(f(1))), e(crate::fcomp::encode(f(2))), e(f(3))].concat()
            })
            .collect(),
        _ => return Err(err("this precision cannot be exported")),
    })
}

impl Writer<'_> {
    /// RGBA 拆成要寫的色版(大端)。
    fn planes(&self, rgba: &[u8], alpha: bool) -> Vec<(i16, Vec<u8>)> {
        let s = if self.deep { 2 } else { 1 };
        if self.cmyk {
            return cmyk_planes(rgba, self.deep, alpha);
        }
        let plane = |k: usize| -> Vec<u8> {
            if let (Some(map), 0) = (&self.input.info.colormap, k) {
                return rgba.chunks_exact(4).map(|p| map.iter().position(|c| c[..] == p[..3]).unwrap_or(0) as u8).collect();
            }
            rgba.chunks_exact(4 * s).flat_map(|p| p[k * s..(k + 1) * s].iter().rev().copied()).collect()
        };
        let colors = if self.input.info.colormap.is_some() || self.input.info.format.is_gray() { 1 } else { 3 };
        let mut out: Vec<(i16, Vec<u8>)> = (0..colors).map(|k| (k as i16, plane(k))).collect();
        if alpha {
            let a = rgba.chunks_exact(4 * s).flat_map(|p| p[3 * s..].iter().rev().copied()).collect();
            out.insert(0, (-1, a));
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn record(&mut self, name: &str, rect: (Point, Size), planes: Vec<(i16, Vec<u8>)>, mask: Option<(Vec<u8>, bool)>, mode: BlendMode, opacity: f32, visible: bool, section: Option<u32>, clip: bool, own: &LayerData, layer: Option<&LayerInfo>) {
        let (at, size) = rect;
        let r = &mut self.records;
        let edges = [at.y, at.x, at.y + size.h as i32, at.x + size.w as i32];
        for v in edges {
            r.extend_from_slice(&v.to_be_bytes());
        }
        let sample = if self.deep { 2 } else { 1 };
        let row = size.w as usize * sample;
        // 調整圖層本身沒有像素,遮罩另有範圍(沒有遮罩時是空的)。
        let mask_edges = if own.adjustment { [own.mask.y, own.mask.x, own.mask.y + own.mask.h as i32, own.mask.x + own.mask.w as i32] } else { edges };
        let mask_row = (mask_edges[3] - mask_edges[1]) as usize * sample;
        let mut channels = planes;
        if let Some((data, _)) = &mask {
            // 遮罩的深度跟著影像。
            let data = if self.deep { data.iter().flat_map(|&v| [v, v]).collect() } else { data.clone() };
            channels.push((-2, data));
        }
        r.extend_from_slice(&(channels.len() as u16).to_be_bytes());
        for (id, plane) in channels {
            let (counts, data) = rle(&plane, if id == -2 { mask_row } else { row }, self.psb);
            r.extend_from_slice(&id.to_be_bytes());
            push_length(r, 2 + counts.len() + data.len(), self.psb);
            self.pixels.extend_from_slice(&1u16.to_be_bytes());
            self.pixels.extend(counts);
            self.pixels.extend(data);
        }
        r.extend_from_slice(b"8BIM");
        // 群組的模式寫在 `lsct`;紀錄本身的穿透寫成 Normal。
        r.extend_from_slice(if mode == BlendMode::PassThrough { b"norm" } else { mode_key(mode) });
        // 16:像素資料與外觀無關(調整圖層)。
        r.extend_from_slice(&[(opacity.clamp(0.0, 1.0) * 255.0 + 0.5) as u8, clip as u8, 8 | u8::from(layer.is_some_and(|l| l.flags.lock_alpha)) | if visible { 0 } else { 2 } | if own.adjustment { 16 } else { 0 }, 0]);

        let mut extra = Vec::new();
        match &mask {
            Some((_, apply)) => {
                extra.extend_from_slice(&20u32.to_be_bytes());
                for v in mask_edges {
                    extra.extend_from_slice(&v.to_be_bytes());
                }
                extra.extend_from_slice(&[0, if *apply { 0 } else { 2 }, 0, 0]);
            }
            None => extra.extend_from_slice(&0u32.to_be_bytes()),
        }
        extra.extend_from_slice(&0u32.to_be_bytes());
        let ascii: Vec<u8> = name.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).take(255).collect();
        extra.push(ascii.len() as u8);
        extra.extend_from_slice(&ascii);
        extra.resize(extra.len().next_multiple_of(4), 0);
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut uni = (units.len() as u32).to_be_bytes().to_vec();
        uni.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        uni.resize(uni.len().next_multiple_of(4), 0);
        let mut block = |key: &[u8; 4], body: &[u8]| {
            extra.extend_from_slice(b"8BIM");
            extra.extend_from_slice(key);
            extra.extend_from_slice(&(body.len() as u32).to_be_bytes());
            extra.extend_from_slice(body);
        };
        block(b"luni", &uni);
        if let Some(l) = layer {
            // 調整圖層是匯出時才有的,沒有對應的圖層 ID。
            if !own.adjustment {
                block(b"lyid", &(l.id.0 as u32).to_be_bytes());
            }
            let tag = color_tag_to(l.flags.color_tag).to_be_bytes();
            block(b"lclr", &[tag[0], tag[1], 0, 0, 0, 0, 0, 0]);
        }
        if let Some(section) = section {
            let mut body = section.to_be_bytes().to_vec();
            body.extend_from_slice(b"8BIM");
            body.extend_from_slice(mode_key(mode));
            block(b"lsct", &body);
        }
        extra.extend_from_slice(&own.blocks);
        self.records.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        self.records.extend(extra);
        if layer.is_some_and(|l| self.input.info.active_layer == Some(l.id)) {
            self.active_index = Some(self.count);
        }
        self.count += 1;
    }

    /// 由下到上寫;群組是「分隔、子圖層、群組本身」。
    fn layers(&mut self, layers: &[LayerInfo]) -> Result<()> {
        for l in layers.iter().rev().filter(|l| !l.floating) {
            let mask = if l.has_mask { (self.input.read_mask)(l.id)?.map(|m| (crate::layermask::gray8(&m), l.mask_apply)) } else { None };
            let key = format!("{LAYER_KEY}{}", l.id.0);
            let own = self.input.extra.iter().find(|e| e.key == key).and_then(|e| LayerData::unpack(&e.data)).unwrap_or_default();
            if own.adjustment {
                let planes = self.planes(&[], true);
                self.record(&l.name, (Point { x: 0, y: 0 }, Size { w: 0, h: 0 }), planes, mask, l.blend, l.opacity, l.visible, None, l.flags.clip_to_backdrop, &own, Some(l));
                continue;
            }
            if l.kind == LayerKind::Group {
                let empty = (Point { x: 0, y: 0 }, Size { w: 0, h: 0 });
                let none = |w: &Self| w.planes(&[], true);
                let planes = none(self);
                self.record("</Layer group>", empty, planes, None, BlendMode::Normal, 1.0, true, Some(3), false, &LayerData::default(), None);
                self.layers(&l.children)?;
                let planes = none(self);
                let rect = if mask.is_some() { (l.offset, l.size) } else { empty };
                // 有遮罩時紀錄要有範圍,像素色版保持空的。
                let planes = if mask.is_some() {
                    let zero = vec![0u8; l.size.w as usize * l.size.h as usize * 4 * if self.deep { 2 } else { 1 }];
                    self.planes(&zero, true)
                } else {
                    planes
                };
                let collapsed = format!("{}{}:{COLLAPSED}", crate::xcf::LAYER_PARASITE_KEY, l.id.0);
                let section = if self.input.extra.iter().any(|e| e.key == collapsed) { 2 } else { 1 };
                self.record(&l.name, rect, planes, mask, l.blend, l.opacity, l.visible, Some(section), l.flags.clip_to_backdrop, &own, Some(l));
            } else {
                let pixels = (self.input.read_layer)(Some(l.id))?;
                let size = pixels.size;
                let planes = self.planes(&integer_rgba(pixels)?, l.has_alpha);
                self.record(&l.name, (l.offset, size), planes, mask, l.blend, l.opacity, l.visible, None, l.flags.clip_to_backdrop, &own, Some(l));
            }
        }
        Ok(())
    }
}

/// 區段長度:PSD 4 位元組,PSB 8 位元組。
fn push_length(out: &mut Vec<u8>, v: usize, psb: bool) {
    if psb {
        out.extend_from_slice(&(v as u64).to_be_bytes());
    } else {
        out.extend_from_slice(&(v as u32).to_be_bytes());
    }
}

/// CMYK 的四個色版(`colormgmt::srgb_to_ink`);檔案裡存反值(255 = 沒有墨)。色版大端序。
fn cmyk_planes(rgba: &[u8], deep: bool, alpha: bool) -> Vec<(i16, Vec<u8>)> {
    let s = if deep { 2 } else { 1 };
    let full = if deep { 65535.0f32 } else { 255.0 };
    let at = |p: &[u8], k: usize| if deep { u16::from_le_bytes([p[k * 2], p[k * 2 + 1]]) as f32 } else { p[k] as f32 };
    let mut planes: Vec<Vec<u8>> = (0..4).map(|_| Vec::with_capacity(rgba.len() / 4)).collect();
    let mut a = Vec::new();
    for p in rgba.chunks_exact(4 * s) {
        let ink = crate::colormgmt::srgb_to_ink([0, 1, 2].map(|k| at(p, k) / full));
        for (plane, ink) in planes.iter_mut().zip(ink) {
            let v = ((1.0 - ink) * full + 0.5) as u32;
            if deep {
                plane.extend_from_slice(&(v as u16).to_be_bytes());
            } else {
                plane.push(v as u8);
            }
        }
        if alpha {
            a.extend(p[3 * s..].iter().rev().copied());
        }
    }
    let mut out: Vec<(i16, Vec<u8>)> = planes.into_iter().enumerate().map(|(k, p)| (k as i16, p)).collect();
    if alpha {
        out.insert(0, (-1, a));
    }
    out
}

fn save(input: &SaveInput<'_>, psb: bool, options: &Args) -> Result<Vec<u8>> {
    let cmyk = matches!(options.get("cmyk"), Some(gimp_engine::Value::Bool(true)));
    let info = input.info;
    let size = info.size;
    if !psb && (size.w > MAX_SIDE || size.h > MAX_SIDE) {
        return Err(err("PSD images are limited to 30000 pixels per side; export as PSB"));
    }
    if size.w > MAX_PSB_SIDE || size.h > MAX_PSB_SIDE {
        return Err(err("PSB images are limited to 300000 pixels per side"));
    }
    let merged = (input.read_layer)(None)?;
    let deep = merged.format.precision != Precision::U8;
    let merged = integer_rgba(merged)?;
    let s = if deep { 2 } else { 1 };
    let merged_alpha = merged.chunks_exact(4 * s).any(|p| p[3 * s..].iter().any(|&v| v != 255));
    if cmyk && (info.colormap.is_some() || info.format.is_gray()) {
        return Err(err("Only RGB images can be exported as CMYK"));
    }
    let mut w = Writer { input, deep, psb, cmyk, records: vec![], pixels: vec![], count: 0, active_index: None };
    // GIMP 匯出索引色影像時只寫合併影像,沒有圖層區段。
    if info.colormap.is_none() {
        w.layers(&info.layers)?;
    }

    // 開啟時是雙色調、現在仍是灰階的影像照原樣寫成雙色調(GIMP 匯出對話框的 `duotone` 選項)。
    let duotone = input.extra.iter().find(|e| e.key == DUOTONE_KEY).filter(|_| info.format.is_gray() && info.colormap.is_none());
    let mode: u16 = if info.colormap.is_some() { 2 } else if duotone.is_some() { 8 } else if info.format.is_gray() { 1 } else if cmyk { 4 } else { 3 };
    // 合併影像:色版順序是顏色在前、alpha 在後。
    let mut planes: Vec<Vec<u8>> = w.planes(&merged, merged_alpha).into_iter().map(|p| p.1).collect();
    if merged_alpha {
        planes.rotate_left(1);
    }
    // 通道接在顏色與透明之後;CMYK 檔不寫(`save_resources`)。
    if !cmyk {
        for c in &info.channels {
            let pixels = (input.read_channel)(c.id)?;
            planes.push(match pixels.format.precision {
                Precision::U8 if deep => pixels.data.iter().flat_map(|&v| [v, v]).collect(),
                Precision::U8 => pixels.data,
                Precision::U16 if deep => pixels.data.chunks_exact(2).flat_map(|v| [v[1], v[0]]).collect(),
                _ => {
                    let gray = crate::layermask::gray8(&pixels);
                    if deep { gray.iter().flat_map(|&v| [v, v]).collect() } else { gray }
                }
            });
        }
    }
    if planes.len() > 56 {
        return Err(err("PSD images are limited to 56 channels"));
    }

    let mut out = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
    out[5] = if psb { 2 } else { 1 };
    let be32 = |out: &mut Vec<u8>, v: usize| out.extend_from_slice(&(v as u32).to_be_bytes());
    out.extend_from_slice(&(planes.len() as u16).to_be_bytes());
    be32(&mut out, size.h as usize);
    be32(&mut out, size.w as usize);
    out.extend_from_slice(&(if deep { 16u16 } else { 8 }).to_be_bytes());
    out.extend_from_slice(&mode.to_be_bytes());
    match &info.colormap {
        Some(map) => {
            be32(&mut out, 768);
            for k in 0..3 {
                out.extend((0..256).map(|i| map.get(i).map_or(0, |c| c[k])));
            }
        }
        None => {
            let data: &[u8] = duotone.map_or(&[], |e| &e.data);
            be32(&mut out, data.len());
            out.extend_from_slice(data);
        }
    }
    let mut resources = Vec::new();
    let mut resource = |id: u16, name: &str, body: &[u8]| {
        resources.extend_from_slice(b"8BIM");
        resources.extend_from_slice(&id.to_be_bytes());
        // 名稱是湊成偶數長度的 Pascal 字串(Latin-1)。
        let name: Vec<u8> = name.chars().take(255).map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect();
        resources.push(name.len() as u8);
        resources.extend_from_slice(&name);
        if name.len().is_multiple_of(2) {
            resources.push(0);
        }
        resources.extend_from_slice(&(body.len() as u32).to_be_bytes());
        resources.extend_from_slice(body);
        if body.len() % 2 == 1 {
            resources.push(0);
        }
    };
    let fixed = |v: f64| ((v * 65536.0 + 0.5) as u32).to_be_bytes();
    // hRes、解析度單位、寬高單位、vRes、單位、高度單位(1 = 英吋、2 = 公分);解析度的數值一律是每英吋。
    let unit = if matches!(info.unit, gimp_engine::Unit::Millimeter | gimp_engine::Unit::Centimeter) { 2 } else { 1 };
    let mut res = Vec::new();
    for v in [info.resolution.x, info.resolution.y] {
        res.extend_from_slice(&fixed(v));
        res.extend_from_slice(&[0, unit, 0, unit]);
    }
    resource(1005, "", &res);
    if !cmyk {
        psd_resources::channel_resources(info, merged_alpha, |id, body| resource(id, "", body));
    }
    psd_resources::other_resources(info, input.extra, |id, body| resource(id, "", body));
    // 作用中圖層:索引由最下面的紀錄起算(1024),與圖層 ID(1069)。
    if let Some(active) = info.active_layer
        && let Some(index) = w.active_index
    {
        resource(1024, "", &index.to_be_bytes());
        resource(1069, "", &[&1u16.to_be_bytes()[..], &(active.0 as u32).to_be_bytes()].concat());
    }
    // RGB 的描述檔不能放進 CMYK 檔。
    if let Some(icc) = info.icc_profile.as_ref().filter(|_| !cmyk) {
        resource(1039, "", icc);
    }
    if let Some(map) = &info.colormap {
        resource(1046, "", &(map.len() as u16).to_be_bytes());
    }
    let mut id = 2000;
    for path in &info.paths {
        let body = write_path(&path.strokes, size);
        if path.name == "Working Path" {
            resource(1025, "", &body);
        } else if id <= 2997 {
            resource(id, &path.name, &body);
            id += 1;
        }
    }
    // 選項 `clipping-path`(路徑名稱)與 `clipping-path-flatness` 指定剪裁路徑;沒指定就寫回讀進來的。
    let chosen = match options.get("clipping-path") {
        Some(Value::String(name)) if info.paths.iter().any(|p| &p.name == name) => {
            let flatness = match options.get("clipping-path-flatness") {
                Some(Value::Float(v)) => *v,
                _ => 0.0,
            };
            Some(clipping_path(name, flatness))
        }
        _ => input.extra.iter().find(|e| e.key == CLIPPING_KEY).map(|e| e.data.clone()),
    };
    if let Some(body) = chosen {
        resource(2999, "", &body);
    }
    be32(&mut out, resources.len());
    out.extend(resources);

    // 圖層資訊:層數(負數表示合併影像的第四個色版是透明)、紀錄、像素。
    let count = if merged_alpha { -(w.count as i32) } else { w.count as i32 } as i16;
    let mut layer_info = count.to_be_bytes().to_vec();
    layer_info.extend(w.records);
    layer_info.extend(w.pixels);
    layer_info.resize(layer_info.len().next_multiple_of(2), 0);
    // 區段 = 圖層資訊的長度欄、內容,加上 4 位元組的全域遮罩長度。
    // 全域區塊:智慧型物件內嵌的檔案。
    let mut global = Vec::new();
    if let Some(linked) = input.extra.iter().find(|e| e.key == GLOBAL_KEY) {
        global.extend_from_slice(b"8BIMlnk2");
        push_length(&mut global, linked.data.len(), psb);
        global.extend_from_slice(&linked.data);
    }
    push_length(&mut out, layer_info.len() + if psb { 8 } else { 4 } + 4 + global.len(), psb);
    push_length(&mut out, layer_info.len(), psb);
    out.extend(layer_info);
    be32(&mut out, 0);
    out.extend(global);

    out.extend_from_slice(&1u16.to_be_bytes());
    let row = size.w as usize * s;
    let encoded: Vec<_> = planes.iter().map(|p| rle(p, row, psb)).collect();
    for (counts, _) in &encoded {
        out.extend_from_slice(counts);
    }
    for (_, data) in &encoded {
        out.extend_from_slice(data);
    }
    Ok(out)
}

impl FileFormat for PsdFormat {
    fn name(&self) -> &str {
        "psd"
    }

    fn extensions(&self) -> &[&str] {
        &["psd"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(b"8BPS")
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities { color_profiles: true, high_precision: true, metadata: true, layers: true, groups: true, masks: true, blend_modes: true, ..Default::default() }
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        decode(&read_all(source)?)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        sink.write_all(&save(input, false, options)?)?;
        Ok(())
    }
}

impl FileFormat for PsbFormat {
    fn name(&self) -> &str {
        "psb"
    }

    fn extensions(&self) -> &[&str] {
        &["psb"]
    }

    fn probe(&self, _header: &[u8]) -> bool {
        false
    }

    fn capabilities(&self) -> FormatCapabilities {
        PsdFormat.capabilities()
    }

    fn can_write(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, path_hint: Option<&Path>) -> Result<LoadedImage> {
        PsdFormat.load(source, path_hint)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        sink.write_all(&save(input, true, options)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 剪裁底層的混合模式與不透明度屬於整組;`clbl` 關掉時維持在底層上。
    #[test]
    fn the_clipping_base_mode_moves_to_the_group() {
        let layer = |clipped: bool| {
            let mut l = single_layer(Size { w: 1, h: 1 }, vec![0; 4], true, None, None).layers.remove(0);
            l.flags.clip_to_backdrop = clipped;
            l
        };
        for independent in [false, true] {
            let mut base = layer(false);
            (base.blend, base.opacity) = (BlendMode::Multiply, 0.5);
            if independent {
                base.extra.push(gimp_engine::extension::ExtraBlock { key: CLIP_INDEPENDENT.into(), data: Vec::new() });
            }
            let out = clipping_groups(vec![layer(true), base], false);
            let LoadedContent::Group(children) = &out[0].content else { panic!("a clipping group") };
            let expected = if independent { (BlendMode::Normal, 1.0, BlendMode::Multiply, 0.5) } else { (BlendMode::Multiply, 0.5, BlendMode::Normal, 1.0) };
            assert_eq!((out[0].blend, out[0].opacity, children[1].blend, children[1].opacity), expected, "independent: {independent}");
            assert!(children[1].extra.is_empty());
        }
    }

    /// 只有空圖層剪裁在穿透群組上:有像素的底層照舊穿透,沒有像素的(只有調整)隔離。
    #[test]
    fn an_empty_clipping_leaves_a_pass_through_base_passing_through() {
        let layer = |side: u32| single_layer(Size { w: side, h: side }, vec![0; (side * side * 4) as usize], true, None, None).layers.remove(0);
        for (pixels, expected) in [(1, BlendMode::PassThrough), (0, BlendMode::Normal)] {
            let mut clipped = layer(0);
            clipped.flags.clip_to_backdrop = true;
            let mut base = layer(0);
            (base.content, base.blend) = (LoadedContent::Group(vec![layer(pixels)]), BlendMode::PassThrough);
            let out = clipping_groups(vec![clipped, base], false);
            let LoadedContent::Group(children) = &out[0].content else { panic!("a clipping group") };
            assert_eq!(children[1].blend, expected, "pixels: {pixels}");
        }
    }

    /// 整組混合的剪裁底層,樣式畫在剪裁圖層之上;`clbl` 關閉的標記經過遮罩塑形仍有效。
    #[test]
    fn the_clipping_base_styles_move_to_the_group_unless_it_blends_alone() {
        let layer = || single_layer(Size { w: 1, h: 1 }, vec![0; 4], true, None, None).layers.remove(0);
        let shadow = || gimp_engine::extension::LoadedEffect { procedure: "gimp:drop-shadow".into(), args: Default::default(), enabled: true, opacity: 1.0, mode: None, mask: None, clip: true };
        for independent in [false, true] {
            let mut clipped = layer();
            clipped.flags.clip_to_backdrop = true;
            let mut base = layer();
            base.effects.push(shadow());
            base.mask = Some(PixelBuffer { size: Size { w: 1, h: 1 }, format: PixelFormat::GRAY8, data: vec![255] });
            base.mask_apply = true;
            if independent {
                base.extra.push(gimp_engine::extension::ExtraBlock { key: CLIP_INDEPENDENT.into(), data: Vec::new() });
            }
            let out = clipping_groups(vec![clipped, base], false);
            let LoadedContent::Group(children) = &out[0].content else { panic!("a clipping group") };
            assert_eq!((out[0].effects.len(), children[1].effects.len()), if independent { (0, 1) } else { (1, 0) }, "independent: {independent}");
        }
    }

    #[test]
    fn mask_density_and_feather_soften_the_mask() {
        // 濃度 128:全黑的遮罩透出一半;白的不變。
        let mut mask = vec![0, 255];
        soften_mask(&mut mask, 2, 1, (128, 0.0));
        assert_eq!(mask, [127, 255]);
        // 羽化讓黑白交界變成漸層,邊界夾住使兩端接近原值。
        let mut mask: Vec<u8> = (0..64).map(|x| if x < 32 { 0 } else { 255 }).collect();
        soften_mask(&mut mask, 64, 1, (255, 4.0));
        assert!(mask[0] == 0 && mask[63] == 255 && (100..156).contains(&mask[32]), "{mask:?}");
    }

    #[test]
    fn packbits_round_trips_runs_and_literals() {
        for row in [vec![5u8; 300], vec![1, 2, 3, 4, 4, 4, 4, 5], (0..200).collect(), vec![9], vec![7, 7]] {
            let mut packed = Vec::new();
            packbits(&row, &mut packed);
            let mut back = Vec::new();
            unpackbits(&packed, &mut back, row.len());
            assert_eq!(back, row);
        }
    }

    #[test]
    fn blend_keys_follow_the_gimp_table() {
        assert_eq!(mode_from(b"lum "), BlendMode::LchLightness);
        assert_eq!(mode_from(b"smud"), BlendMode::Exclusion);
        assert_eq!(mode_key(BlendMode::HsvValue), b"lum ");
        assert_eq!(mode_key(BlendMode::GrainMerge), b"norm");
        assert_eq!((mode_key(BlendMode::LegacyMultiply), mode_key(BlendMode::LegacyOverlay)), (b"mul ", b"sLit"));
        assert_eq!(mode_from(b"mul "), BlendMode::Multiply);
    }

    /// 沒有圖層的 PSB / PSD 標頭到圖層區段。
    fn head(version: u16, channels: u16, size: (u32, u32), mode: u16) -> Vec<u8> {
        let mut f = b"8BPS".to_vec();
        f.extend(version.to_be_bytes());
        f.extend([0; 6]);
        f.extend(channels.to_be_bytes());
        f.extend(size.1.to_be_bytes());
        f.extend(size.0.to_be_bytes());
        f.extend(8u16.to_be_bytes());
        f.extend(mode.to_be_bytes());
        f.extend([0; 8]);
        f
    }

    #[test]
    fn a_flat_cmyk_file_opens_as_rgb() {
        let mut f = head(1, 4, (2, 1), 4);
        f.extend([0; 4]);
        f.extend([0, 0]);
        // 存的是反值:第一個像素全部沒有墨(白),第二個只有滿的青墨。
        f.extend([255, 0, 255, 255, 255, 255, 255, 255]);
        let image = decode(&f).unwrap();
        let LoadedContent::Raster(b) = &image.layers[0].content else { panic!("expected a raster layer") };
        assert_eq!(b.data, [255, 255, 255, 255, 0, 255, 255, 255]);
    }

    #[test]
    fn a_psb_layer_with_wide_lengths_and_rle_is_read() {
        let mut record = Vec::new();
        for v in [0u32, 0, 1, 2] {
            record.extend(v.to_be_bytes());
        }
        record.extend(3u16.to_be_bytes());
        for id in 0..3i16 {
            record.extend(id.to_be_bytes());
            record.extend(8u64.to_be_bytes());
        }
        record.extend(b"8BIMnorm");
        record.extend([255, 0, 0, 0]);
        record.extend(12u32.to_be_bytes());
        record.extend([0; 8]);
        record.extend([1, b'a', 0, 0]);
        let mut info = 1u16.to_be_bytes().to_vec();
        info.extend(record);
        for value in [10u8, 20, 30] {
            // RLE:一列的長度是 32 位元,內容是「重複兩次」。
            info.extend([0, 1, 0, 0, 0, 2, 0xff, value]);
        }
        let mut f = head(2, 3, (2, 1), 3);
        f.extend((info.len() as u64 + 8).to_be_bytes());
        f.extend((info.len() as u64).to_be_bytes());
        f.extend(info);
        let image = decode(&f).unwrap();
        let LoadedContent::Raster(b) = &image.layers[0].content else { panic!("expected a raster layer") };
        assert_eq!((image.layers[0].name.as_str(), &b.data[..]), ("a", &[10, 20, 30, 255, 10, 20, 30, 255][..]));
    }

    #[test]
    fn a_16_bit_file_keeps_its_groups() {
        keeps_groups("psd");
    }

    #[test]
    fn a_psb_export_reads_back() {
        keeps_groups("psb");
    }

    fn keeps_groups(extension: &str) {
        use gimp_engine::command::LayerPosition;
        use gimp_engine::{BlendSpace, ColorSpace, Command, Engine, LayerKind, Rgba};
        let e = crate::MemEngine::new();
        let d = e
            .execute(Command::NewDocument { size: Size { w: 4, h: 4 }, format: PixelFormat::RGBA16, color_space: ColorSpace::SRGB, blend_space: BlendSpace::Linear, background: Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }), resolution: Default::default(), unit: Default::default(), icc_profile: None })
            .unwrap()
            .created_docs[0];
        let add = |name: &str, kind, at| e.execute(Command::AddLayer { doc: d, name: name.into(), kind, at }).unwrap().created_layers[0];
        let g = add("Set", LayerKind::Group, LayerPosition::Top);
        let inner = add("Inner", LayerKind::Raster, LayerPosition::IntoGroup(g));
        e.execute(Command::Fill { doc: d, layer: inner, color: Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 } }).unwrap();
        let path = std::env::temp_dir().join(format!("gimp-rust-psd-group-{}.{extension}", std::process::id()));
        e.execute(Command::ExportImage { doc: d, path: path.clone(), format: None, options: vec![] }).unwrap();
        let reopened = e.execute(Command::OpenDocument { path: path.clone() }).unwrap().created_docs[0];
        assert_eq!(std::fs::read(&path).unwrap()[5], if extension == "psb" { 2 } else { 1 });
        std::fs::remove_file(path).unwrap();
        let info = e.document(reopened).unwrap();
        assert_eq!(info.format.precision, Precision::U16);
        assert_eq!((info.layers[0].name.as_str(), info.layers[0].kind.clone()), ("Set", LayerKind::Group));
        assert_eq!(info.layers[0].children.len(), 1);
        assert_eq!(e.flatten(reopened).unwrap().data, e.flatten(d).unwrap().data);
    }
}

