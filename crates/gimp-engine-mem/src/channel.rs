//! 自訂通道(`GimpChannel`,Select > Save to Channel):影像裡一份命名的 8 位元遮罩,內容就是一份選取範圍。
//!
//! 未對齊:GIMP 的通道還有顏色、不透明度、可見性(在畫布上疊色顯示)、鎖定與 Quick Mask;這裡只有名稱與值,
//! 不顯示在畫布上。通道一律存成 8 位元(16 位元 / 浮點文件的通道在 XCF 裡也寫成對應精度,值由 8 位元擴展)。

use std::sync::Arc;

use gimp_engine::extension::PixelBuffer;
use gimp_engine::{ChannelId, ChannelInfo, Rect, Size};

use crate::selection::Selection;

#[derive(Clone)]
pub struct Channel {
    pub id: ChannelId,
    pub name: String,
    /// `None` = 全黑(沒有任何選取程度)。
    pub mask: Option<Arc<Selection>>,
}

impl Channel {
    pub fn info(&self) -> ChannelInfo {
        ChannelInfo { id: self.id, name: self.name.clone() }
    }
}

pub fn next_id(channels: &[Channel]) -> ChannelId {
    ChannelId(channels.iter().map(|c| c.id.0).max().map_or(1, |m| m + 1))
}

/// 通道的整張 8 位元灰階(存檔用)。
pub fn pixels(size: Size, channel: &Channel) -> PixelBuffer {
    let mut data = vec![0u8; size.w as usize * size.h as usize];
    if let Some(m) = &channel.mask {
        m.fill_mask(Rect::new(0, 0, size.w, size.h), &mut data);
    }
    PixelBuffer { size, format: gimp_engine::PixelFormat::GRAY8, data }
}

/// 載入的 `GRAY8` 通道;全 0 = 沒有遮罩。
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
