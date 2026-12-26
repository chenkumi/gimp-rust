//! 自訂通道(`GimpChannel`,Select > Save to Channel):影像裡一份命名的 8 位元遮罩,內容就是一份選取範圍。
//!
//! 疊色顯示(`gimp_channel_get_node`):顏色 × 遮罩值疊在畫布上,`show_masked` 時用反相的遮罩值;顏色的 Alpha 就是不透明度。
//! 只疊在顯示分塊上,匯出與 `flatten` 不含通道(GIMP 的匯出是合併可見圖層,同樣不含)。
//!
//! 未對齊:沒有鎖定、顏色標籤;疊色在輸出的 sRGB 值上混合(GIMP 在影像的混合空間);通道一律存成 8 位元
//! (16 位元 / 浮點文件的通道在 XCF 裡也寫成對應精度,值由 8 位元擴展)。

use std::sync::Arc;

use gimp_engine::extension::PixelBuffer;
use gimp_engine::{ChannelId, ChannelInfo, Rect, Rgba, Size};

use crate::selection::Selection;

#[derive(Clone)]
pub struct Channel {
    pub id: ChannelId,
    pub name: String,
    /// `None` = 全黑(沒有任何選取程度)。
    pub mask: Option<Arc<Selection>>,
    pub color: Rgba,
    pub visible: bool,
    pub show_masked: bool,
    pub color_tag: u8,
    pub lock_pixels: bool,
    pub lock_position: bool,
    /// 開檔讀到的高位元資料(見 [`Fine`])。
    pub fine: Option<Arc<Fine>>,
    /// 顯示成遮罩本身的灰階(不透明),不疊色。只用於前景選取的預覽,不存檔。
    pub grayscale: bool,
}

/// 通道在遮罩裡只有 8 位元;高位元 XCF 讀入的原資料另外留著,通道沒被改過(`mask` 還是同一個物件)就原樣存回去。
pub struct Fine {
    data: PixelBuffer,
    of: Option<Arc<Selection>>,
}

/// 存下來的選取範圍的預設屬性(`gimp_channel_init` 的黑色,`select_save_cmd_callback`:預設不可見;
/// 複製自選取遮罩所以 `show_masked` 為真)。
pub const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
/// Quick Mask 的預設顏色:紅色、50%(`gimp_image_init`)。
pub const QUICK_MASK_COLOR: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 0.5 };
pub const QUICK_MASK_NAME: &str = "Quick Mask";

impl Channel {
    pub fn saved(id: ChannelId, name: String, mask: Option<Arc<Selection>>) -> Self {
        Channel { id, name, mask, color: BLACK, visible: false, show_masked: true, color_tag: 0, lock_pixels: false, lock_position: false, fine: None, grayscale: false }
    }
}

impl Channel {
    pub fn info(&self) -> ChannelInfo {
        ChannelInfo { id: self.id, name: self.name.clone(), color: self.color, visible: self.visible, show_masked: self.show_masked, color_tag: self.color_tag, lock_pixels: self.lock_pixels, lock_position: self.lock_position }
    }
}

pub fn next_id(channels: &[Channel]) -> ChannelId {
    ChannelId(channels.iter().map(|c| c.id.0).max().map_or(1, |m| m + 1))
}

/// 通道的整張 8 位元灰階(存檔用)。
pub fn pixels(size: Size, channel: &Channel) -> PixelBuffer {
    let unchanged = |f: &&Arc<Fine>| f.data.size == size && f.of.as_ref().map(Arc::as_ptr) == channel.mask.as_ref().map(Arc::as_ptr);
    if let Some(f) = channel.fine.as_ref().filter(unchanged) {
        return f.data.clone();
    }
    let mut data = vec![0u8; size.w as usize * size.h as usize];
    if let Some(m) = &channel.mask {
        m.fill_mask(Rect::new(0, 0, size.w, size.h), &mut data);
    }
    PixelBuffer { size, format: gimp_engine::PixelFormat::GRAY8, data }
}

/// 載入的灰階通道:遮罩(8 位元;全 0 = 沒有),與高位元時要保留的原資料。
pub fn loaded(buf: &PixelBuffer) -> (Option<Arc<Selection>>, Option<Arc<Fine>>) {
    let mask = from_pixels(&PixelBuffer { size: buf.size, format: gimp_engine::PixelFormat::GRAY8, data: crate::layermask::gray8(buf) });
    let fine = (buf.format.precision != gimp_engine::Precision::U8).then(|| Arc::new(Fine { data: buf.clone(), of: mask.clone() }));
    (mask, fine)
}

/// `GRAY8` 緩衝區換成遮罩;全 0 = 沒有遮罩。
pub fn from_pixels(buf: &PixelBuffer) -> Option<Arc<Selection>> {
    let w = buf.size.w as usize;
    Selection::from_rows(buf.size, Rect::new(0, 0, buf.size.w, buf.size.h), |y, x0, row| {
        let at = y as usize * w + x0 as usize;
        row.copy_from_slice(&buf.data[at..at + row.len()]);
    })
    .map(Arc::new)
}

/// 影像大小改變(裁切、翻轉、旋轉)時,通道跟著選取範圍一起映射。
pub fn map_all(channels: &mut [Channel], mut f: impl FnMut(&Selection) -> Option<Selection>) {
    for c in channels {
        c.mask = c.mask.as_deref().and_then(&mut f).map(Arc::new);
    }
}

/// 通道值設成 `value`(受選取範圍限制,選取值當權重);回傳新的遮罩。
pub fn filled(size: Size, channel: &Channel, value: u8, selection: Option<&Selection>) -> Option<Arc<Selection>> {
    let full = Rect::new(0, 0, size.w, size.h);
    let mut old = vec![0u8; size.w as usize];
    let mut weight = vec![255u8; size.w as usize];
    Selection::from_rows(size, full, |y, x0, row| {
        let r = Rect::new(x0, y, row.len() as u32, 1);
        match &channel.mask {
            Some(m) => m.fill_mask(r, &mut old[..row.len()]),
            None => old[..row.len()].fill(0),
        }
        if let Some(s) = selection {
            s.fill_mask(r, &mut weight[..row.len()]);
        }
        for (i, d) in row.iter_mut().enumerate() {
            let w = weight[i] as u32;
            *d = ((old[i] as u32 * (255 - w) + value as u32 * w + 127) / 255) as u8;
        }
    })
    .map(Arc::new)
}

/// 筆劃用的替身圖層(與影像同大的 RGBA8,R = G = B = 通道值,見 `layermask::stand_in`)。
pub fn stand_in(size: Size, channel: &Channel) -> crate::state::Layer {
    use crate::state::{Layer, TileData, STORE_TILE};
    let mut layer = Layer::new(gimp_engine::LayerId(0), "channel".into(), size);
    let t = STORE_TILE as i32;
    for c in Layer::coords_in(layer.local_rect()) {
        let tr = Layer::tile_rect(c);
        let mut vals = vec![0u8; (t * t) as usize];
        let part = Rect::new(tr.x, tr.y, tr.w.min(size.w.saturating_sub(tr.x as u32)), tr.h.min(size.h.saturating_sub(tr.y as u32)));
        if let Some(m) = &channel.mask {
            let mut row = vec![0u8; part.w as usize];
            for y in part.y..part.y + part.h as i32 {
                m.fill_mask(Rect::new(part.x, y, part.w, 1), &mut row);
                let at = ((y - tr.y) * t) as usize;
                vals[at..at + row.len()].copy_from_slice(&row);
            }
        }
        let tile: Vec<u8> = vals.iter().flat_map(|&v| [v, v, v, 255]).collect();
        layer.tiles.insert(c, TileData::from(tile));
    }
    layer
}

/// 把替身圖層在 `area` 內的分塊寫回通道。
pub fn sync(size: Size, channel: &mut Channel, stand_in: &crate::state::Layer, area: Rect) {
    let updates: Vec<_> = crate::state::Layer::coords_in(area)
        .filter_map(|c| stand_in.tiles.get(&c).map(|t| (c, t.chunks_exact(4).map(|p| p[0]).collect::<Vec<u8>>())))
        .collect();
    channel.mask = Selection::with_tiles(channel.mask.as_deref(), size, updates).map(Arc::new);
}

/// 把可見的通道疊在一個第 0 層顯示分塊上(BGRA8 預乘)。清單中靠前的通道在上面。
/// 沒有可見通道時不動(不複製)。
pub fn overlay_tile(st: &crate::state::State, tx: u32, ty: u32, composed: &mut crate::composite::Composed) {
    if !st.channels.iter().any(|c| c.visible && c.color.a > 0.0) {
        return;
    }
    let Some(out) = Arc::get_mut(&mut composed.bgra) else { return };
    let region = Rect::new((tx * crate::composite::DISPLAY_TILE) as i32, (ty * crate::composite::DISPLAY_TILE) as i32, composed.w, composed.h);
    let mut values = vec![0u8; (composed.w * composed.h) as usize];
    for c in st.channels.iter().rev().filter(|c| c.visible && c.color.a > 0.0) {
        match &c.mask {
            Some(m) => m.fill_mask(region, &mut values),
            None => values.fill(0),
        }
        let rgb = [c.color.r, c.color.g, c.color.b].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32);
        let alpha = (c.color.a.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        if c.grayscale {
            out.chunks_exact_mut(4).zip(values.iter()).for_each(|(px, &v)| px.copy_from_slice(&[v, v, v, 255]));
            continue;
        }
        for (px, &v) in out.chunks_exact_mut(4).zip(values.iter()) {
            let k = if c.show_masked { 255 - v as u32 } else { v as u32 };
            let a = (alpha * k + 127) / 255;
            if a == 0 {
                continue;
            }
            // 預乘的來源 = 顏色 × a;結果 = 目的 × (1 − a) + 來源。
            for (i, &ch) in [rgb[2], rgb[1], rgb[0]].iter().enumerate() {
                px[i] = ((px[i] as u32 * (255 - a) + ch * a + 127) / 255) as u8;
            }
            px[3] = ((px[3] as u32 * (255 - a) + 255 * a + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 高位元讀入的通道沒改過就原樣寫出;遮罩換掉之後只剩 8 位元。
    #[test]
    fn a_wide_channel_keeps_its_data_until_it_changes() {
        let size = Size { w: 4, h: 1 };
        let wide = PixelBuffer { size, format: crate::layermask::gray_format(2), data: [30000u16, 30001, 30002, 30003].into_iter().flat_map(u16::to_le_bytes).collect() };
        let (mask, fine) = loaded(&wide);
        let mut channel = Channel::saved(ChannelId(1), "ramp".into(), mask);
        channel.fine = fine;
        assert!(pixels(size, &channel).data == wide.data, "untouched channel");
        channel.mask = from_pixels(&PixelBuffer { size, format: gimp_engine::PixelFormat::GRAY8, data: vec![117; 4] });
        assert_eq!(pixels(size, &channel).data, vec![117; 4]);
    }
}
