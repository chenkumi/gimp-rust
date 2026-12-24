//! 檔案 › 新增:內建尺寸範本與「填入」。
//!
//! 範本表逐項取自 GIMP 的 `etc/templaterc`(GPL-3.0-or-later;43 個,全是 RGB、填背景色、X 與 Y 解析度相同);
//! 名稱沿用 GIMP 的原名。類別不在 `templaterc` 裡,依 GIMP 新增影像對話方塊的範本順序分組。
//! 「填入」對應 `GimpFillType` 去掉圖樣的五種(`app/core/gimp-utils.c` 的 `gimp_get_fill_params`);圖樣要等引擎有圖樣再做。

use gimp_engine::{Rgba, Unit};

/// 一個尺寸範本。`size` 是像素,`unit` 是套用範本後寬高欄位顯示的單位。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Template {
    pub name: &'static str,
    pub category: &'static str,
    pub size: (u32, u32),
    pub unit: Unit,
    pub ppi: f64,
}

/// 類別,依範本表的順序。
pub const CATEGORIES: [&str; 10] = [
    "A series",
    "B series",
    "US paper",
    "Business card",
    "Toilet paper",
    "CD cover",
    "Web avatar and icon",
    "Web banner",
    "Display",
    "Phone",
];

pub const TEMPLATES: [Template; 43] = [
    Template { name: "A0 (300 ppi)", category: "A series", size: (9933, 14043), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "A1 (300 ppi)", category: "A series", size: (7016, 9933), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "A2 (300 ppi)", category: "A series", size: (4960, 7016), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "A3 (300 ppi)", category: "A series", size: (3508, 4960), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "A4 (300 ppi)", category: "A series", size: (2480, 3508), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "A5 (300 ppi)", category: "A series", size: (1748, 2480), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "A6 (300 ppi)", category: "A series", size: (1240, 1748), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "A7 (300 ppi)", category: "A series", size: (874, 1240), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "B4 (300 ppi)", category: "B series", size: (2953, 4169), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "B5 (300 ppi)", category: "B series", size: (2079, 2953), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "B5-Japan (300 ppi)", category: "B series", size: (2150, 3035), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "US Letter (300 ppi)", category: "US paper", size: (2550, 3300), unit: Unit::Inch, ppi: 300.0 },
    Template { name: "US Legal (300 ppi)", category: "US paper", size: (2550, 4200), unit: Unit::Inch, ppi: 300.0 },
    Template { name: "88.9×50.8 US Business Card", category: "Business card", size: (1050, 600), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "85×55 Western Europe Business Card", category: "Business card", size: (1004, 650), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "90×50 Eastern Europe Business Card", category: "Business card", size: (1063, 591), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "90×55 Business Card (AU, IN etc.)", category: "Business card", size: (1063, 650), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "Toilet paper (US, 300 ppi)", category: "Toilet paper", size: (1350, 1350), unit: Unit::Inch, ppi: 300.0 },
    Template { name: "CD cover (300 ppi)", category: "CD cover", size: (1417, 1417), unit: Unit::Millimeter, ppi: 300.0 },
    Template { name: "Web profile / avatar / icon 512×512", category: "Web avatar and icon", size: (512, 512), unit: Unit::Pixel, ppi: 150.0 },
    Template { name: "Web banner leaderboard 728×90", category: "Web banner", size: (728, 90), unit: Unit::Pixel, ppi: 72.0 },
    Template { name: "Web banner half page 300×600", category: "Web banner", size: (300, 600), unit: Unit::Pixel, ppi: 72.0 },
    Template { name: "Web banner medium rectangle 300×250", category: "Web banner", size: (300, 250), unit: Unit::Pixel, ppi: 72.0 },
    Template { name: "Web banner wide skyscraper 160×600", category: "Web banner", size: (160, 600), unit: Unit::Pixel, ppi: 72.0 },
    Template { name: "Web banner mobile leaderboard 320×50", category: "Web banner", size: (320, 50), unit: Unit::Pixel, ppi: 72.0 },
    Template { name: "Display - 4:3 - 1024×768 (XGA)", category: "Display", size: (1024, 768), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 4:3 - 1152×864 (XGA+)", category: "Display", size: (1152, 864), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 4:3 - 1600×1200 (UXGA)", category: "Display", size: (1600, 1200), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 4:3 - 2048×1536 (QXGA)", category: "Display", size: (2048, 1536), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 16:10 - 1680×1050 (WSXGA+)", category: "Display", size: (1680, 1050), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 16:10 - 1920×1200 (WUXGA)", category: "Display", size: (1920, 1200), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 16:10 - 2560×1600 (WQXGA)", category: "Display", size: (2560, 1600), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 16:10 - 3840×2400 (WQUXGA)", category: "Display", size: (3840, 2400), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 16:9 - 1280×720 (HD 720p)", category: "Display", size: (1280, 720), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 16:9 - 1920×1080 (Full HD 1080p)", category: "Display", size: (1920, 1080), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 16:9 - 3840×2160 (4K UHD)", category: "Display", size: (3840, 2160), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 16:9 - 7680×4320 (8K UHD)", category: "Display", size: (7680, 4320), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 17:9 - 2048×1080 (DCI 2K)", category: "Display", size: (2048, 1080), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Display - 17:9 - 4096×2160 (DCI 4K)", category: "Display", size: (4096, 2160), unit: Unit::Pixel, ppi: 300.0 },
    Template { name: "Phone - 18.5:9 - 1440×2960", category: "Phone", size: (1440, 2960), unit: Unit::Pixel, ppi: 500.0 },
    Template { name: "Phone - 19:9 - 1440×3040", category: "Phone", size: (1440, 3040), unit: Unit::Pixel, ppi: 500.0 },
    Template { name: "Phone - 19.5:9 - 1440×3120", category: "Phone", size: (1440, 3120), unit: Unit::Pixel, ppi: 500.0 },
    Template { name: "Phone - 20:9 - 1440×3200", category: "Phone", size: (1440, 3200), unit: Unit::Pixel, ppi: 500.0 },
];

/// 新影像的填入(`GimpFillType` 的前景色、背景色、CIELAB 中灰、白、透明)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fill {
    Foreground,
    /// GIMP 範本與對話方塊的預設。
    #[default]
    Background,
    MiddleGray,
    White,
    Transparent,
    /// `GIMP_FILL_PATTERN`:以目前的圖樣鋪滿(文件建立後由 `Intent::FillWithPattern` 填)。
    Pattern,
}

impl Fill {
    pub const ALL: [Fill; 6] = [Fill::Foreground, Fill::Background, Fill::MiddleGray, Fill::White, Fill::Transparent, Fill::Pattern];

    pub fn label(self) -> &'static str {
        match self {
            Fill::Foreground => "Foreground color",
            Fill::Background => "Background color",
            Fill::MiddleGray => "Middle gray (CIELAB)",
            Fill::White => "White",
            Fill::Transparent => "Transparent",
            Fill::Pattern => "Pattern",
        }
    }

    /// 背景圖層的填色;`None` = 透明(不配置分塊)。
    pub fn color(self, foreground: Rgba, background: Rgba) -> Option<Rgba> {
        match self {
            Fill::Foreground => Some(foreground),
            Fill::Background => Some(background),
            Fill::MiddleGray => Some(middle_gray()),
            // 圖樣之前先鋪白,背景圖層才沒有透明度(同 GIMP 的背景圖層)。
            Fill::White | Fill::Pattern => Some(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
            Fill::Transparent => None,
        }
    }
}

/// CIE L*a*b* (50, 0, 0) 的 sRGB 值(`gimp_get_fill_params` 的中灰):L*=50 的亮度 Y,再做 sRGB 編碼。
pub fn middle_gray() -> Rgba {
    let y = ((50.0f32 + 16.0) / 116.0).powi(3);
    let v = if y <= 0.003_130_8 { 12.92 * y } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 };
    Rgba { r: v, g: v, b: v, a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> Template {
        *TEMPLATES.iter().find(|t| t.name == name).unwrap()
    }

    #[test]
    fn the_table_is_gimps_43_templates_grouped_in_order() {
        assert_eq!(TEMPLATES.len(), 43);
        // 每個類別至少一個範本,且同類別的範本相連(對話方塊的選單依此分組)。
        let mut seen: Vec<&str> = Vec::new();
        for t in &TEMPLATES {
            if seen.last() != Some(&t.category) {
                assert!(!seen.contains(&t.category), "{} is split", t.category);
                seen.push(t.category);
            }
        }
        assert_eq!(seen, CATEGORIES);
    }

    #[test]
    fn templates_carry_gimps_numbers() {
        let a4 = named("A4 (300 ppi)");
        assert_eq!((a4.size, a4.unit, a4.ppi), ((2480, 3508), Unit::Millimeter, 300.0));
        let letter = named("US Letter (300 ppi)");
        assert_eq!((letter.size, letter.unit), ((2550, 3300), Unit::Inch));
        let banner = named("Web banner leaderboard 728×90");
        assert_eq!((banner.size, banner.unit, banner.ppi), ((728, 90), Unit::Pixel, 72.0));
        let phone = named("Phone - 20:9 - 1440×3200");
        assert_eq!((phone.size, phone.ppi), ((1440, 3200), 500.0));
        let avatar = named("Web profile / avatar / icon 512×512");
        assert_eq!((avatar.size, avatar.ppi), ((512, 512), 150.0));
    }

    #[test]
    fn middle_gray_is_cielab_50_in_srgb() {
        let g = middle_gray();
        assert_eq!((g.r * 255.0).round() as u8, 119);
        assert_eq!((g.r, g.g), (g.g, g.b));
    }

    #[test]
    fn fills_pick_their_colour() {
        let (fg, bg) = (Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
        assert_eq!(Fill::Foreground.color(fg, bg), Some(fg));
        assert_eq!(Fill::Background.color(fg, bg), Some(bg));
        assert_eq!(Fill::White.color(fg, bg).map(|c| c.r + c.g + c.b), Some(3.0));
        assert_eq!(Fill::Transparent.color(fg, bg), None);
        assert_eq!(Fill::default(), Fill::Background);
    }
}
