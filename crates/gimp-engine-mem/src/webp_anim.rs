//! WebP 的編碼設定與動畫(移植自 `plug-ins/file-webp/file-webp-export.c` 的 `export_image` /
//! `export_animation`、`file-webp-load.c`,GPL-3.0-or-later)。
//!
//! 與 GIMP 的差異:動畫的每一格先合成成 8 位元 RGBA 才交給 libwebp;描述檔與中繼資料由呼叫端另外加上。

use std::io::Cursor;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{EngineError, Result, Size, Value};
use libwebp_sys as sys;

use crate::raster_formats::{err, number, single_layer};

fn flag(options: &Args, name: &str, default: bool) -> bool {
    match options.get(name) {
        Some(&Value::Bool(b)) => b,
        _ => default,
    }
}

/// `preset`、`lossless`、`quality`、`alpha-quality`、`use-sharp-yuv`,預設值同 `file-webp.c`。
pub(crate) fn config(options: &Args) -> Result<sys::WebPConfig> {
    let bad = || err("invalid WebP encoder settings");
    if flag(options, "lossless", false) {
        let mut config = sys::WebPConfig::new().map_err(|_| bad())?;
        // SAFETY: `config` 已初始化。
        if unsafe { sys::WebPConfigLosslessPreset(&mut config, 6) } == 0 {
            return Err(bad());
        }
        return Ok(config);
    }
    let preset = match options.get("preset") {
        Some(Value::String(s)) if s == "picture" => sys::WebPPreset::WEBP_PRESET_PICTURE,
        Some(Value::String(s)) if s == "photo" => sys::WebPPreset::WEBP_PRESET_PHOTO,
        Some(Value::String(s)) if s == "drawing" => sys::WebPPreset::WEBP_PRESET_DRAWING,
        Some(Value::String(s)) if s == "icon" => sys::WebPPreset::WEBP_PRESET_ICON,
        Some(Value::String(s)) if s == "text" => sys::WebPPreset::WEBP_PRESET_TEXT,
        _ => sys::WebPPreset::WEBP_PRESET_DEFAULT,
    };
    let quality = number(options, "quality").unwrap_or(90.0).clamp(0.0, 100.0) as f32;
    let mut config = sys::WebPConfig::new_with_preset(preset, quality).map_err(|_| bad())?;
    config.method = 6;
    config.alpha_quality = number(options, "alpha-quality").unwrap_or(100.0).clamp(0.0, 100.0) as i32;
    config.use_sharp_yuv = i32::from(flag(options, "use-sharp-yuv", false));
    Ok(config)
}

/// `(combine)` 表示疊在前一格上;先遇到 `(replace)` 或都沒有時取代。
fn needs_combine(name: &str) -> bool {
    match (name.find("(combine)"), name.find("(replace)")) {
        (Some(c), r) => r.is_none_or(|r| c < r),
        _ => false,
    }
}

/// `gegl:over`:線性、預乘的 source-over。
fn over(top: &mut [u8], below: &[u8]) {
    let linear = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    for (t, b) in top.chunks_exact_mut(4).zip(below.chunks_exact(4)) {
        let (ta, ba) = (f32::from(t[3]) / 255.0, f32::from(b[3]) / 255.0);
        let a = ta + ba * (1.0 - ta);
        if a > 0.0 {
            for c in 0..3 {
                let v = (linear(t[c]) * ta + linear(b[c]) * ba * (1.0 - ta)) / a;
                t[c] = (crate::fcomp::encode(v).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
        t[3] = (a * 255.0 + 0.5) as u8;
    }
}

/// 一個頂層圖層一格(最下面的先),超出畫布的部分裁掉。
pub(crate) fn animation(input: &SaveInput<'_>, options: &Args) -> Result<Vec<u8>> {
    let info = input.info;
    let (w, h) = (info.size.w as usize, info.size.h as usize);
    let default_delay = number(options, "default-delay").unwrap_or(200.0).max(0.0) as i64;
    let force_delay = flag(options, "force-delay", false);
    let config = config(options)?;
    let fail = |what: &str| -> EngineError { err(format!("WebP animation encoding failed: {what}")) };

    // SAFETY: 版本不符時回傳 0;成功時整個結構都已寫入。
    let mut settings = unsafe {
        let mut o = std::mem::MaybeUninit::<sys::WebPAnimEncoderOptions>::zeroed();
        if sys::WebPAnimEncoderOptionsInitInternal(o.as_mut_ptr(), sys::WebPGetMuxABIVersion()) == 0 {
            return Err(fail("version mismatch"));
        }
        o.assume_init()
    };
    settings.anim_params.loop_count = if flag(options, "animation-loop", true) { 0 } else { 1 };
    settings.allow_mixed = i32::from(!flag(options, "lossless", false));
    let minimize = flag(options, "minimize-size", true);
    settings.minimize_size = i32::from(minimize);
    if !minimize {
        let distance = number(options, "keyframe-distance").unwrap_or(50.0).clamp(0.0, f64::from(i32::MAX)) as i32;
        (settings.kmax, settings.kmin) = (distance, distance.saturating_sub(1));
    }

    struct Encoder(*mut sys::WebPAnimEncoder);
    impl Drop for Encoder {
        fn drop(&mut self) {
            // SAFETY: 指標來自 `WebPAnimEncoderNewInternal`,只刪一次。
            unsafe { sys::WebPAnimEncoderDelete(self.0) }
        }
    }
    // SAFETY: `settings` 已初始化。
    let encoder = Encoder(unsafe { sys::WebPAnimEncoderNewInternal(w as i32, h as i32, &settings, sys::WebPGetMuxABIVersion()) });
    if encoder.0.is_null() {
        return Err(fail("cannot create the encoder"));
    }
    let mut previous: Vec<u8> = Vec::new();
    let mut time = 0i64;
    for l in info.layers.iter().rev().filter(|l| !l.floating) {
        let pixels = (input.read_layer)(Some(l.id))?;
        let (lw, lh) = (pixels.size.w as usize, pixels.size.h as usize);
        let mut rgba = crate::raster_formats::to_rgba8(pixels)?.2;
        if l.has_mask && l.mask_apply
            && let Some(mask) = (input.read_mask)(l.id)?
        {
            rgba.chunks_exact_mut(4).zip(crate::layermask::gray8(&mask)).for_each(|(p, m)| p[3] = ((u32::from(p[3]) * u32::from(m) + 127) / 255) as u8);
        }
        let mut frame = vec![0u8; w * h * 4];
        for y in 0..lh {
            let cy = y as i64 + i64::from(l.offset.y);
            if cy < 0 || cy >= h as i64 {
                continue;
            }
            let x0 = i64::from(-l.offset.x).clamp(0, lw as i64) as usize;
            let x1 = (w as i64 - i64::from(l.offset.x)).clamp(x0 as i64, lw as i64) as usize;
            if x1 > x0 {
                let at = (cy as usize * w + (x0 as i64 + i64::from(l.offset.x)) as usize) * 4;
                frame[at..at + (x1 - x0) * 4].copy_from_slice(&rgba[(y * lw + x0) * 4..(y * lw + x1) * 4]);
            }
        }
        if !previous.is_empty() && needs_combine(&l.name) {
            over(&mut frame, &previous);
        }
        // SAFETY: 圖片結構在初始化後才使用;`frame` 有 w*h*4 位元組,匯入時複製進圖片,用完釋放。
        unsafe {
            let mut picture = std::mem::MaybeUninit::<sys::WebPPicture>::zeroed().assume_init();
            if !sys::WebPPictureInit(&mut picture) {
                return Err(fail("version mismatch"));
            }
            (picture.use_argb, picture.width, picture.height) = (1, w as i32, h as i32);
            let ok = sys::WebPPictureImportRGBA(&mut picture, frame.as_ptr(), (w * 4) as i32) != 0;
            let mut config = config;
            config.exact = 1;
            let ok = ok && sys::WebPAnimEncoderAdd(encoder.0, &mut picture, time.min(i64::from(i32::MAX)) as i32, &config) != 0;
            sys::WebPPictureFree(&mut picture);
            if !ok {
                return Err(fail("cannot add a frame"));
            }
        }
        previous = frame;
        let delay = crate::gif_format::delay_tag(&l.name).map(i64::from);
        time += match delay {
            Some(d) if d > 0 && !force_delay => d,
            _ => default_delay,
        };
    }
    // SAFETY: 最後送空圖片標記結束時間;`data` 由 libwebp 配置,複製後釋放。
    unsafe {
        sys::WebPAnimEncoderAdd(encoder.0, std::ptr::null_mut(), time.min(i64::from(i32::MAX)) as i32, std::ptr::null());
        let mut data = std::mem::MaybeUninit::<sys::WebPData>::zeroed().assume_init();
        if sys::WebPAnimEncoderAssemble(encoder.0, &mut data) == 0 {
            return Err(fail("cannot assemble the file"));
        }
        let out = std::slice::from_raw_parts(data.bytes, data.size).to_vec();
        sys::WebPFree(data.bytes.cast_mut().cast());
        Ok(out)
    }
}

/// 動畫:每一格(已合成的整張畫布)一個圖層,名稱帶延遲,第一格在最下面。
pub(crate) fn load_animation(decoder: &mut image_webp::WebPDecoder<Cursor<Vec<u8>>>, icc: Option<Vec<u8>>) -> Result<LoadedImage> {
    let (w, h) = decoder.dimensions();
    let size = Size { w, h };
    let alpha = decoder.has_alpha();
    let mut buf = vec![0u8; decoder.output_buffer_size().ok_or_else(|| err("the WebP image is too large"))?];
    let count = decoder.num_frames();
    if u64::from(w) * u64::from(h) * u64::from(count) > 1 << 28 {
        return Err(err("the WebP animation is too large"));
    }
    let mut layers = Vec::new();
    for n in 1..=count {
        let duration = decoder.read_frame(&mut buf).map_err(err)?;
        let rgba = if alpha { buf.clone() } else { buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() };
        let mut layer = single_layer(size, rgba, true, None, None).layers.remove(0);
        layer.name = format!("Frame {n} ({duration}ms)");
        layers.push(layer);
    }
    layers.reverse();
    let mut image = single_layer(size, vec![], false, icc, None);
    image.layers = layers;
    Ok(image)
}
