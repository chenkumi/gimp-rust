//! 列印用的像素:合成結果疊在白紙上的 8 位元 BGRX(Windows DIB 的位元組順序)。

use gimp_engine::{DocId, Result};

use crate::MemEngine;

pub struct PrintImage {
    pub width: u32,
    pub height: u32,
    /// 每像素 4 位元組,列由上到下。
    pub bgrx: Vec<u8>,
    /// 每英吋像素。
    pub resolution: (f64, f64),
}

impl MemEngine {
    pub fn print_image(&self, doc: DocId) -> Result<PrintImage> {
        let st = self.inner.slot(doc)?.core.lock().unwrap().state().clone();
        let flat = crate::flatten(&st);
        let (width, height) = (flat.size.w, flat.size.h);
        let bpp = flat.data.len() / (width as usize * height as usize).max(1);
        let bgrx = flat
            .data
            .chunks_exact(bpp)
            .flat_map(|p| {
                let [r, g, b, a] = std::array::from_fn(|c| match bpp {
                    4 => p[c] as f32 / 255.0,
                    8 => u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]) as f32 / 65535.0,
                    _ => {
                        let v = f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
                        if c < 3 { crate::fcomp::encode(v) } else { v }
                    }
                });
                let over_white = |v: f32| ((v * a + (1.0 - a)).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                [over_white(b), over_white(g), over_white(r), 0]
            })
            .collect();
        Ok(PrintImage { width, height, bgrx, resolution: (st.resolution.x, st.resolution.y) })
    }
}
