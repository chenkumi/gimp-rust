//! File > Print…:系統的列印對話框與 GDI。版面照 GIMP `plug-ins/print` 的預設:依影像解析度決定尺寸,
//! 在可列印範圍內水平與垂直置中。
//!
//! 未對齊:比紙大的影像縮小到放得下;沒有 Page Setup、版面分頁(位置、解析度、裁切標記);只支援 64 位元 Windows。

use app_core::PrintImage;

#[repr(C)]
struct PrintDialog {
    size: u32,
    owner: usize,
    dev_mode: usize,
    dev_names: usize,
    dc: usize,
    flags: u32,
    pages: [u16; 4],
    copies: u16,
    instance: usize,
    data: isize,
    hooks_and_templates: [usize; 6],
}

#[repr(C)]
struct DocInfo {
    size: i32,
    name: *const u16,
    output: *const u16,
    datatype: *const u16,
    kind: u32,
}

#[repr(C)]
struct BitmapHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    rest: [u32; 6],
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    fn PrintDlgW(dialog: *mut PrintDialog) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalFree(handle: usize) -> usize;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateDCW(driver: *const u16, device: *const u16, port: *const u16, mode: usize) -> usize;
    fn DeleteDC(dc: usize) -> i32;
    fn StartDocW(dc: usize, info: *const DocInfo) -> i32;
    fn StartPage(dc: usize) -> i32;
    fn EndPage(dc: usize) -> i32;
    fn EndDoc(dc: usize) -> i32;
    fn GetDeviceCaps(dc: usize, index: i32) -> i32;
    fn SetStretchBltMode(dc: usize, mode: i32) -> i32;
    fn StretchDIBits(dc: usize, x: i32, y: i32, w: i32, h: i32, sx: i32, sy: i32, sw: i32, sh: i32, bits: *const u8, info: *const BitmapHeader, usage: u32, rop: u32) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Shows the print dialog and prints; cancelling it is not an error.
pub fn print_with_dialog(image: &PrintImage, name: &str) -> Result<(), String> {
    // PD_RETURNDC | PD_NOPAGENUMS | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE
    let mut dialog = PrintDialog { size: std::mem::size_of::<PrintDialog>() as u32, owner: 0, dev_mode: 0, dev_names: 0, dc: 0, flags: 0x100 | 0x8 | 0x4 | 0x40000, pages: [0; 4], copies: 1, instance: 0, data: 0, hooks_and_templates: [0; 6] };
    // SAFETY: the structure matches `PRINTDLGW` on 64-bit Windows and carries its size.
    if unsafe { PrintDlgW(&mut dialog) } == 0 {
        return Ok(());
    }
    let done = print_on(dialog.dc, image, name, None);
    // SAFETY: the dialog handed these to us.
    unsafe {
        DeleteDC(dialog.dc);
        GlobalFree(dialog.dev_mode);
        GlobalFree(dialog.dev_names);
    }
    done
}

/// Prints to a named printer without a dialog, into `output` (the "Microsoft Print to PDF" printer).
pub fn print_to_file(image: &PrintImage, printer: &str, output: &std::path::Path) -> Result<(), String> {
    let (driver, device) = (wide("WINSPOOL"), wide(printer));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let dc = unsafe { CreateDCW(driver.as_ptr(), device.as_ptr(), std::ptr::null(), 0) };
    if dc == 0 {
        return Err(format!("cannot open the printer {printer}"));
    }
    let done = print_on(dc, image, "print", Some(output));
    // SAFETY: created above.
    unsafe { DeleteDC(dc) };
    done
}

fn print_on(dc: usize, image: &PrintImage, name: &str, output: Option<&std::path::Path>) -> Result<(), String> {
    let (name, output) = (wide(name), output.map(|p| wide(&p.to_string_lossy())));
    let info = DocInfo { size: std::mem::size_of::<DocInfo>() as i32, name: name.as_ptr(), output: output.as_ref().map_or(std::ptr::null(), |o| o.as_ptr()), datatype: std::ptr::null(), kind: 0 };
    let header = BitmapHeader { size: 40, width: image.width as i32, height: -(image.height as i32), planes: 1, bits: 32, rest: [0; 6] };
    // SAFETY: `info`, `header` and the pixels (width × height × 4 bytes) live until the calls return.
    unsafe {
        // HORZRES, VERTRES, LOGPIXELSX, LOGPIXELSY
        let [page_w, page_h, dpi_x, dpi_y] = [8, 10, 88, 90].map(|i| GetDeviceCaps(dc, i) as f64);
        let w = image.width as f64 / image.resolution.0.max(1.0) * dpi_x;
        let h = image.height as f64 / image.resolution.1.max(1.0) * dpi_y;
        let fit = (page_w / w).min(page_h / h).min(1.0);
        let (w, h) = (w * fit, h * fit);
        let (x, y) = ((page_w - w) / 2.0, (page_h - h) / 2.0);
        if StartDocW(dc, &info) <= 0 {
            return Err("cannot start the print job".into());
        }
        let drawn = StartPage(dc) > 0 && {
            // HALFTONE, SRCCOPY
            SetStretchBltMode(dc, 4);
            StretchDIBits(dc, x as i32, y as i32, w as i32, h as i32, 0, 0, image.width as i32, image.height as i32, image.bgrx.as_ptr(), &header, 0, 0x00CC_0020) > 0
        };
        let ended = EndPage(dc) > 0 && EndDoc(dc) > 0;
        if drawn && ended { Ok(()) } else { Err("printing failed".into()) }
    }
}
