//! 線條圖示(24×24 格,`currentColor` 描邊,顏色跟著文字顏色)。
//! 暫用的自繪圖示:之後可整組換成正式圖示,只要改這個檔案。

use nsh_core::{element::ImageSrc, prelude::*};

fn body(name: &str) -> &'static str {
    match name {
        "crop" => r#"<path d="M7 3v14h14M3 7h14v14"/>"#,
        "move" => r#"<path d="M12 3v18M3 12h18M12 3l-3 3M12 3l3 3M12 21l-3-3M12 21l3-3M3 12l3-3M3 12l3 3M21 12l-3-3M21 12l-3 3"/>"#,
        "select-rect" => r#"<rect x="4" y="5" width="16" height="14" stroke-dasharray="3 2.5"/>"#,
        "select-scissors" => r#"<circle cx="6" cy="17" r="2.5"/><circle cx="12" cy="19" r="2.5"/><path d="M7.5 15 L18 4 M12 16.5 L12 4"/>"#,
        "select-free" => r#"<path d="M5 17 L8 6 L14 10 L19 5 L18 18 Z" stroke-dasharray="3 2.5"/>"#,
        "select-ellipse" => r#"<ellipse cx="12" cy="12" rx="8" ry="6.5" stroke-dasharray="3 2.5"/>"#,
        "select-fuzzy" => r#"<path d="M4 20l9-9M15 3v3M15 12v3M10 8h3M17 8h3M11.5 4.5l1.5 1.5M18.5 4.5L17 6"/>"#,
        "select-color" => r#"<path d="M12 3c3 4 6 7 6 10a6 6 0 0 1-12 0c0-3 3-6 6-10z"/>"#,
        "rotate" => r#"<path d="M20 12a8 8 0 1 1-3-6.2M20 4v5h-5"/>"#,
        "scale" => r#"<path d="M4 20l7-7M4 20v-6M4 20h6M20 4l-7 7M20 4v6M20 4h-6"/>"#,
        "warp" => r#"<path d="M3 9c3-4 6 4 9 0s6 4 9 0M3 15c3-4 6 4 9 0s6 4 9 0"/>"#,
        "flip" => r#"<path d="M12 3v18M8 7l-5 5 5 5zM16 7l5 5-5 5z"/>"#,
        "brush" => r#"<path d="M20 4l-9 9M9 13c-2.5 0-4 1.5-4 4 0 1.5-1 2.5-2 3 3 1 7 0 8-3 .5-1.5 0-3-2-4z"/>"#,
        "lock" => r#"<rect x="5" y="11" width="14" height="9"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>"#,
        "pencil" => r#"<path d="M4 20l1-4L16 5l3 3L8 19l-4 1zM14 7l3 3"/>"#,
        "eraser" => r#"<path d="M9 20h11M5 15l9-9 5 5-7 7H8zM9 11l5 5"/>"#,
        "bucket" => r#"<path d="M5 11l7-7 7 7-6 6a2 2 0 0 1-3 0zM4 11h15M20 15c1 1.5 1.5 2.5 1.5 3.5a1.5 1.5 0 0 1-3 0c0-1 .5-2 1.5-3.5z"/>"#,
        "text" => r#"<path d="M5 5h14M12 5v14M9 19h6"/>"#,
        "gradient" => r#"<path d="M3 5h18v14H3zM8 5v14M13 5v14M18 5v14"/>"#,
        "path" => r#"<path d="M4 19C6 9 10 5 12 5s6 4 8 14M12 5V2M4 19h.01M20 19h.01"/>"#,
        "clone" => r#"<path d="M9 4h6l-1 7h4v4H6v-4h4zM5 19h14"/>"#,
        "smudge" => r#"<path d="M9 11V5a2 2 0 014 0v6l5 1.5c1.2.4 2 1.4 1.7 2.7L18.5 20H11l-5-6c-.8-1 .7-2.4 1.8-1.4L9 14z"/>"#,
        "blur" => r#"<path d="M12 3c3.5 4.5 6 7.6 6 11a6 6 0 01-12 0c0-3.4 2.5-6.500 6-11z"/>"#,
        "dodge" => r#"<path d="M15 9a5 5 0 11-10 0 5 5 0 0110 0zM13.5 12.500L20 20"/>"#,
        "align" => r#"<path d="M5 3v18M8 7h11v4H8zM8 14h7v4H8z"/>"#,
        "airbrush" => r#"<path d="M9 11h6v10H9zM10 11V7h4v4M4 4h.01M5 8h.01M8 5h.01M4 12h.01"/>"#,
        "shape-line" => r#"<path d="M5 19L19 5"/>"#,
        "shape-rectangle" => r#"<path d="M4 6h16v12H4z"/>"#,
        "shape-ellipse" => r#"<ellipse cx="12" cy="12" rx="8" ry="6.5"/>"#,
        "shape-polygon" => r#"<path d="M12 3l8.500 6.2-3.2 10H6.7l-3.2-10z"/>"#,
        "shape-star" => r#"<path d="M12 3l2.6 5.8 6.4.6-4.8 4.2 1.4 6.3L12 16.6l-5.6 3.3 1.4-6.3L3 9.4l6.4-.6z"/>"#,
        "shape-spiral" => r#"<path d="M12 12c1-1.500 3-.5 2.500 1.500s-3.5 3-5 1-1-5.500 2-6.500 7 1 6.500 5-4 7-8 6.500"/>"#,
        "shape" => r#"<path d="M4 13h8v8H4zM16 3l5 9H11zM18 15a3 3 0 100 6 3 3 0 000-6z"/>"#,
        "unified" => r#"<path d="M5 5h14v14H5zM3 3h4v4H3zM17 3h4v4h-4zM3 17h4v4H3zM17 17h4v4h-4zM12 10v4M10 12h4"/>"#,
        "shear" => r#"<path d="M8 5h13l-5 14H3z"/>"#,
        "transform-3d" => r#"<path d="M12 3l8 4.5v9L12 21l-8-4.5v-9z"/><path d="M4 7.5l8 4.5 8-4.5M12 12v9"/>"#,
        "perspective" => r#"<path d="M7 5h10l4 14H3z"/>"#,
        "handle" => r#"<path d="M6 8a2 2 0 100-4 2 2 0 000 4zM18 8a2 2 0 100-4 2 2 0 000 4zM12 20a2 2 0 100-4 2 2 0 000 4zM8 6h8M7 8l4 8M17 8l-4 8"/>"#,
        "ink" => r#"<path d="M12 3l6 8-6 10-6-10zM12 13v8M12 11h.01"/>"#,
        "perspective-clone" => r#"<path d="M7 4h10l4 16H3zM9 13h6M12 10v6"/>"#,
        "seamless-clone" => r#"<path d="M4 8h9v9H4zM11 5h9v9h-4"/>"#,
        "select-foreground" => r#"<path d="M4 4h4M12 4h4M20 4v4M20 12v4M4 4v4M4 12v4M4 20h4M12 20h4M12 8a3 3 0 100 6 3 3 0 000-6zM7 18c1-3 9-3 10 0"/>"#,
        "n-point" => r#"<path d="M4 4h16v16H4zM4 12c5-3 11 3 16 0M12 4c-3 5 3 11 0 16M12 12h.01"/>"#,
        "cage" => r#"<path d="M6 4l14 3-3 13-13-4zM6 4h.01M20 7h.01M17 20h.01M4 16h.01"/>"#,
        "mypaint" => r#"<path d="M20 3c-4 2-9 7-11 10l3 3c3-2 8-7 8-13zM9 13c-3 0-4 2-4 4 0 1-1 2-2 3 4 1 9 0 9-4"/>"#,
        "heal" => r#"<path d="M14 4l6 6-10 10-6-6zM10 8l6 6M11 12h.01M13 10h.01M13 14h.01M15 12h.01"/>"#,
        "picker" => r#"<path d="M15 4l5 5-3 1-1-1-8 8v2H5v-2l8-8-1-1zM13 8l3 3"/>"#,
        "hand" => r#"<path d="M6 13V6a1.5 1.5 0 013 0v5-8a1.5 1.5 0 013 0v8-7a1.5 1.5 0 013 0v7-5a1.5 1.5 0 013 0v8q0 7-6 7h-2q-3 0-5-4l-3-5q0-3 4 1z"/>"#,
        "measure" => r#"<path d="M3 17L17 3l4 4L7 21z"/><path d="M7 13l2 2M10 10l2 2M13 7l2 2"/>"#,
        "zoom" => r#"<circle cx="10.5" cy="10.5" r="6"/><path d="M15 15l5 5"/>"#,
        "check" => r#"<path d="M5 12l5 5L20 7"/>"#,
        "link" => r#"<path d="M10 14a4 4 0 0 0 6 0l3-3a4 4 0 0 0-6-6l-1 1M14 10a4 4 0 0 0-6 0l-3 3a4 4 0 0 0 6 6l1-1"/>"#,
        "eye" => r#"<path d="M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>"#,
        "eye-off" => r#"<path d="M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/><path d="M4 4l16 16"/>"#,
        "undo" => r#"<path d="M9 14L4 9l5-5M4 9h10a6 6 0 0 1 0 12h-4"/>"#,
        "redo" => r#"<path d="M15 14l5-5-5-5M20 9H10a6 6 0 0 0 0 12h4"/>"#,
        "trash" => r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6"/>"#,
        "bold" => r#"<path d="M7 5h6a3.5 3.5 0 0 1 0 7H7zM7 12h7a3.5 3.5 0 0 1 0 7H7z"/>"#,
        "italic" => r#"<path d="M11 5h7M6 19h7M14.5 5l-5 14"/>"#,
        "underline" => r#"<path d="M7 4v7a5 5 0 0 0 10 0V4M5 20h14"/>"#,
        "strikethrough" => r#"<path d="M4 12h16M16 7c-1-1.5-2.5-2-4-2-2.5 0-4 1.2-4 3 0 1.5 1 2.5 3 3M8 17c1 1.5 2.5 2 4 2 2.5 0 4-1.2 4-3 0-.6-.1-1-.4-1.5"/>"#,
        "subscript" => r#"<path d="M4 5l9 10M13 5l-9 10M17 16c.3-.8 1-1.2 1.7-1.2 1 0 1.6.6 1.6 1.4 0 1.400-3.300 3-3.300 3.800h3.500"/>"#,
        "superscript" => r#"<path d="M4 9l9 10M13 9l-9 10M17 5c.3-.8 1-1.2 1.7-1.2 1 0 1.6.6 1.6 1.4 0 1.400-3.300 3-3.300 3.800h3.500"/>"#,
        "text-bigger" => r#"<path d="M3 19l6-14 6 14M5 14h8M18 6v6M15 9h6"/>"#,
        "text-smaller" => r#"<path d="M3 19l6-14 6 14M5 14h8M15 9h6"/>"#,
        "justify-left" => r#"<path d="M3 6h18M3 10h11M3 14h18M3 18h11"/>"#,
        "justify-center" => r#"<path d="M3 6h18M6.5 10h11M3 14h18M6.5 18h11"/>"#,
        "justify-right" => r#"<path d="M3 6h18M10 10h11M3 14h18M10 18h11"/>"#,
        "align-left" => r#"<path d="M4 3v18M8 7h12v4H8zM8 14h7v4H8z"/>"#,
        "align-center" => r#"<path d="M12 3v4M12 11v3M12 18v3M5 7h14v4H5zM8 14h8v4H8z"/>"#,
        "align-right" => r#"<path d="M20 3v18M4 7h12v4H4zM9 14h7v4H9z"/>"#,
        "align-top" => r#"<path d="M3 4h18M7 8h4v12H7zM14 8h4v7h-4z"/>"#,
        "align-middle" => r#"<path d="M3 12h4M11 12h3M18 12h3M7 5h4v14H7zM14 8h4v8h-4z"/>"#,
        "align-bottom" => r#"<path d="M3 20h18M7 4h4v12H7zM14 9h4v7h-4z"/>"#,
        "distribute-across" => r#"<path d="M4 3v18M20 3v18M9 7h6v10H9z"/>"#,
        "distribute-down" => r#"<path d="M3 4h18M3 20h18M7 9h10v6H7z"/>"#,
        "gap-across" => r#"<path d="M3 6h5v12H3zM16 6h5v12h-5zM10 12h4"/>"#,
        "gap-down" => r#"<path d="M6 3h12v5H6zM6 16h12v5H6zM12 10v4"/>"#,
        "more" => r#"<circle cx="5" cy="12" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="19" cy="12" r="1.2"/>"#,
        "refresh" => r#"<path d="M20 11a8 8 0 1 0-2 6M20 5v6h-6"/>"#,
        "save" => r#"<path d="M5 4h11l3 3v13H5zM8 4v5h7V4M8 20v-6h8v6"/>"#,
        "import" => r#"<path d="M12 3v12M7 10l5 5 5-5M4 20h16"/>"#,
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "minus" => r#"<path d="M5 12h14"/>"#,
        "duplicate" => r#"<rect x="8" y="8" width="12" height="12"/><path d="M16 8V4H4v12h4"/>"#,
        "adjustment" => r#"<circle cx="12" cy="12" r="8"/><path d="M12 4a8 8 0 0 1 0 16z" fill="currentColor"/>"#,
        "folder" => r#"<path d="M3 6h7l2 2h9v11H3z"/>"#,
        "quickmask" => r#"<path d="M4 4h16v16H4z"/><circle cx="12" cy="12" r="4"/>"#,
        "chevron-up" => r#"<path d="M6 15l6-6 6 6"/>"#,
        "chevron-right" => r#"<path d="M9 6l6 6-6 6"/>"#,
        "triangle" => r#"<path d="M4 4h16L12 20z" fill="currentColor"/>"#,
        "close" => r#"<path d="M6 6l12 12M18 6L6 18"/>"#,
        "chevron" => r#"<path d="M6 9l6 6 6-6"/>"#,
        "image" => r#"<rect x="3" y="4" width="18" height="16"/><circle cx="9" cy="10" r="1.5"/><path d="M3 18l5-5 4 4 3-3 6 6"/>"#,
        _ => r#"<rect x="5" y="5" width="14" height="14"/>"#,
    }
}

/// 邊長 `size` 的圖示。
pub fn icon(name: &str, size: f32) -> impl IntoElement {
    icon_with(name, size, None)
}

/// 線條顏色寫死成 `rgb` 的圖示(不跟著文字顏色走,用在選取底色上的白色圖示)。
pub fn icon_rgb(name: &str, size: f32, rgb: u32) -> impl IntoElement {
    icon_with(name, size, Some(rgb))
}

/// 圖示主題:偏好的資料夾裡有 `<名稱>.svg` 就用它(畫法要用 `currentColor` 才會跟著文字顏色)。
fn themed(name: &str) -> Option<String> {
    thread_local! {
        static CACHE: std::cell::RefCell<(String, std::collections::HashMap<String, Option<String>>)> = Default::default();
    }
    let folder = app_core::prefs::get("icon-theme-folder").filter(|f| !f.is_empty())?;
    CACHE.with_borrow_mut(|cache| {
        if cache.0 != folder {
            *cache = (folder.clone(), Default::default());
        }
        cache.1.entry(name.to_owned()).or_insert_with(|| std::fs::read_to_string(std::path::Path::new(&folder).join(format!("{name}.svg"))).ok()).clone()
    })
}

fn icon_with(name: &str, size: f32, rgb: Option<u32>) -> impl IntoElement {
    let markup = themed(name).unwrap_or_else(|| format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
        body(name)
    ));
    let markup = match rgb {
        Some(c) => markup.replace("currentColor", &format!("#{c:06x}")),
        None => markup,
    };
    svg(ImageSrc::svg_markup(&markup)).w(px(size)).h(px(size))
}
