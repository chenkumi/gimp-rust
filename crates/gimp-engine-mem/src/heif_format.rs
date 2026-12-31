//! HEIC 匯入匯出(對應 `plug-ins/common/file-heif.c`)。
//!
//! HEVC 有專利,沒有可用的相容授權純 Rust 編解碼器(GIMP 用 libheif),這裡改用 Windows 的影像元件
//! (WIC),需要系統裝有「HEIF 影像擴充功能」與「HEVC 視訊擴充功能」;其他平台不支援。
//! 匯出品質 `quality` 預設 50(同 GIMP);8-bit、不帶 alpha;無損、位元深度、色度取樣、中繼資料與 ICC 未做。
//! AVIF 另見 `avif_format.rs`。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Result};

#[cfg(not(windows))]
use crate::raster_formats::err;
use crate::raster_formats::read_all;
#[cfg(windows)]
use crate::raster_formats::{flattened_rgba8, number, single_layer};

pub(crate) struct HeicFormat;

#[cfg(windows)]
mod wic {
    use gimp_engine::{Result, Size};
    use windows::core::{GUID, PCWSTR};
    use windows::Win32::Foundation::{GENERIC_WRITE, RPC_E_CHANGED_MODE};
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::StructuredStorage::PROPBAG2;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

    use crate::raster_formats::err;

    const MAX_PIXELS: u64 = 1 << 27;

    fn fail(e: windows::core::Error) -> gimp_engine::EngineError {
        err(format!("HEIC needs the Windows HEIF and HEVC extensions: {e}"))
    }

    fn factory() -> Result<IWICImagingFactory> {
        // SAFETY: 只初始化本執行緒的 COM(不反初始化:工廠與工作執行緒會重複使用)。
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return Err(fail(hr.into()));
            }
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(fail)
        }
    }

    pub(super) fn decode(bytes: &[u8]) -> Result<(Size, Vec<u8>)> {
        let factory = factory()?;
        // SAFETY: `bytes` 活得比串流與解碼器久;輸出緩衝區大小與 stride 一致。
        unsafe {
            let stream = factory.CreateStream().map_err(fail)?;
            stream.InitializeFromMemory(bytes).map_err(fail)?;
            let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).map_err(fail)?;
            let frame = decoder.GetFrame(0).map_err(fail)?;
            let converter = factory.CreateFormatConverter().map_err(fail)?;
            converter.Initialize(&frame, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).map_err(fail)?;
            let (mut w, mut h) = (0, 0);
            converter.GetSize(&mut w, &mut h).map_err(fail)?;
            if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
                return Err(err("invalid HEIC image size"));
            }
            let mut rgba = vec![0u8; w as usize * h as usize * 4];
            converter.CopyPixels(std::ptr::null(), w * 4, &mut rgba).map_err(fail)?;
            Ok((Size { w, h }, rgba))
        }
    }

    pub(super) fn encode(w: u32, h: u32, rgba: &[u8], quality: f32, path: &std::path::Path) -> Result<()> {
        let factory = factory()?;
        let name: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).chain([0]).collect();
        let bgra: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        // SAFETY: `name` 以 0 結尾;像素緩衝區大小與 stride 一致。
        unsafe {
            let stream = factory.CreateStream().map_err(fail)?;
            stream.InitializeFromFilename(PCWSTR(name.as_ptr()), GENERIC_WRITE.0).map_err(fail)?;
            let encoder = factory.CreateEncoder(&GUID_ContainerFormatHeif, std::ptr::null()).map_err(fail)?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache).map_err(fail)?;
            let (mut frame, mut bag) = (None, None);
            encoder.CreateNewFrame(&mut frame, &mut bag).map_err(fail)?;
            let frame = frame.ok_or_else(|| err("cannot create a HEIC frame"))?;
            if let Some(bag) = &bag {
                let mut label: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
                let option = PROPBAG2 { pstrName: windows::core::PWSTR(label.as_mut_ptr()), ..Default::default() };
                let value = windows::Win32::System::Variant::VARIANT::from(quality / 100.0);
                bag.Write(1, &option, &value).map_err(fail)?;
            }
            frame.Initialize(bag.as_ref()).map_err(fail)?;
            frame.SetSize(w, h).map_err(fail)?;
            // 編碼器自己挑像素格式,由 WIC 從 BGRA 轉過去。
            let mut format: GUID = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut format).map_err(fail)?;
            let bitmap = factory.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGRA, w * 4, &bgra).map_err(fail)?;
            let converter = factory.CreateFormatConverter().map_err(fail)?;
            converter.Initialize(&bitmap, &format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).map_err(fail)?;
            frame.WriteSource(&converter, std::ptr::null()).map_err(fail)?;
            frame.Commit().map_err(fail)?;
            encoder.Commit().map_err(fail)?;
        }
        Ok(())
    }
}

impl FileFormat for HeicFormat {
    fn name(&self) -> &str {
        "heic"
    }

    fn extensions(&self) -> &[&str] {
        &["heic", "heif"]
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.get(4..12).is_some_and(|b| [&b"ftypheic"[..], b"ftypheix", b"ftypmif1", b"ftypmsf1"].contains(&b))
    }

    fn capabilities(&self) -> FormatCapabilities {
        FormatCapabilities::default()
    }

    fn can_write(&self) -> bool {
        cfg!(windows)
    }

    fn load(&self, source: &mut dyn Read, _path_hint: Option<&Path>) -> Result<LoadedImage> {
        let bytes = read_all(source)?;
        #[cfg(windows)]
        {
            let (size, rgba) = wic::decode(&bytes)?;
            let alpha = rgba.chunks_exact(4).any(|p| p[3] != 255);
            Ok(single_layer(size, rgba, alpha, None, None))
        }
        #[cfg(not(windows))]
        {
            let _ = bytes;
            Err(err("HEIC is only supported on Windows"))
        }
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        #[cfg(windows)]
        {
            let (w, h, rgba) = flattened_rgba8(input)?;
            let quality = number(options, "quality").unwrap_or(50.0).clamp(0.0, 100.0) as f32;
            // WIC 的 HEIF 編碼器只寫得進檔案串流:先寫暫存檔再送到輸出。
            static SERIAL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let temp = std::env::temp_dir().join(format!("gimp-rust-{}-{}.heic", std::process::id(), SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            let result = wic::encode(w, h, &rgba, quality, &temp).and_then(|()| Ok(std::fs::read(&temp)?));
            let _ = std::fs::remove_file(&temp);
            sink.write_all(&result?)?;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (input, sink, options);
            Err(err("HEIC is only supported on Windows"))
        }
    }
}
