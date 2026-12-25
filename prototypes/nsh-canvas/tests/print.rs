//! 列印到「Microsoft Print to PDF」(不開對話框),確認產生 PDF。

#![cfg(all(windows, target_pointer_width = "64"))]

#[test]
fn an_image_prints_to_pdf() {
    let image = app_core::PrintImage { width: 4, height: 2, bgrx: [[0u8, 0, 255, 0]; 8].concat(), resolution: (72.0, 72.0) };
    let path = std::env::temp_dir().join(format!("gimp-rust-print-{}.pdf", std::process::id()));
    let layout = nsh_canvas::print::PrintLayout { center: 0, left: 72.0, top: 72.0, full_page: true, crop_marks: true, ..Default::default() };
    nsh_canvas::print::print_to_file(&image, "Microsoft Print to PDF", &path, &layout).unwrap();
    // 列印佇列寫檔是非同步的。
    let mut bytes = Vec::new();
    for _ in 0..100 {
        bytes = std::fs::read(&path).unwrap_or_default();
        if bytes.ends_with(b"%%EOF") || bytes.ends_with(b"%%EOF\n") || bytes.ends_with(b"%%EOF\r\n") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(bytes.starts_with(b"%PDF"), "{} bytes", bytes.len());
    let _ = std::fs::remove_file(path);
}
