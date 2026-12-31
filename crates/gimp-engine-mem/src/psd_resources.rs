// SPDX-License-Identifier: GPL-3.0-or-later
//! PSD 的影像層級資料:通道(名稱、顏色、像素)、參考線、顯示單位、作用中圖層與 EXIF / XMP / IPTC。
//! 依 `plug-ins/file-psd` 的 `psd-image-res-load.c`(`load_resource_1005` 起)、`psd-load.c` 的 `add_merged_image`
//! 與 `psd-export.c` 的 `save_resources`。
//!
//! 和 GIMP 不同:
//! - `Transparency` 這個名稱只在清單第一項真的是它時才略過(GIMP 只要有透明就略過第一項);
//! - GIMP 不讀 EXIF / XMP,匯出中繼資料走 exiv2;這裡沿用其他格式的原樣保留(`metadata.rs`)。

use gimp_engine::extension::{ExtraBlock, LoadedChannel, PixelBuffer};
use gimp_engine::{AlphaMode, ColorModel, DocumentInfo, Orientation, PixelFormat, Precision, Rgba, Size, Unit};

use crate::{exif, metadata};

/// 通道顏色沒有記錄時的預設(GIMP:紅、50%)。
const DEFAULT_COLOR: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.5 };

/// 讀進來、要到之後才用得到的資源。
#[derive(Default)]
pub(crate) struct Resources {
    names: Vec<String>,
    unicode: Vec<String>,
    colors: Vec<Rgba>,
    /// 1077 比舊的 1007 優先。
    new_colors: bool,
    pub unit: Option<Unit>,
    pub guides: Vec<(Orientation, i32)>,
    /// 作用中圖層在圖層紀錄裡的索引(由下往上)。
    pub active: Option<usize>,
    pub extra: Vec<ExtraBlock>,
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// `DisplayInfo`:色彩空間、4 個分量、不透明度(0..100)。
fn display_color(d: &[u8]) -> Option<Rgba> {
    let v = |i: usize| Some(f32::from(u16_at(d, 2 + i * 2)?) / 65535.0);
    let (a, b, c, k) = (v(0)?, v(1)?, v(2)?, v(3)?);
    let [r, g, b] = match u16_at(d, 0)? {
        0 => [a, b, c],
        1 => {
            let f = |n: f32| {
                let h = (n + a * 6.0) % 6.0;
                c - c * b * h.min(4.0 - h).clamp(0.0, 1.0)
            };
            [f(5.0), f(3.0), f(1.0)]
        }
        // 檔案存的是 1 - 墨量。
        2 => [a * k, b * k, c * k],
        8 => [(f32::from(u16_at(d, 2)?) / 10000.0).min(1.0); 3],
        _ => [1.0, 0.0, 0.0],
    };
    Some(Rgba { r, g, b, a: (f32::from(u16_at(d, 10)?) / 100.0).clamp(0.0, 1.0) })
}

impl Resources {
    pub fn read(&mut self, id: u16, body: &[u8]) {
        match id {
            // 顯示單位:2 = 公分。GIMP 開成公釐。
            1005 => {
                self.unit = u16_at(body, 4).map(|v| if v == 2 { Unit::Millimeter } else { Unit::Inch });
            }
            1006 => {
                let mut at = 0;
                while let Some(&n) = body.get(at) {
                    let Some(name) = body.get(at + 1..at + 1 + n as usize) else { break };
                    self.names.push(String::from_utf8_lossy(name).into_owned());
                    at += 1 + n as usize;
                }
            }
            1045 => {
                let mut at = 0;
                while let Some(n) = u32_at(body, at) {
                    let Some(units) = (n as usize).checked_mul(2).and_then(|len| body.get(at + 4..(at + 4).checked_add(len)?)) else { break };
                    let units: Vec<u16> = units.chunks_exact(2).map(|u| u16::from_be_bytes([u[0], u[1]])).collect();
                    self.unicode.push(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned());
                    at += 4 + units.len() * 2;
                }
            }
            1007 if !self.new_colors => self.colors = body.chunks_exact(14).filter_map(display_color).collect(),
            1077 => {
                self.new_colors = true;
                self.colors = body.get(4..).unwrap_or_default().chunks_exact(13).filter_map(display_color).collect();
            }
            1024 => self.active = u16_at(body, 0).map(usize::from),
            1032 => {
                let count = u32_at(body, 12).unwrap_or(0) as usize;
                self.guides = body
                    .get(16..)
                    .unwrap_or_default()
                    .chunks_exact(5)
                    .take(count)
                    .filter_map(|g| {
                        let position = i32::from_be_bytes([g[0], g[1], g[2], g[3]]) / 32;
                        // PSD:0 = 垂直、1 = 水平。
                        let orientation = if g[4] == 0 { Orientation::Vertical } else { Orientation::Horizontal };
                        (position >= 0).then_some((orientation, position))
                    })
                    .collect();
            }
            1028 => self.keep(metadata::IPTC, exif::resources(body)),
            1058 => {
                if let Some(data) = exif::block(body) {
                    self.keep(metadata::EXIF, data);
                }
            }
            1060 => self.keep(metadata::XMP, body.to_vec()),
            _ => {}
        }
    }

    /// 名稱清單第一項是合併影像的透明色版(只有合併影像的檔案靠它分辨)。
    pub fn has_transparency(&self) -> bool {
        let names = if self.unicode.is_empty() { &self.names } else { &self.unicode };
        names.first().is_some_and(|n| n == "Transparency")
    }

    fn keep(&mut self, key: &str, data: Vec<u8>) {
        self.extra.push(ExtraBlock { key: key.to_owned(), data });
    }

    /// 合併影像裡顏色(與透明)之後的色版。`planes` 是各色版的位元組(大端),`bytes` 是每個樣本的位元組數。
    pub fn channels<'a>(&self, size: Size, planes: impl Iterator<Item = &'a [u8]>, bytes: usize, transparency: bool) -> Vec<LoadedChannel> {
        let names = if self.unicode.is_empty() { &self.names } else { &self.unicode };
        // 透明色版在名稱與顏色清單裡也佔第一項。
        let offset = usize::from(transparency && names.first().is_some_and(|n| n == "Transparency"));
        planes
            .enumerate()
            .map(|(i, plane)| {
                let (precision, data) = match bytes {
                    2 => (Precision::U16, plane.chunks_exact(2).flat_map(|v| [v[1], v[0]]).collect()),
                    4 => (
                        Precision::U16,
                        plane.chunks_exact(4).flat_map(|v| ((f32::from_be_bytes([v[0], v[1], v[2], v[3]]).clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes()).collect(),
                    ),
                    _ => (Precision::U8, plane.to_vec()),
                };
                LoadedChannel {
                    name: names.get(offset + i).cloned().unwrap_or_else(|| format!("Alpha {}", i + 1)),
                    mask: PixelBuffer { size, format: PixelFormat::new(ColorModel::Gray, precision, AlphaMode::None), data },
                    color: self.colors.get(offset + i).copied().unwrap_or(DEFAULT_COLOR),
                    visible: false,
                    show_masked: false,
                    color_tag: 0,
                    lock_pixels: false,
                    lock_position: false,
                    active: false,
                }
            })
            .collect()
    }
}

/// 通道名稱(1006、1045)與顏色(1077)。`transparency`:合併影像有透明色版,清單第一項是它。
/// 通道 ID 另寫進 1053。
pub(crate) fn channel_resources(info: &DocumentInfo, transparency: bool, mut put: impl FnMut(u16, &[u8])) {
    if info.channels.is_empty() && !transparency {
        return;
    }
    let first = transparency.then_some(("Transparency", DEFAULT_COLOR, 0u64));
    let list: Vec<(&str, Rgba, u64)> = first.into_iter().chain(info.channels.iter().map(|c| (c.name.as_str(), c.color, c.id.0))).collect();
    let (mut names, mut unicode, mut display, mut ids) = (Vec::new(), Vec::new(), 1u32.to_be_bytes().to_vec(), Vec::new());
    for (name, color, id) in list {
        let latin: Vec<u8> = name.chars().take(255).map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect();
        names.push(latin.len() as u8);
        names.extend(latin);
        let units: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unicode.extend((units.len() as u32).to_be_bytes());
        unicode.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        display.extend(0u16.to_be_bytes());
        for v in [color.r, color.g, color.b, 0.0] {
            display.extend(((v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_be_bytes());
        }
        display.extend(((color.a.clamp(0.0, 1.0) * 100.0 + 0.5) as u16).to_be_bytes());
        // GIMP 一律寫 1(顏色蓋在遮住的區域)。
        display.push(1);
        if id != 0 {
            ids.extend((id as u32).to_be_bytes());
        }
    }
    put(1006, &names);
    put(1045, &unicode);
    put(1077, &display);
    if !ids.is_empty() {
        put(1053, &ids);
    }
}

/// 參考線(1032)與中繼資料。
pub(crate) fn other_resources(info: &DocumentInfo, extra: &[ExtraBlock], mut put: impl FnMut(u16, &[u8])) {
    if !info.guides.is_empty() {
        let mut body = Vec::new();
        for v in [1u32, 576, 576, info.guides.len() as u32] {
            body.extend(v.to_be_bytes());
        }
        for g in &info.guides {
            body.extend(g.position.saturating_mul(32).to_be_bytes());
            body.push(u8::from(g.orientation == Orientation::Horizontal));
        }
        put(1032, &body);
    }
    for block in extra {
        match block.key.as_str() {
            metadata::IPTC => {
                if let Some(iim) = exif::iim(&block.data) {
                    put(1028, iim);
                }
            }
            metadata::EXIF => put(1058, &block.data),
            metadata::XMP => put(1060, &block.data),
            _ => {}
        }
    }
}
