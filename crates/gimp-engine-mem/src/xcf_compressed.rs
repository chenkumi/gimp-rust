//! 壓縮的 XCF(`plug-ins/common/file-compressor.c`:`.xcf.gz` / `.xcfgz`、`.xcf.bz2` / `.xcfbz2`、`.xcf.xz` / `.xcfxz`)。
//!
//! GIMP 的壓縮外掛可以包任何格式,這裡只認裡面是 XCF 的。xz 用 `lzma-rs` 寫,壓縮率比 liblzma 預設值差。

use std::io::{Read, Write};
use std::path::Path;

use gimp_engine::extension::{Args, LoadedImage, SaveInput};
use gimp_engine::{FileFormat, FormatCapabilities, Result};

use crate::raster_formats::{err, read_all};
use crate::xcf::XcfFormat;

/// 解壓後的上限,避免壓縮炸彈。
const MAX_BYTES: u64 = 1 << 31;

#[derive(Clone, Copy)]
pub(crate) enum Compression {
    Gzip,
    Bzip2,
    Xz,
}

pub(crate) struct CompressedXcf(pub(crate) Compression);

/// 存檔會寫回 XCF 的路徑:XCF 或壓縮的 XCF。
pub fn is_xcf_path(path: &Path) -> bool {
    let ext = |p: &Path| p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    match ext(path).as_deref() {
        Some("xcf" | "xcfgz" | "xcfbz2" | "xcfxz") => true,
        Some("gz" | "bz2" | "xz") => path.file_stem().and_then(|s| ext(Path::new(s))).as_deref() == Some("xcf"),
        _ => false,
    }
}

impl FileFormat for CompressedXcf {
    fn name(&self) -> &str {
        match self.0 {
            Compression::Gzip => "xcf-gz",
            Compression::Bzip2 => "xcf-bz2",
            Compression::Xz => "xcf-xz",
        }
    }

    fn extensions(&self) -> &[&str] {
        match self.0 {
            Compression::Gzip => &["gz", "xcfgz"],
            Compression::Bzip2 => &["bz2", "xcfbz2"],
            Compression::Xz => &["xz", "xcfxz"],
        }
    }

    fn probe(&self, header: &[u8]) -> bool {
        header.starts_with(match self.0 {
            Compression::Gzip => b"\x1f\x8b",
            Compression::Bzip2 => b"BZh",
            Compression::Xz => b"\xfd7zXZ\0",
        })
    }

    fn capabilities(&self) -> FormatCapabilities {
        XcfFormat.capabilities()
    }

    fn can_write(&self) -> bool {
        true
    }

    fn is_native(&self) -> bool {
        true
    }

    fn load(&self, source: &mut dyn Read, path_hint: Option<&Path>) -> Result<LoadedImage> {
        let packed = read_all(source)?;
        let mut xcf = Vec::new();
        match self.0 {
            Compression::Gzip => {
                flate2::read::MultiGzDecoder::new(packed.as_slice()).take(MAX_BYTES).read_to_end(&mut xcf)?;
            }
            Compression::Bzip2 => {
                bzip2::read::MultiBzDecoder::new(packed.as_slice()).take(MAX_BYTES).read_to_end(&mut xcf)?;
            }
            Compression::Xz => lzma_rs::xz_decompress(&mut packed.as_slice(), &mut xcf).map_err(err)?,
        }
        if !XcfFormat.probe(&xcf) {
            return Err(err("the compressed file does not contain an XCF image"));
        }
        XcfFormat.load(&mut xcf.as_slice(), path_hint)
    }

    fn save(&self, input: &SaveInput<'_>, sink: &mut dyn Write, options: &Args) -> Result<()> {
        let mut xcf = Vec::new();
        XcfFormat.save(input, &mut xcf, options)?;
        match self.0 {
            Compression::Gzip => {
                let mut out = flate2::write::GzEncoder::new(sink, flate2::Compression::default());
                out.write_all(&xcf)?;
                out.finish()?;
            }
            Compression::Bzip2 => {
                let mut out = bzip2::write::BzEncoder::new(sink, bzip2::Compression::best());
                out.write_all(&xcf)?;
                out.finish()?;
            }
            Compression::Xz => {
                let mut sink = sink;
                lzma_rs::xz_compress(&mut xcf.as_slice(), &mut sink)?;
            }
        }
        Ok(())
    }
}
