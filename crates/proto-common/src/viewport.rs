/// 螢幕座標 = 影像座標 * zoom + pan(皆為邏輯像素)。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self { zoom: 1.0, pan_x: 0.0, pan_y: 0.0 }
    }
}

impl Viewport {
    pub const MIN_ZOOM: f32 = 0.02;
    pub const MAX_ZOOM: f32 = 64.0;

    /// 讓整張影像置中並完整顯示。
    pub fn fit(img_w: f32, img_h: f32, view_w: f32, view_h: f32) -> Self {
        let zoom = (view_w / img_w).min(view_h / img_h).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        Self {
            zoom,
            pan_x: (view_w - img_w * zoom) * 0.5,
            pan_y: (view_h - img_h * zoom) * 0.5,
        }
    }

    /// 以螢幕點 (cx, cy) 為錨點縮放,錨點下的影像位置不變。
    pub fn zoom_at(&mut self, cx: f32, cy: f32, factor: f32) {
        let new_zoom = (self.zoom * factor).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        let f = new_zoom / self.zoom;
        self.pan_x = cx - (cx - self.pan_x) * f;
        self.pan_y = cy - (cy - self.pan_y) * f;
        self.zoom = new_zoom;
    }

    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        self.pan_x += dx;
        self.pan_y += dy;
    }

    pub fn screen_to_image(&self, sx: f32, sy: f32) -> (f32, f32) {
        ((sx - self.pan_x) / self.zoom, (sy - self.pan_y) / self.zoom)
    }

    /// 目前縮放比例該用哪一層 mip(0 = 原圖;zoom<0.5 → 1;zoom<0.25 → 2 …)。
    pub fn mip_level(&self, max_level: usize) -> usize {
        if self.zoom >= 1.0 {
            return 0;
        }
        (((1.0 / self.zoom).log2().floor()) as usize).min(max_level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keeps_anchor_fixed() {
        let mut v = Viewport { zoom: 1.0, pan_x: 30.0, pan_y: -10.0 };
        let before = v.screen_to_image(200.0, 150.0);
        v.zoom_at(200.0, 150.0, 2.5);
        let after = v.screen_to_image(200.0, 150.0);
        assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
    }

    #[test]
    fn mip_level_follows_zoom() {
        let mut v = Viewport::default();
        assert_eq!(v.mip_level(5), 0);
        v.zoom = 0.49;
        assert_eq!(v.mip_level(5), 1);
        v.zoom = 0.1;
        assert_eq!(v.mip_level(5), 3);
        v.zoom = 0.01;
        assert_eq!(v.mip_level(5), 5);
    }
}
