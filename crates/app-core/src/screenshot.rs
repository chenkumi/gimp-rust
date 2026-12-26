//! File > Create > Screenshot(對照 `plug-ins/screenshot/screenshot-win32.c`,只做整個螢幕與前景視窗)。
//!
//! 與原版的差異:不含滑鼠游標、沒有「選取區域」、不設定解析度與色彩描述檔;只支援 Windows。

/// What to capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shot {
    /// Every monitor (the virtual screen).
    Screen,
    /// The window in the foreground, without its drop shadow.
    Window,
}

/// RGBA8, opaque.
pub struct Capture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[cfg(windows)]
pub fn capture(shot: Shot) -> Result<Capture, String> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};

    // SAFETY: plain GDI calls on handles created here and released before returning.
    unsafe {
        let (x, y, w, h) = match shot {
            Shot::Screen => (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)),
            Shot::Window => {
                let window = GetForegroundWindow();
                let mut r = RECT::default();
                DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size_of::<RECT>() as u32).map_err(|e| e.to_string())?;
                (r.left, r.top, r.right - r.left, r.bottom - r.top)
            }
        };
        if w <= 0 || h <= 0 {
            return Err("there is nothing to capture".into());
        }
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let previous = SelectObject(memory, bitmap.into());
        let copied = BitBlt(memory, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
        SelectObject(memory, previous);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let mut data = vec![0u8; w as usize * h as usize * 4];
        let rows = GetDIBits(memory, bitmap, 0, h as u32, Some(data.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        copied.map_err(|e| e.to_string())?;
        if rows != h {
            return Err("the screen could not be read".into());
        }
        for p in data.chunks_exact_mut(4) {
            p.swap(0, 2);
            p[3] = 255;
        }
        Ok(Capture { width: w as u32, height: h as u32, rgba: data })
    }
}

#[cfg(not(windows))]
pub fn capture(_: Shot) -> Result<Capture, String> {
    Err("screenshots are only supported on Windows".into())
}
