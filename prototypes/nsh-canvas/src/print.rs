//! File > Page Setup… / Print…:系統的對話框與 GDI。版面照 GIMP `plug-ins/print`:依解析度決定尺寸,預設在可列印
//! 範圍內水平與垂直置中;裁切標記照 `print_draw_crop_marks`。
//!
//! 未對齊:比紙大的影像縮小到放得下(GIMP 照原尺寸);沒有預覽;版面設定不存檔;只支援 64 位元 Windows。

use std::sync::Mutex;

use app_core::PrintImage;

/// GIMP 版面分頁的設定(`PrintData`)。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PrintLayout {
    /// 列印解析度(每英吋像素);0 = 用影像的。
    pub xres: f64,
    pub yres: f64,
    /// `PrintCenterMode`:1 水平、2 垂直、3 兩者、0 都不。
    pub center: u8,
    /// 沒有置中的方向用這個位置(點,1/72 吋)。
    pub left: f64,
    pub top: f64,
    /// Ignore Page Margins(`use_full_page`)。
    pub full_page: bool,
    pub crop_marks: bool,
}

impl Default for PrintLayout {
    fn default() -> Self {
        Self { xres: 0.0, yres: 0.0, center: 3, left: 0.0, top: 0.0, full_page: false, crop_marks: false }
    }
}

/// 影像在頁面上的矩形(裝置單位,相對於版面原點)。
fn place(page: (f64, f64), dpi: (f64, f64), image: (u32, u32, f64, f64), layout: &PrintLayout) -> [f64; 4] {
    let res = |own: f64, image: f64| if own > 0.0 { own } else { image.max(1.0) };
    let w = image.0 as f64 / res(layout.xres, image.2) * dpi.0;
    let h = image.1 as f64 / res(layout.yres, image.3) * dpi.1;
    // GIMP 不縮放:大於紙張時照原尺寸印,超出的部分被裁掉。
    let x = if layout.center & 1 != 0 { (page.0 - w) / 2.0 } else { layout.left / 72.0 * dpi.0 };
    let y = if layout.center & 2 != 0 { (page.1 - h) / 2.0 } else { layout.top / 72.0 * dpi.1 };
    [x, y, w, h]
}

/// 版面預覽用:頁面大小與影像矩形(點,1/72 吋)。
pub fn preview(page: (f64, f64), image: (u32, u32, f64, f64), layout: &PrintLayout) -> [f64; 4] {
    place(page, (72.0, 72.0), image, layout)
}

/// 目前印表機(Page Setup 選的,否則系統預設)的頁面大小(點);查不到時是 A4。
pub fn page_points(full_page: bool) -> (f64, f64) {
    const A4: (f64, f64) = (595.3, 841.9);
    let (dev_mode, dev_names) = *SETUP.lock().unwrap();
    // SAFETY: the handles come from the common dialogs and stay allocated for the process's life; strings are NUL-terminated.
    unsafe {
        let mut buffer = [0u16; 512];
        let (mode, device) = if dev_names != 0 {
            // `DEVNAMES`:驅動、裝置、輸出三個字串的偏移(以字元計)。
            let names = GlobalLock(dev_names) as *const u16;
            if names.is_null() {
                return A4;
            }
            let device = names.add(*names.add(1) as usize);
            (if dev_mode != 0 { GlobalLock(dev_mode) as usize } else { 0 }, device)
        } else {
            let mut len = buffer.len() as u32;
            if GetDefaultPrinterW(buffer.as_mut_ptr(), &mut len) == 0 {
                return A4;
            }
            (0, buffer.as_ptr())
        };
        let driver = wide("WINSPOOL");
        let dc = CreateDCW(driver.as_ptr(), device, std::ptr::null(), mode);
        if dev_names != 0 {
            GlobalUnlock(dev_names);
            if mode != 0 {
                GlobalUnlock(dev_mode);
            }
        }
        if dc == 0 {
            return A4;
        }
        let caps = |i| GetDeviceCaps(dc, i) as f64;
        let (w, h) = if full_page { (caps(110), caps(111)) } else { (caps(8), caps(10)) };
        let size = (w * 72.0 / caps(88).max(1.0), h * 72.0 / caps(90).max(1.0));
        DeleteDC(dc);
        size
    }
}

/// Page Setup 與上一次列印留下的 `DEVMODE` / `DEVNAMES`(下一個對話框沿用)。
static SETUP: Mutex<(usize, usize)> = Mutex::new((0, 0));

#[repr(C)]
struct PageSetup {
    size: u32,
    owner: usize,
    dev_mode: usize,
    dev_names: usize,
    flags: u32,
    /// 紙張大小、最小邊界、邊界。
    rects: [i32; 10],
    instance: usize,
    data: isize,
    hooks_and_templates: [usize; 4],
}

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

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalLock(handle: usize) -> *mut std::ffi::c_void;
    fn GlobalUnlock(handle: usize) -> i32;
}

#[link(name = "winspool")]
unsafe extern "system" {
    fn GetDefaultPrinterW(buffer: *mut u16, len: *mut u32) -> i32;
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    fn PrintDlgW(dialog: *mut PrintDialog) -> i32;
    fn PageSetupDlgW(dialog: *mut PageSetup) -> i32;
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
    fn CreatePen(style: i32, width: i32, color: u32) -> usize;
    fn SelectObject(dc: usize, object: usize) -> usize;
    fn DeleteObject(object: usize) -> i32;
    fn MoveToEx(dc: usize, x: i32, y: i32, previous: *mut [i32; 2]) -> i32;
    fn LineTo(dc: usize, x: i32, y: i32) -> i32;
    fn SetStretchBltMode(dc: usize, mode: i32) -> i32;
    fn StretchDIBits(dc: usize, x: i32, y: i32, w: i32, h: i32, sx: i32, sy: i32, sw: i32, sh: i32, bits: *const u8, info: *const BitmapHeader, usage: u32, rop: u32) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Shows the print dialog and prints; cancelling it is not an error.
pub fn print_with_dialog(image: &PrintImage, name: &str, layout: &PrintLayout) -> Result<(), String> {
    // PD_RETURNDC | PD_NOPAGENUMS | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE
    let (dev_mode, dev_names) = *SETUP.lock().unwrap();
    let mut dialog = PrintDialog { size: std::mem::size_of::<PrintDialog>() as u32, owner: 0, dev_mode, dev_names, dc: 0, flags: 0x100 | 0x8 | 0x4 | 0x40000, pages: [0; 4], copies: 1, instance: 0, data: 0, hooks_and_templates: [0; 6] };
    // SAFETY: the structure matches `PRINTDLGW` on 64-bit Windows and carries its size.
    if unsafe { PrintDlgW(&mut dialog) } == 0 {
        return Ok(());
    }
    *SETUP.lock().unwrap() = (dialog.dev_mode, dialog.dev_names);
    let done = print_on(dialog.dc, image, name, None, layout);
    // SAFETY: the dialog handed this to us.
    unsafe { DeleteDC(dialog.dc) };
    done
}

/// File > Page Setup…: paper, orientation and printer for the following prints.
pub fn page_setup() {
    let (dev_mode, dev_names) = *SETUP.lock().unwrap();
    let mut dialog = PageSetup { size: std::mem::size_of::<PageSetup>() as u32, owner: 0, dev_mode, dev_names, flags: 0, rects: [0; 10], instance: 0, data: 0, hooks_and_templates: [0; 4] };
    // SAFETY: the structure matches `PAGESETUPDLGW` on 64-bit Windows and carries its size.
    if unsafe { PageSetupDlgW(&mut dialog) } != 0 {
        *SETUP.lock().unwrap() = (dialog.dev_mode, dialog.dev_names);
    }
}

/// Prints to a named printer without a dialog, into `output` (the "Microsoft Print to PDF" printer).
pub fn print_to_file(image: &PrintImage, printer: &str, output: &std::path::Path, layout: &PrintLayout) -> Result<(), String> {
    let (driver, device) = (wide("WINSPOOL"), wide(printer));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let dc = unsafe { CreateDCW(driver.as_ptr(), device.as_ptr(), std::ptr::null(), 0) };
    if dc == 0 {
        return Err(format!("cannot open the printer {printer}"));
    }
    let done = print_on(dc, image, "print", Some(output), layout);
    // SAFETY: created above.
    unsafe { DeleteDC(dc) };
    done
}

fn print_on(dc: usize, image: &PrintImage, name: &str, output: Option<&std::path::Path>, layout: &PrintLayout) -> Result<(), String> {
    let (name, output) = (wide(name), output.map(|p| wide(&p.to_string_lossy())));
    let info = DocInfo { size: std::mem::size_of::<DocInfo>() as i32, name: name.as_ptr(), output: output.as_ref().map_or(std::ptr::null(), |o| o.as_ptr()), datatype: std::ptr::null(), kind: 0 };
    let header = BitmapHeader { size: 40, width: image.width as i32, height: -(image.height as i32), planes: 1, bits: 32, rest: [0; 6] };
    // SAFETY: `info`, `header` and the pixels (width × height × 4 bytes) live until the calls return.
    unsafe {
        // LOGPIXELSX, LOGPIXELSY
        let dpi = (GetDeviceCaps(dc, 88) as f64, GetDeviceCaps(dc, 90) as f64);
        // 整張紙(PHYSICALWIDTH / HEIGHT,原點往外移 PHYSICALOFFSETX / Y)或可列印範圍(HORZRES / VERTRES)。
        let caps = |i| GetDeviceCaps(dc, i) as f64;
        let (page, origin) = if layout.full_page { ((caps(110), caps(111)), (-caps(112), -caps(113))) } else { ((caps(8), caps(10)), (0.0, 0.0)) };
        let [x, y, w, h] = place(page, dpi, (image.width, image.height, image.resolution.0, image.resolution.1), layout);
        let (x, y) = (x + origin.0, y + origin.1);
        if StartDocW(dc, &info) <= 0 {
            return Err("cannot start the print job".into());
        }
        let drawn = StartPage(dc) > 0 && {
            // HALFTONE, SRCCOPY
            SetStretchBltMode(dc, 4);
            StretchDIBits(dc, x as i32, y as i32, w as i32, h as i32, 0, 0, image.width as i32, image.height as i32, image.bgrx.as_ptr(), &header, 0, 0x00CC_0020) > 0
        };
        if layout.crop_marks {
            crop_marks(dc, [x, y, w, h], page.0.min(page.1) / 20.0);
        }
        let ended = EndPage(dc) > 0 && EndDoc(dc) > 0;
        if drawn && ended { Ok(()) } else { Err("printing failed".into()) }
    }
}

/// 四角各兩段灰線,離影像 `len / 5`、長到 `len`。
fn crop_marks(dc: usize, [x, y, w, h]: [f64; 4], len: f64) {
    // SAFETY: plain GDI drawing on the page's device context; the pen is restored and deleted.
    unsafe {
        let pen = CreatePen(0, 2, 0x0080_8080);
        let old = SelectObject(dc, pen);
        let gap = len / 5.0;
        for (cx, dx) in [(x, -1.0), (x + w, 1.0)] {
            for (cy, dy) in [(y, -1.0), (y + h, 1.0)] {
                for (from, to) in [((cx + dx * len, cy), (cx + dx * gap, cy)), ((cx, cy + dy * len), (cx, cy + dy * gap))] {
                    MoveToEx(dc, from.0 as i32, from.1 as i32, std::ptr::null_mut());
                    LineTo(dc, to.0 as i32, to.1 as i32);
                }
            }
        }
        SelectObject(dc, old);
        DeleteObject(pen);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_is_placed_by_resolution_and_center_mode() {
        let image = (300, 150, 300.0, 300.0);
        let mut layout = PrintLayout::default();
        assert_eq!(place((1000.0, 800.0), (600.0, 600.0), image, &layout), [200.0, 250.0, 600.0, 300.0]);
        layout = PrintLayout { center: 1, top: 72.0, xres: 600.0, yres: 600.0, ..layout };
        assert_eq!(place((1000.0, 800.0), (600.0, 600.0), image, &layout), [350.0, 600.0, 300.0, 150.0]);
        // 大於紙張時照原尺寸,置中後兩邊超出。
        assert_eq!(place((500.0, 800.0), (600.0, 600.0), image, &PrintLayout::default()), [-50.0, 250.0, 600.0, 300.0]);
    }
}
