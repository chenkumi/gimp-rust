//! # gimp-engine-mem:`gimp-engine` 介面的記憶體內實作(目前唯一的引擎)
//!
//! 稀疏分塊 + Copy-on-Write、以 `Arc<State>` 為單位的 Undo、每文件單一寫入者的交易、背景任務與取消、
//! 有界事件佇列、顯示分塊合成快取。沒有 GPU 加速。功能缺口見 `docs/menu-inventory.md` 與 `docs/tool-roadmap.md`。
//!
//! 命令的套用在 `apply`(依領域分在 `apply/`);濾鏡與程序在 `procs`、`nbhd`、`colorprocs`;檔案格式在各個 `*_format`。

mod args;
mod apply;
mod align;
mod clone;
mod seamless;
mod matting;
mod matting_levin;
mod meshwarp;
mod cage;
mod indexed;
mod mypaint;
mod retouch;
mod colormgmt;
mod convert_image;
mod brush;
mod interpolate;
mod bucket;
mod lineart;
mod group;
mod text;
mod vector;
mod gradient;
mod flip;
mod gegl_graph;
mod fcomp;
mod float;
mod clipboard;
mod history;
mod exif;
mod metadata;
pub use composite::{default_threads, set_threads};
pub use metadata::{Entry as MetadataEntry, EDITABLE as METADATA_FIELDS};
mod print;
pub use import::{inspect_import, ImportInfo};
pub use print::PrintImage;

fn builtin_formats() -> Vec<Arc<dyn FileFormat>> {
    use simple_formats::{AniFormat, CurFormat, DataExport, DataKind, RawFormat, IcoFormat, PamFormat, PbmFormat, PfmFormat, PgmFormat, PpmFormat, QoiFormat, TgaFormat};
    vec![
        Arc::new(png_format::PngFormat), Arc::new(raster_formats::JpegFormat), Arc::new(raster_formats::WebpFormat),
        Arc::new(bmp_format::BmpFormat), Arc::new(tiff_format::TiffFormat), Arc::new(gif_format::GifFormat),
        Arc::new(psd_format::PsdFormat), Arc::new(psd_format::PsbFormat), Arc::new(xcf::XcfFormat), Arc::new(ora_format::OraFormat), Arc::new(pcx_format::PcxFormat), Arc::new(pcx_format::DcxFormat), Arc::new(dds_format::DdsFormat), Arc::new(svg_format::SvgFormat), Arc::new(exr_format::ExrFormat), Arc::new(pdf_format::PdfFormat), Arc::new(jp2_format::Jp2Format), Arc::new(jxl_format::JxlFormat), Arc::new(avif_format::AvifFormat), Arc::new(heif_format::HeicFormat), Arc::new(icns_format::IcnsFormat), Arc::new(fits_format::FitsFormat), Arc::new(dicom_format::DicomFormat),
        Arc::new(xcf_compressed::CompressedXcf(xcf_compressed::Compression::Gzip)), Arc::new(xcf_compressed::CompressedXcf(xcf_compressed::Compression::Bzip2)), Arc::new(xcf_compressed::CompressedXcf(xcf_compressed::Compression::Xz)),
        Arc::new(TgaFormat), Arc::new(QoiFormat), Arc::new(PbmFormat), Arc::new(PgmFormat), Arc::new(PpmFormat), Arc::new(PamFormat), Arc::new(PfmFormat), Arc::new(IcoFormat), Arc::new(CurFormat), Arc::new(AniFormat), Arc::new(DataExport(DataKind::Brush)), Arc::new(DataExport(DataKind::Pipe)), Arc::new(DataExport(DataKind::Pattern)), Arc::new(DataExport(DataKind::Html)), Arc::new(RawFormat),
    ]
}

/// 開檔與匯出對話框列的一種格式。
#[derive(Clone, Debug, PartialEq)]
pub struct FormatEntry {
    pub label: &'static str,
    pub extensions: Vec<String>,
    /// 原生格式(XCF)走存檔,不列在匯出。
    pub native: bool,
    pub can_write: bool,
}

/// 內建格式清單(F2:介面的檔案過濾器由此產生)。
pub fn file_formats() -> Vec<FormatEntry> {
    builtin_formats()
        .iter()
        .map(|f| FormatEntry {
            label: match f.name() {
                "png" => "PNG image",
                "jpeg" => "JPEG image",
                "webp" => "WebP image",
                "bmp" => "BMP image",
                "tiff" => "TIFF image",
                "gif" => "GIF image",
                "psd" => "Photoshop image",
                "psb" => "Photoshop large document",
                "xcf" => "GIMP image",
                "ora" => "OpenRaster image",
                "pcx" => "ZSoft PCX image",
                "dcx" => "ZSoft DCX image",
                "dds" => "DDS image",
                "svg" => "SVG image",
                "exr" => "OpenEXR image",
                "pdf" => "Portable Document Format",
                "jp2" => "JPEG 2000 image",
                "jxl" => "JPEG XL image",
                "avif" => "AVIF image",
                "heic" => "HEIF image",
                "icns" => "Apple Icon Image",
                "fits" => "Flexible Image Transport System",
                "dicom" => "DICOM image",
                "xcf-gz" | "xcf-bz2" | "xcf-xz" => "Compressed GIMP image",
                "tga" => "TarGA image",
                "qoi" => "QOI image",
                "pbm" => "PBM image",
                "pgm" => "PGM image",
                "ppm" => "PPM image",
                "pam" => "PAM image",
                "ico" => "Microsoft Windows icon",
                "cur" => "Microsoft Windows cursor",
                "ani" => "Microsoft Windows animated cursor",
                "raw" => "Raw image data",
                "gbr" => "GIMP brush",
                "gih" => "GIMP brush (animated)",
                "pat" => "GIMP pattern",
                "xhtml" => "Colored HTML text",
                _ => "Image",
            },
            extensions: f.extensions().iter().map(|e| (*e).to_owned()).collect(),
            native: f.is_native(),
            can_write: f.can_write(),
        })
        .collect()
}
mod plugin_host;
#[cfg(feature = "wasm")]
mod plugin_package;
#[cfg(feature = "wasm")]
pub use plugin_package::{install_plugin, installed_plugins, remove_plugin, PluginPackage};
mod param_record;
mod plugin_record;
pub use plugin_host::{choose_implementations, load_plugins, register_implementation, ProcessHost};
pub use clipboard::{buffer_names, clipboard_size, delete_buffer};

/// 剪貼簿內容的 PNG,給前端放上系統剪貼簿;空的回傳 `None`。
pub fn clipboard_png() -> Option<Vec<u8>> {
    let clip = clipboard::CLIPBOARD.lock().unwrap().clone()?;
    let e = MemEngine::new();
    let doc = e.inner.make_slot(clipboard::as_new_image(&clip).ok()?, false).id;
    let path = exchange_file();
    let done = e.execute(Command::ExportImage { doc, path: path.clone(), format: None, options: vec![] });
    let bytes = done.ok().and_then(|_| std::fs::read(&path).ok());
    let _ = std::fs::remove_file(path);
    bytes
}

/// 把 8 位元 RGBA 寫成 PNG(資源面板的 Open as Image 用)。
pub fn write_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) -> std::result::Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().and_then(|mut writer| writer.write_image_data(rgba)).map_err(|e| e.to_string())
}

/// 系統剪貼簿上的圖片(PNG、JPEG…,依內容辨認)變成剪貼簿內容。
pub fn set_clipboard_image_file(bytes: &[u8], extension: &str) -> gimp_engine::Result<()> {
    let path = exchange_file().with_extension(extension);
    std::fs::write(&path, bytes).map_err(EngineError::Io)?;
    let e = MemEngine::new();
    let opened = e.execute(Command::OpenDocument { path: path.clone() });
    let _ = std::fs::remove_file(path);
    let doc = *opened?.created_docs.first().ok_or_else(|| EngineError::NotAllowed("the image cannot be read".into()))?;
    let layer = e.document(doc)?.layers.first().map(|l| l.id).ok_or_else(|| EngineError::NotAllowed("the image is empty".into()))?;
    let st = e.inner.slot(doc)?.core.lock().unwrap().state().clone();
    *clipboard::CLIPBOARD.lock().unwrap() = Some(Arc::new(clipboard::copy(&st, doc, layer)?));
    Ok(())
}

fn exchange_file() -> std::path::PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!("gimp-rust-clipboard-{}-{}.png", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}
mod layermask;
mod selection;
mod cold;
mod composite;
mod crop;
mod imgxform;
mod scale;
mod blend;
mod bmp_format;
mod psd_descriptor;
mod psd_editable;
mod psd_export;
mod psd_format;
mod psd_adjustments;
mod psd_layerdata;
mod psd_lut;
mod psd_patterns;
mod psd_resources;
mod psd_smart;
mod psd_vector;
mod smart;
mod gif_format;
mod tiff_format;
mod webp_anim;
mod colorprocs;
mod gegl_random;
mod gimptext;
mod halo;
mod warp;
mod c2g;
mod stress;
mod tonemap;
mod fattal02;
mod warp_anim;
mod mantiuk06;
mod channel;
mod path;
mod trace;
mod histogram;
mod nbhd;
mod merge;
mod linear;
mod linked;
mod dynamics;
mod import;
mod simple_formats;
mod ink;
mod mode;
mod png_format;
mod raster_formats;
mod xcf;
mod avif_format;
mod animation;
pub use animation::duration as frame_duration;
mod dds_format;
mod decompose;
mod smooth;
mod wavelet;
mod heif_format;
mod icns_format;
mod jp2_format;
mod jxl_format;
mod pdf_format;
mod dicom_format;
mod exr_format;
mod fits_format;
mod svg_format;
mod ora_format;
mod pcx_format;
mod zipfile;
/// 不壓縮的 zip(色盤的 `.kpl` 匯出用)。
pub use zipfile::write as write_zip;
/// Curve Bend 的圖層要上下各加大幾列;`args` 與 `gimp:curve-bend` 相同。
pub fn curve_bend_extents(args: &gimp_engine::extension::Args, width: u32, height: u32) -> (u32, u32) {
    nbhd::bend_extents(args, width, height)
}
mod xcf_compressed;
mod xcf_filters;
pub use xcf_compressed::is_xcf_path;
mod polygon;
mod preview;
mod transform;
mod transform_resize;
mod procs;
mod state;
mod svg_paths;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, RwLock};

/// Largest pixel buffer `layer_preview` / `read_layer` will allocate (256 MiB).
const MAX_READ_BYTES: usize = 256 << 20;

use gimp_engine::command::{CommandOutcome, ProcedureCall};
use gimp_engine::Rgba;
use gimp_engine::engine::{FormatInfo, RecoverableDocument};
use gimp_engine::extension::{LoadedContent, LoadedImage, LoadedLayer, LossKind, LossWarning, PixelBuffer, SaveInput};
use gimp_engine::model::DocumentSnapshot;
use gimp_engine::render::{DisplayFormat, RenderBatch, RenderRequest, TileVersion};
use gimp_engine::undo::HistoryStep;
use gimp_engine::{
    BlendMode, Command, DocId, Engine, EngineError, EngineEvent, FileFormat, Guide, GuideStyle, HistoryId, LayerId, Orientation, ProcedureInfo,
    ProcedureRegistry, Rect, Result, Revision, Size, SubscribeOptions, TaskHandle, TaskId, TaskState, TileCoord,
    Transaction, TransactionId, UndoState, Value,
};
use gimp_engine::event::MessageLevel;
use gimp_engine::ids::{ProfileId, RecoveryId};

use gimp_engine::{Interpolation, Point, Projective};
use gimp_engine::command::WandOptions;
use apply::{apply, label_of, Env, Work};
use composite::{composite_l0, CompositeCache};
use state::{Layer, Link, State, STORE_TILE};

pub use composite::{profile, DISPLAY_TILE};
pub use text::{caret_index_at as text_caret_index_at, caret_position as text_caret_position, caret_vertical as text_caret_vertical};
pub use colorprocs::{curve_samples, curve_samples_typed};
pub use nbhd::{lab_to_rgb, rgb_to_lab};
pub use colorprocs::{hsv_to_rgb, rgb_to_hsv};
pub use colormgmt::{builtin_profile, ink_to_srgb, is_srgb_profile, profile_name, srgb_to_ink};
pub use histogram::{Histogram, HistogramChannel, BINS as HISTOGRAM_BINS};

/// 檢查描述檔位元組能不能當作軟校樣的模擬描述檔(只要是有效的 ICC)。
pub fn check_simulation_profile(bytes: &[u8]) -> gimp_engine::Result<()> {
    colormgmt::validate_any(bytes)
}

/// 檢查描述檔位元組能不能當作文件的描述檔(RGB 文件要 RGB 描述檔,灰階要灰階描述檔)。
pub fn check_profile(bytes: &[u8], gray: bool) -> gimp_engine::Result<()> {
    colormgmt::validate(bytes, gray)
}

// ───────────────────────── 內部結構 ─────────────────────────

struct Step {
    id: HistoryId,
    label: String,
    after: Arc<State>,
    /// 前一個狀態只為了復原而留著的位元組(`history::retained`)。
    bytes: u64,
}

struct Core {
    initial: Arc<State>,
    initial_id: HistoryId,
    steps: Vec<Step>,
    /// 已套用的步驟數。
    current: usize,
    revision: Revision,
    saved: Option<HistoryId>,
    /// 對稱繪畫的軸(自訂參考線):不屬於任何歷史狀態,Undo / Redo 不影響。
    mirror_guides: Vec<Guide>,
    /// 另存新檔後的文件名稱(名稱不屬於歷史狀態,Undo 不會改回去)。
    name: Option<String>,
    /// 軟校樣設定:同 GIMP,不屬於歷史狀態(不可還原的 parasite)。
    simulation: gimp_engine::Simulation,
}

impl Core {
    /// 裁切後的搬移,規則同一般參考線(`gimp_image_crop`)。
    fn shift_mirror_guides(&mut self, rect: Rect) {
        for g in &mut self.mirror_guides {
            g.position -= if g.orientation == Orientation::Horizontal { rect.y } else { rect.x };
        }
        self.mirror_guides.retain(|g| {
            let max = if g.orientation == Orientation::Horizontal { rect.h } else { rect.w } as i32;
            (0..=max).contains(&g.position)
        });
    }
}

impl Core {
    fn state(&self) -> &Arc<State> {
        if self.current == 0 { &self.initial } else { &self.steps[self.current - 1].after }
    }

    fn history_id(&self) -> HistoryId {
        if self.current == 0 { self.initial_id } else { self.steps[self.current - 1].id }
    }
}

/// 開啟中的交易發布出來的即時預覽。
///
/// 鎖的順序一律是 `preview` → `cache` → `core`(提交與預覽渲染都遵守),所以不會死結。
struct Preview {
    /// 交易最近一次 `execute` 之後的工作狀態(`Arc` 快照,與工作副本共享分塊,COW)。
    state: Arc<State>,
    /// 預覽專用的顯示快取:第一次需要時才從已提交的快取複製(分塊以 `Arc` 共享,很便宜),之後只失效被改的區域。
    /// 提交時直接取代已提交的快取,所以使用者剛看過的分塊不必再算一次。
    cache: Option<CompositeCache>,
    /// 快取還沒建立前累積的髒區域,建立時補套。
    backlog: Vec<Rect>,
    /// 交易動過的全部區域(放棄交易時通知前端重拉)。
    touched: Option<Rect>,
    /// 只移動圖層時的低解析度預覽。
    moving: preview::MovePreview,
}

/// 顯示的色彩管理:只轉這次要回傳的分塊(`unchanged` 的前端已經有),版本號沿用(設定一變就清快取、換新版本號)。
/// 灰階文件:線性文件的顯示分塊是 sRGB 編碼,與灰階描述檔的曲線對不上,當作內建灰階(不轉)。
fn display_color(slot: &DocSlot, batch: &mut RenderBatch) {
    let (doc_profile, gray, simulation) = {
        let core = slot.core.lock().unwrap();
        let st = core.state();
        let gray = st.format.is_gray();
        let linear = st.color_space.transfer == gimp_engine::TransferFunction::Linear;
        (if gray && linear { None } else { st.icc_profile.clone() }, gray, core.simulation.clone())
    };
    let xform = {
        let mut d = slot.display.lock().unwrap();
        if d.built.as_ref().map(|(p, g, s, _)| (p, *g, s)) != Some((&doc_profile, gray, &simulation)) {
            let x = colormgmt::DisplayXform::new(doc_profile.as_deref().map(|v| v.as_slice()), gray, &d.settings, &simulation).ok().flatten();
            d.built = Some((doc_profile, gray, simulation, x.map(Arc::new)));
        }
        d.built.as_ref().and_then(|(_, _, _, x)| x.clone())
    };
    let visible = slot.components.lock().unwrap().visible;
    if visible != [true; 4] {
        for t in &mut batch.tiles {
            if let gimp_engine::TilePixels::Cpu(data) = &t.pixels {
                // 顯示分塊是 BGRA。
                let mut px = data.to_vec();
                for p in px.chunks_exact_mut(4) {
                    for (at, c) in [(2, 0), (1, 1), (0, 2)] {
                        if !visible[c] {
                            p[at] = 0;
                        }
                    }
                    if !visible[3] {
                        p[3] = 255;
                    }
                }
                t.pixels = gimp_engine::TilePixels::Cpu(px.into());
            }
        }
    }
    let clip = slot.display.lock().unwrap().settings.clip_warning;
    if let Some(x) = xform {
        use rayon::prelude::*;
        use gimp_engine::TilePixels;
        batch.tiles.par_iter_mut().for_each(|t| {
            if let TilePixels::Cpu(data) = &t.pixels {
                t.pixels = TilePixels::Cpu(x.apply(data));
            }
        });
    }
    if clip {
        clip_warning(slot, batch);
    }
}

/// 剪裁警告(`display-filter-clip-warning.c` 的 `convert_buffer`,各選項取預設值:陰影、高光、非有限值、含 alpha、
/// 含全透明)。合成快取只有 8 位元,所以要警告的分塊重新取浮點合成值;縮小層級取每格左上角那一點。
fn clip_warning(slot: &DocSlot, batch: &mut RenderBatch) {
    // 鎖的順序:preview → core。
    let pending = batch.pending.then(|| slot.preview.lock().unwrap().as_ref().map(|p| p.state.clone())).flatten();
    let state = pending.unwrap_or_else(|| slot.core.lock().unwrap().state().clone());
    if !state.format.is_float() {
        return;
    }
    // 和一般合成一樣先投影:濾鏡堆疊與群組的結果才會算進去。
    let state = state.projected();
    let tile = composite::DISPLAY_TILE;
    for t in &mut batch.tiles {
        let gimp_engine::TilePixels::Cpu(data) = &t.pixels else { continue };
        let mut px = data.to_vec();
        let span = 1u32 << t.key.level;
        // 這個顯示分塊涵蓋 span × span 個第 0 層分塊。
        for (i, j) in (0..span).flat_map(|j| (0..span).map(move |i| (i, j))) {
            let (tx, ty) = (t.key.tx * span + i, t.key.ty * span + j);
            if tx * tile >= state.size.w || ty * tile >= state.size.h {
                continue;
            }
            let c = fcomp::compose_tile(&state, tx, ty, None, Some(state.layers.len()));
            let values = fcomp::unpremultiply(&c.snapshot.expect("a snapshot was asked for"));
            for y in (0..c.h).step_by(span as usize) {
                for x in (0..c.w).step_by(span as usize) {
                    let (ox, oy) = ((i * tile + x) / span, (j * tile + y) / span);
                    if ox >= t.width || oy >= t.height {
                        continue;
                    }
                    let at = ((y * c.w + x) * 16) as usize;
                    let v: [f32; 4] = std::array::from_fn(|k| f32::from_le_bytes(values[at + k * 4..at + k * 4 + 4].try_into().expect("4 bytes")));
                    // 交錯色依畫面像素,8 px 一格。
                    let alternate = ((t.key.tx * t.tile_size + ox + t.key.ty * t.tile_size + oy) >> 3) & 1 != 0;
                    if let Some(bgr) = warning_color(v, alternate) {
                        let o = ((oy * t.width + ox) * 4) as usize;
                        px[o..o + 4].copy_from_slice(&[bgr[0], bgr[1], bgr[2], 255]);
                    }
                }
            }
        }
        t.pixels = gimp_engine::TilePixels::Cpu(px.into());
    }
}

/// 一個像素的警告色(BGR);沒超出範圍時 `None`。
fn warning_color(v: [f32; 4], alternate: bool) -> Option<[u8; 3]> {
    const SHADOWS: [f32; 3] = [0.25, 0.25, 1.0];
    const HIGHLIGHTS: [f32; 3] = [1.0, 0.25, 0.25];
    const BOGUS: [f32; 3] = [1.0, 1.0, 0.25];
    let mut hit: Vec<[f32; 3]> = Vec::new();
    if v.iter().any(|c| !c.is_finite()) {
        hit.push(BOGUS);
    } else {
        if v.iter().any(|&c| c < 0.0) {
            hit.push(SHADOWS);
        }
        if v.iter().any(|&c| c > 1.0) {
            hit.push(HIGHLIGHTS);
        }
    }
    if hit.is_empty() {
        return None;
    }
    let mut color: [f32; 3] = std::array::from_fn(|k| hit.iter().map(|c| c[k]).sum::<f32>() / hit.len() as f32);
    if alternate {
        let other = if color.iter().all(|&c| c <= 0.5) { 1.0 } else { 0.0 };
        color = color.map(|c| 0.75 * c + 0.25 * other);
    }
    Some([2, 1, 0].map(|k| (color[k] * 255.0 + 0.5) as u8))
}

struct DocSlot {
    id: DocId,
    core: Mutex<Core>,
    cache: Mutex<CompositeCache>,
    preview: Mutex<Option<Preview>>,
    interactive: AtomicBool,
    draft_once: AtomicBool,
    draft: Mutex<Option<RenderBatch>>,
    /// 尚未套用的變形預覽(不屬於任何交易);鎖的順序在 `core` 之前。
    transforming: Mutex<Option<preview::MovePreview>>,
    preview_style: Mutex<Option<f32>>,
    /// 每份文件單一寫入者。
    busy: AtomicBool,
    next_layer_id: Arc<AtomicU64>,
    next_history: AtomicU64,
    snapshot: RwLock<DocumentSnapshot>,
    /// 顯示的色彩管理(螢幕描述檔、軟校樣):不屬於文件狀態,不進 Undo。
    display: Mutex<DisplayState>,
    /// Channels dock 的分量開關(不進 Undo)。
    components: Mutex<gimp_engine::command::Components>,
    /// View > Show All 的畫面(見 `render_bounds`)。
    expanded: Mutex<Option<Expanded>>,
}

/// 把畫布換成任意範圍後的合成:`source` 換了或範圍變了就整個重做(顯示模式,不追蹤髒區域)。
struct Expanded {
    source: Arc<State>,
    bounds: Rect,
    shifted: State,
    cache: CompositeCache,
}

/// 顯示設定與依文件描述檔建好的轉換(文件描述檔變了才重建)。
#[derive(Default)]
struct DisplayState {
    settings: gimp_engine::command::DisplayColor,
    built: Option<(Option<Arc<Vec<u8>>>, bool, gimp_engine::Simulation, Option<Arc<colormgmt::DisplayXform>>)>,
}

struct Subscriber {
    tx: SyncSender<EngineEvent>,
    lagged: AtomicBool,
}

struct TaskInner {
    id: TaskId,
    state: Mutex<TaskState>,
    cancel: Arc<AtomicBool>,
    done: Condvar,
    result: Mutex<Option<Result<CommandOutcome>>>,
}

struct Inner {
    undo_size: AtomicU64,
    /// 超過記憶體上限時仍至少保留的復原步數(`undo-levels`)。
    undo_levels: AtomicU64,
    /// 新影像的格線(GIMP 的 Default Image Grid)。
    default_grid: Mutex<gimp_engine::Grid>,
    background_name: Mutex<Option<String>>,
    docs: Mutex<HashMap<DocId, Arc<DocSlot>>>,
    tasks: Mutex<HashMap<TaskId, Arc<TaskInner>>>,
    subs: Mutex<Vec<Subscriber>>,
    registry: ProcedureRegistry,
    brushes: brush::BrushLibrary,
    formats: Vec<Arc<dyn FileFormat>>,
    next_doc: AtomicU64,
    next_tx: AtomicU64,
    next_task: AtomicU64,
    /// GIMP 的背景色(context):沒有 Alpha 色版的圖層清除、橡皮擦與放大時用它。由前端同步,預設白色。
    background: Mutex<Rgba>,
}

/// 命令執行的控制資訊(取消旗標與所屬任務)。
struct Ctl {
    cancel: Arc<AtomicBool>,
    task: Option<TaskId>,
}

/// Pattern Stroke 濾鏡可用的圖樣由應用層提供。
pub use nbhd::styles::set_pattern_source;

#[derive(Clone)]
pub struct MemEngine {
    inner: Arc<Inner>,
}

/// 測試與基準用的內部統計。
#[derive(Clone, Copy, Debug)]
pub struct Stats {
    pub allocated_storage_tiles: usize,
    pub cached_display_tiles: usize,
    pub display_tiles_recomputed: u64,
    /// 累計實際混合的圖層次數(分塊 × 圖層)。前綴快取命中時會明顯變少。
    pub layer_blends: u64,
    /// 前綴快取目前佔用的位元組數。
    pub prefix_bytes: usize,
    /// 顯示分塊快取目前佔用的位元組數。
    pub display_bytes: usize,
    pub history_steps: usize,
}

impl Default for MemEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl MemEngine {
    /// 濾鏡沒指定 `filter-clip` 時裁不裁切。
    pub fn clips_by_default(&self, procedure: &str) -> bool {
        crate::apply::clips_by_default(&self.inner.registry, procedure)
    }

    /// 設定背景色(GIMP 的 context 背景):沒有 Alpha 色版的圖層清除、橡皮擦與放大圖層時用它,
    /// 以及 *Remove Alpha Channel* 墊底。不屬於任何文件,不進 Undo。
    pub fn set_background(&self, color: Rgba) {
        *self.inner.background.lock().unwrap() = color;
    }

    /// *Image > Duplicate*:把 `src` 引擎裡的文件複製成這個引擎的新文件(分塊是 COW,很便宜)。
    pub fn duplicate_from(&self, src: &MemEngine, doc: DocId) -> Result<DocId> {
        self.inner.duplicate_from(&src.inner, doc)
    }

    /// Warp 工具的 Create Animation:`src` 引擎裡的圖層經位移圖變成這個引擎的新文件(`frames` 格,見 `warp_anim.rs`)。
    pub fn warp_animation_from(&self, src: &MemEngine, doc: DocId, layer: LayerId, map: &gimp_engine::warp::WarpMap, interpolation: Interpolation, frames: u32) -> Result<DocId> {
        let st = src.inner.slot(doc)?.core.lock().unwrap().state().clone();
        let slot = self.inner.make_slot(warp_anim::animation_state(&st, layer, map, interpolation, frames)?, false);
        Ok(slot.id)
    }

    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                docs: Mutex::default(),
                tasks: Mutex::default(),
                subs: Mutex::default(),
                registry: {
                    let mut registry = procs::builtin_registry();
                    plugin_host::register(&mut registry);
                    registry
                },
                brushes: brush::BrushLibrary::default(),
                formats: builtin_formats(),
                undo_size: AtomicU64::new(history::default_size()),
                undo_levels: AtomicU64::new(history::MIN_STEPS as u64),
                default_grid: Mutex::default(),
                background_name: Mutex::default(),
                next_doc: AtomicU64::new(1),
                next_tx: AtomicU64::new(1),
                next_task: AtomicU64::new(1),
                background: Mutex::new(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
            }),
        }
    }

    /// 尚未套用的變形會把圖層畫到哪裡(文件座標的外框);View > Show All 用它擴大顯示範圍。
    pub fn transform_preview_extent(&self, doc: DocId) -> Option<Rect> {
        let slot = self.inner.slot(doc).ok()?;
        let (layer, matrix) = slot.transforming.lock().unwrap().as_ref()?.transform()?;
        let core = slot.core.lock().unwrap();
        let l = core.state().layers.iter().find(|l| l.id == layer)?;
        Some(transform::transformed_bounds(&matrix, Rect::new(l.offset.x, l.offset.y, l.size.w, l.size.h)))
    }

    /// View > Show All:以 `bounds`(文件座標)當畫布合成。`request.region` 與分塊座標都相對於 `bounds` 的左上角;
    /// `include_pending` 時用開啟中交易的狀態或尚未套用的變形預覽。未包含:通道與 Quick Mask 的覆蓋色。
    pub fn render_bounds(&self, bounds: Rect, request: &RenderRequest, known: &[TileVersion]) -> Result<RenderBatch> {
        let slot = self.inner.slot(request.doc)?;
        if request.include_pending && request.format == DisplayFormat::Bgra8
            && let Some(t) = slot.transforming.lock().unwrap().as_mut()
                && (request.level == 0 || preview::MovePreview::supports(request.level)) {
                    let (committed, revision) = {
                        let core = slot.core.lock().unwrap();
                        (core.state().clone(), core.revision)
                    };
                    if !committed.has_groups() {
                        let mut batch = t.render(&committed, revision, request, known, Some(bounds));
                        display_color(&slot, &mut batch);
                        return Ok(batch);
                    }
                }
        let pending = request.include_pending.then(|| slot.preview.lock().unwrap().as_ref().map(|p| p.state.clone())).flatten();
        let (source, revision) = {
            let core = slot.core.lock().unwrap();
            (pending.clone().unwrap_or_else(|| core.state().clone()), core.revision)
        };
        let mut batch = {
            let mut guard = slot.expanded.lock().unwrap();
            if !guard.as_ref().is_some_and(|e| Arc::ptr_eq(&e.source, &source) && e.bounds == bounds) {
                let mut shifted = source.projected().into_owned();
                shifted.size = Size { w: bounds.w, h: bounds.h };
                for l in &mut shifted.layers {
                    l.offset = Point { x: l.offset.x - bounds.x, y: l.offset.y - bounds.y };
                }
                shifted.channels.clear();
                *guard = Some(Expanded { source, bounds, shifted, cache: CompositeCache::default() });
            }
            let e = guard.as_mut().expect("just built");
            e.cache.render(&e.shifted, revision, request, known)?
        };
        batch.pending = pending.is_some();
        display_color(&slot, &mut batch);
        Ok(batch)
    }

    fn render_untransformed(&self, slot: &Arc<DocSlot>, request: &RenderRequest, known: &[TileVersion]) -> Result<RenderBatch> {
        if request.include_pending && request.format == DisplayFormat::Bgra8
            && let Some(t) = slot.transforming.lock().unwrap().as_mut()
                && (request.level == 0 || preview::MovePreview::supports(request.level)) {
                    let (committed, revision) = {
                        let core = slot.core.lock().unwrap();
                        (core.state().clone(), core.revision)
                    };
                    if !committed.has_groups() {
                        return Ok(t.render(&committed, revision, request, known, None));
                    }
                }
        if request.include_pending
            && let Some(batch) = self.render_preview(slot, request, known)? {
                return Ok(batch);
            }
        // 先鎖快取再讀狀態:與 commit 的順序一致,所以看到的狀態與快取內容永遠相符。
        let mut cache = slot.cache.lock().unwrap();
        let (st, revision) = {
            let core = slot.core.lock().unwrap();
            (core.state().clone(), core.revision)
        };
        cache.render(&st, revision, request, known)
    }

    /// 即時預覽:有開啟中的交易發布過狀態時,用預覽快取渲染;否則回 `None`,由呼叫端改走已提交的路徑。
    fn render_preview(&self, slot: &DocSlot, request: &RenderRequest, known: &[TileVersion]) -> Result<Option<RenderBatch>> {
        let mut guard = slot.preview.lock().unwrap();
        let Some(p) = guard.as_mut() else { return Ok(None) };
        if preview::MovePreview::supports(request.level) && request.format == DisplayFormat::Bgra8 {
            let (committed, revision) = {
                let core = slot.core.lock().unwrap();
                (core.state().clone(), core.revision)
            };
            // 有群組時不走這條捷徑:群組的投影圖層不能以(圖層, 層級)為鍵重用。
            if committed.format.precision == gimp_engine::Precision::U8 && !committed.has_groups() && preview::only_offsets_differ(&committed, &p.state) {
                let state = p.state.clone();
                return Ok(Some(p.moving.render(&state, revision, request, known, None)));
            }
        }
        if p.cache.is_none() {
            let mut c = slot.cache.lock().unwrap().clone();
            for d in p.backlog.drain(..) {
                c.apply_dirty(d);
            }
            p.cache = Some(c);
        }
        let revision = slot.core.lock().unwrap().revision;
        let state = p.state.clone();
        let mut batch = p.cache.as_mut().expect("just created").render(&state, revision, request, known)?;
        batch.pending = true;
        Ok(Some(batch))
    }

    /// 開關合成的前綴快取(預設開)。關閉時每個分塊都從第 0 層重算,供基準對照與差異測試使用。
    pub fn set_prefix_cache(&self, doc: DocId, enabled: bool) -> Result<()> {
        let slot = self.inner.slot(doc)?;
        let mut cache = slot.cache.lock().unwrap();
        cache.no_prefix = !enabled;
        cache.clear();
        Ok(())
    }

    /// 設定前綴快取的記憶體上限(位元組)。超過時逐出最久沒用的分塊前綴。
    pub fn set_prefix_budget(&self, doc: DocId, bytes: usize) -> Result<()> {
        self.inner.slot(doc)?.cache.lock().unwrap().set_prefix_budget(bytes);
        Ok(())
    }

    /// 設定顯示分塊快取的記憶體上限(位元組)。每次 `render_tiles` 結束時逐出最久沒用的分塊。
    pub fn set_tile_budget(&self, doc: DocId, bytes: usize) -> Result<()> {
        self.inner.slot(doc)?.cache.lock().unwrap().set_tile_budget(bytes);
        Ok(())
    }

    /// The canvas may show a reduced filter result while the exact transaction runs.
    pub fn interactive_tiles(&self, request: &RenderRequest, known: &[TileVersion]) -> Result<RenderBatch> {
        let slot = self.inner.slot(request.doc)?;
        if request.include_pending && request.format == DisplayFormat::Bgra8 {
            slot.interactive.store(true, Ordering::Relaxed);
            if let Some(mut batch) = slot.draft.lock().unwrap().clone() {
                batch.tiles.retain(|t| {
                    if known.iter().any(|v| v.key == t.key && v.version == t.version) {
                        batch.unchanged.push(t.key);
                        false
                    } else {
                        true
                    }
                });
                return Ok(batch);
            }
            if slot.draft_once.swap(false, Ordering::Relaxed) && !slot.busy.load(Ordering::Relaxed) {
                let (state, revision) = {
                    let core = slot.core.lock().unwrap();
                    (core.state().clone(), core.revision)
                };
                if let Some(mut batch) = preview::canvas_draft(&state, request, revision) {
                    display_color(&slot, &mut batch);
                    return Ok(batch);
                }
            }
        }
        self.render_tiles(request, known)
    }

    /// Only the foreground document needs resident display and prefix caches.
    pub fn park_display_cache(&self, doc: DocId) -> Result<()> {
        let slot = self.inner.slot(doc)?;
        {
            let mut preview = slot.preview.lock().unwrap();
            if let Some(cache) = preview.as_mut().and_then(|p| p.cache.as_mut()) {
                cache.clear();
            }
        }
        slot.cache.lock().unwrap().park();
        slot.expanded.lock().unwrap().take();
        Ok(())
    }

    pub fn stats(&self, doc: DocId) -> Result<Stats> {
        let slot = self.inner.slot(doc)?;
        let preview = slot.preview.lock().unwrap();
        let committed = slot.cache.lock().unwrap();
        let core = slot.core.lock().unwrap();
        // 有預覽快取時它是複本的延伸(計數器接續已提交快取),所以回報它,數字才包含預覽期間的重算。
        let cache = preview.as_ref().and_then(|p| p.cache.as_ref()).unwrap_or(&committed);
        Ok(Stats {
            allocated_storage_tiles: core.state().allocated_tiles(),
            cached_display_tiles: cache.len(),
            display_tiles_recomputed: cache.recomputed,
            layer_blends: cache.layer_blends,
            prefix_bytes: cache.prefix_bytes(),
            display_bytes: cache.tile_bytes(),
            history_steps: core.steps.len(),
        })
    }

    /// Sample a committed layer without allocating a full-size pixel buffer. A zero or oversized `w` / `h` is an error.
    pub fn layer_preview(&self, doc: DocId, layer: LayerId, w: u32, h: u32) -> Result<Vec<u8>> {
        if w == 0 || h == 0 {
            return Err(EngineError::NotAllowed("the preview size must not be zero".into()));
        }
        let len = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).filter(|&n| n <= MAX_READ_BYTES);
        let len = len.ok_or_else(|| EngineError::NotAllowed("the preview is too large".into()))?;
        let slot = self.inner.slot(doc)?;
        let st = slot.core.lock().unwrap().state().clone();
        let layer = st.layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
        // 有非破壞性濾鏡時縮圖顯示套用後的像素。
        let tiles = layer.effected.as_ref().map_or(&layer.tiles, |e| &e.tiles);
        // 超出圖層的濾鏡輸出原點在圖層左上角之外;縮圖只看圖層範圍。
        let grow = layer.effected.as_ref().map_or_else(Default::default, |e| e.grow);
        let mut pixels = vec![0; len];
        for y in 0..h {
            for x in 0..w {
                let lx = ((2 * x as u64 + 1) * layer.size.w as u64 / (2 * w as u64)) as u32 + grow.left;
                let ly = ((2 * y as u64 + 1) * layer.size.h as u64 / (2 * h as u64)) as u32 + grow.top;
                let coord = TileCoord { tx: (lx / STORE_TILE) as _, ty: (ly / STORE_TILE) as _ };
                if let Some(tile) = tiles.get(&coord) {
                    let src = ((ly % STORE_TILE * STORE_TILE + lx % STORE_TILE) as usize) * layer.bpp;
                    let dst = ((y * w + x) * 4) as usize;
                    pixels[dst..dst + 4].copy_from_slice(&px8(&tile[src..src + layer.bpp], layer.raw));
                }
            }
        }
        Ok(pixels)
    }

    /// 圖層遮罩縮成 `w` × `h` 的灰階圖(RGBA8,不透明):Layers 面板的遮罩格。沒有遮罩的圖層全黑。
    pub fn mask_preview(&self, doc: DocId, layer: LayerId, w: u32, h: u32) -> Result<Vec<u8>> {
        if w == 0 || h == 0 {
            return Err(EngineError::NotAllowed("the preview size must not be zero".into()));
        }
        let len = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).filter(|&n| n <= MAX_READ_BYTES);
        let len = len.ok_or_else(|| EngineError::NotAllowed("the preview is too large".into()))?;
        let slot = self.inner.slot(doc)?;
        let st = slot.core.lock().unwrap().state().clone();
        let layer = st.layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
        let mut pixels = vec![255u8; len];
        for y in 0..h {
            for x in 0..w {
                let lx = ((2 * x as u64 + 1) * layer.size.w as u64 / (2 * w as u64)) as u32;
                let ly = ((2 * y as u64 + 1) * layer.size.h as u64 / (2 * h as u64)) as u32;
                let coord = TileCoord { tx: (lx / STORE_TILE) as _, ty: (ly / STORE_TILE) as _ };
                let tile = layer.mask.as_ref().and_then(|m| m.tiles.get(&coord));
                let v = tile.map_or(0, |t| layermask::get8(t, (ly % STORE_TILE * STORE_TILE + lx % STORE_TILE) as usize));
                let at = ((y * w + x) * 4) as usize;
                pixels[at..at + 3].fill(v);
            }
        }
        Ok(pixels)
    }

    /// 選取遮罩縮成 `w` × `h` 的灰階圖(RGBA8,R = G = B = 選取程度,不透明):Selection Editor 的預覽。
    /// 取樣是最近點;沒有選取範圍時全黑(`gimp_selection_editor` 顯示的是空的遮罩通道)。
    pub fn selection_preview(&self, doc: DocId, w: u32, h: u32) -> Result<Vec<u8>> {
        if w == 0 || h == 0 {
            return Err(EngineError::NotAllowed("the preview size must not be zero".into()));
        }
        let len = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).filter(|&n| n <= MAX_READ_BYTES);
        let len = len.ok_or_else(|| EngineError::NotAllowed("the preview is too large".into()))?;
        let slot = self.inner.slot(doc)?;
        let st = slot.core.lock().unwrap().state().clone();
        let mut pixels = vec![255u8; len];
        for y in 0..h {
            for x in 0..w {
                let sx = ((2 * x as u64 + 1) * st.size.w as u64 / (2 * w as u64)) as i32;
                let sy = ((2 * y as u64 + 1) * st.size.h as u64 / (2 * h as u64)) as i32;
                let v = st.selection.as_ref().map_or(0, |s| s.get(sx, sy));
                let at = ((y * w + x) * 4) as usize;
                pixels[at..at + 3].fill(v);
            }
        }
        Ok(pixels)
    }

    /// 單一圖層在 `region`(文件座標)內的像素(RGBA8 非預乘,圖層外為全透明)與圖層在文件中的範圍。成本只與
    /// `region` 成正比,給檢色用。讀的是已提交的內容。
    pub fn read_layer(&self, doc: DocId, layer: LayerId, region: Rect) -> Result<(PixelBuffer, Rect)> {
        let slot = self.inner.slot(doc)?;
        let st = slot.core.lock().unwrap().state().clone();
        let l = st.layers.iter().find(|l| l.id == layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
        let bounds = Rect::new(l.offset.x, l.offset.y, l.size.w, l.size.h);
        let len = (region.w as usize).checked_mul(region.h as usize).and_then(|n| n.checked_mul(4)).filter(|&n| n <= MAX_READ_BYTES);
        let mut data = vec![0u8; len.ok_or_else(|| EngineError::NotAllowed("the region is too large".into()))?];
        let s = STORE_TILE as i32;
        for y in 0..region.h as i32 {
            for x in 0..region.w as i32 {
                let (lx, ly) = (region.x + x - l.offset.x, region.y + y - l.offset.y);
                if lx < 0 || ly < 0 || lx >= l.size.w as i32 || ly >= l.size.h as i32 {
                    continue;
                }
                let Some(tile) = l.tiles.get(&TileCoord { tx: (lx / s) as _, ty: (ly / s) as _ }) else { continue };
                let src = (((ly % s) * s + lx % s) as usize) * l.bpp;
                let dst = ((y * region.w as i32 + x) * 4) as usize;
                data[dst..dst + 4].copy_from_slice(&px8(&tile[src..src + l.bpp], l.raw));
            }
        }
        Ok((PixelBuffer { size: Size { w: region.w, h: region.h }, format: gimp_engine::PixelFormat::RGBA8, data }, bounds))
    }

    /// 跨影像仿製的來源像素:`layer`(`None` = 整張影像的合成)以 R'G'B'A f32 讀出,保留來源的位元深度;回傳它在那張
    /// 影像裡的左上角。
    pub fn source_pixels(&self, doc: DocId, layer: Option<LayerId>) -> Result<(PixelBuffer, gimp_engine::Point)> {
        let slot = self.inner.slot(doc)?;
        let st = slot.core.lock().unwrap().state().clone();
        let l = match layer {
            Some(id) => Some(st.layers.iter().find(|l| l.id == id).ok_or(EngineError::LayerNotFound(doc, id))?),
            None => None,
        };
        let area = l.map_or(Rect::new(0, 0, st.size.w, st.size.h), |l| Rect::new(l.offset.x, l.offset.y, l.size.w, l.size.h));
        let len = (area.w as usize).checked_mul(area.h as usize).and_then(|n| n.checked_mul(16)).filter(|&n| n <= MAX_READ_BYTES);
        let mut data = Vec::with_capacity(len.ok_or_else(|| EngineError::NotAllowed("the source image is too large".into()))?);
        let mut put = |p: [f32; 4]| data.extend(p.iter().flat_map(|v| v.to_le_bytes()));
        match l {
            Some(l) => {
                let mut raw = [0; 16];
                for y in 0..area.h as i32 {
                    for x in 0..area.w as i32 {
                        raw = [0; 16];
                        clone::read(l, x, y, &mut raw[..l.bpp]);
                        put(clone::perceptual(&raw[..l.bpp], l.raw));
                    }
                }
                let _ = raw;
            }
            None => merged_linear(&st, area).into_iter().for_each(|p| put([fcomp::encode(p[0]), fcomp::encode(p[1]), fcomp::encode(p[2]), p[3]])),
        }
        let buffer = PixelBuffer { size: Size { w: area.w, h: area.h }, format: gimp_engine::PixelFormat::RGBA_F32, data };
        Ok((buffer, gimp_engine::Point { x: area.x, y: area.y }))
    }

    /// 復原歷史的記憶體上限(位元組);下一次提交起生效。
    pub fn set_undo_size(&self, bytes: u64) {
        self.inner.undo_size.store(bytes, Ordering::Relaxed);
    }

    /// 沒有偏好設定時的復原記憶體上限(位元組)。
    pub fn default_undo_size() -> u64 {
        history::default_size()
    }

    /// 復原歷史至少保留的步數;下一次提交起生效。
    pub fn set_undo_levels(&self, steps: u64) {
        self.inner.undo_levels.store(steps, Ordering::Relaxed);
    }

    /// 之後用 `NewDocument` 建立的影像採用的格線(開啟的檔案仍用 GIMP 的內建預設,GIMP 則也套用這個設定)。
    pub fn set_default_grid(&self, grid: gimp_engine::Grid) {
        *self.inner.default_grid.lock().unwrap() = grid;
    }

    /// 之後用 `NewDocument` 建立的影像,底層圖層的名稱(介面語言的譯名,GIMP 也是建立時就翻);沒設定是 "Background"。
    pub fn set_background_name(&self, name: &str) {
        *self.inner.background_name.lock().unwrap() = Some(name.to_owned());
    }

    /// 合成後的整張圖(RGBA8 非預乘),給匯出與測試用。
    pub fn flatten(&self, doc: DocId) -> Result<PixelBuffer> {
        let slot = self.inner.slot(doc)?;
        let st = slot.core.lock().unwrap().state().clone();
        Ok(flatten(&st))
    }

    /// 合成結果的 sRGB 8 位元 RGBA(取色用)。
    pub fn flatten_srgb8(&self, doc: DocId) -> Result<Vec<u8>> {
        let slot = self.inner.slot(doc)?;
        let st = slot.core.lock().unwrap().state().clone();
        let (_, _, mut rgba) = raster_formats::to_rgba8(flatten(&st))?;
        if st.color_space.transfer == gimp_engine::TransferFunction::Linear {
            let table: [u8; 256] = std::array::from_fn(|i| (fcomp::encode(i as f32 / 255.0).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            for p in rgba.chunks_exact_mut(4) {
                for c in &mut p[..3] {
                    *c = table[usize::from(*c)];
                }
            }
        }
        Ok(rgba)
    }
}

// ───────────────────────── Inner:核心邏輯 ─────────────────────────

impl Inner {
    fn slot(&self, doc: DocId) -> Result<Arc<DocSlot>> {
        self.docs.lock().unwrap().get(&doc).cloned().ok_or(EngineError::DocumentNotFound(doc))
    }

    fn emit(&self, ev: EngineEvent) {
        let mut subs = self.subs.lock().unwrap();
        subs.retain(|s| {
            if s.lagged.load(Ordering::Relaxed) {
                match s.tx.try_send(EngineEvent::Resync { doc: None }) {
                    Ok(()) => s.lagged.store(false, Ordering::Relaxed),
                    Err(TrySendError::Full(_)) => return true,
                    Err(TrySendError::Disconnected(_)) => return false,
                }
            }
            match s.tx.try_send(ev.clone()) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) => {
                    s.lagged.store(true, Ordering::Relaxed);
                    true
                }
                Err(TrySendError::Disconnected(_)) => false,
            }
        });
    }

    /// 算好剛載入的圖層的效果堆疊(命令之外沒有別的地方會算)。
    fn with_effects(&self, st: State, doc: DocId) -> Result<State> {
        let mut st = st;
        self.open_embedded(&mut st, doc);
        // 不認得或不能非破壞性使用的程序丟掉,檔案其餘部分照常打開。
        for l in &mut st.layers {
            l.effects.retain(|e| self.registry.get(&e.procedure).is_some_and(|p| p.info().effect_capable));
        }
        // 群組的範圍由後代決定,濾鏡要在它之後算。
        if st.has_groups() {
            st.refresh_groups();
        }
        // 濾鏡帶混合模式時要配新的圖層 ID,不能和載入的圖層撞號。
        let next = st.layers.iter().map(|l| l.id.0).max().unwrap_or(0) + 1;
        let mut work = Work::new(st, Arc::new(AtomicU64::new(next)));
        let env = Env { doc, registry: &self.registry, brushes: &self.brushes, is_cancelled: &|| false, progress: &|_, _| {}, active: [true; 4] };
        apply::refresh_effects(&mut work, &env)?;
        Ok(work.state)
    }

    fn make_slot(&self, st: State, saved: bool) -> Arc<DocSlot> {
        let id = DocId(self.next_doc.fetch_add(1, Ordering::Relaxed));
        let max_layer = st.layers.iter().map(|l| l.id.0).max().unwrap_or(0);
        let initial_id = HistoryId(0);
        let st = Arc::new(st);
        let snapshot = Arc::new(st.info(id, Revision(0), initial_id, saved.then_some(initial_id)));
        let slot = Arc::new(DocSlot {
            components: Default::default(),
            id,
            core: Mutex::new(Core {
                initial: st,
                initial_id,
                steps: vec![],
                current: 0,
                revision: Revision(0),
                saved: saved.then_some(initial_id),
                mirror_guides: vec![],
                name: None,
                simulation: Default::default(),
            }),
            cache: Mutex::default(),
            preview: Mutex::new(None),
            interactive: AtomicBool::new(false),
            draft_once: AtomicBool::new(true),
            draft: Mutex::new(None),
            transforming: Mutex::new(None),
            preview_style: Mutex::new(None),
            busy: AtomicBool::new(false),
            next_layer_id: Arc::new(AtomicU64::new(max_layer + 1)),
            next_history: AtomicU64::new(1),
            snapshot: RwLock::new(snapshot),
            display: Mutex::default(),
            expanded: Mutex::new(None),
        });
        self.docs.lock().unwrap().insert(id, slot.clone());
        self.emit(EngineEvent::DocumentOpened(id));
        slot
    }

    /// `file_import_image`:開 XCF 以外的檔案後依匯入設定提升精度(加抖色)、補 Alpha;索引色影像不做。
    /// 這些不是復原步驟,影像也不算改過。
    fn import_conversions(self: &Arc<Self>, slot: &Arc<DocSlot>, path: &std::path::Path, options: &[(String, gimp_engine::Value)], ctl: Ctl) -> Result<()> {
        let on = |name: &str| options.iter().any(|(k, v)| k == name && matches!(v, gimp_engine::Value::Bool(true)));
        let (promote, add_alpha) = (on("import-promote-float"), on("import-add-alpha"));
        let doc = slot.id;
        let info = slot.snapshot.read().unwrap().clone();
        if !(promote || add_alpha) || info.colormap.is_some() || is_xcf_path(path) {
            return Ok(());
        }
        let rasters = info.layers.iter().filter(|l| matches!(l.kind, gimp_engine::LayerKind::Raster));
        let float_linear = info.format.precision == gimp_engine::Precision::F32 && info.color_space.transfer == gimp_engine::TransferFunction::Linear;
        let mut tx = self.begin(doc, "Import", ctl)?;
        if promote && !float_linear {
            let from_u8 = info.format.precision == gimp_engine::Precision::U8 && info.color_space.transfer != gimp_engine::TransferFunction::Linear;
            // 高精度在本引擎需要線性光混色(開高精度檔案時相同)。
            if let Some(work) = tx.work.as_mut() {
                work.state.blend_space = gimp_engine::BlendSpace::Linear;
            }
            tx.execute_inner(Command::ConvertPrecision { doc, precision: gimp_engine::Precision::F32, linear: true, dither: 0, text_dither: 0 })?;
            if on("import-promote-dither") && from_u8 {
                for l in rasters.clone() {
                    let args = [("linear", gimp_engine::Value::Bool(false)), ("gaussian", gimp_engine::Value::Bool(false))];
                    let color = ["red", "green", "blue"].map(|c| (c, gimp_engine::Value::Float(1.0 / 256.0)));
                    let filter = gimp_engine::ProcedureCall { name: "gimp:noise-rgb".into(), args: args.into_iter().chain(color).map(|(k, v)| (k.to_owned(), v)).collect() };
                    tx.execute_inner(Command::ApplyFilter { doc, layer: l.id, filter, region: None })?;
                }
            }
        }
        if add_alpha {
            for l in rasters.filter(|l| !l.has_alpha) {
                tx.execute_inner(Command::AddAlphaChannel { doc, layer: l.id })?;
            }
        }
        tx.commit_inner(CommandOutcome::default())?;
        let mut core = slot.core.lock().unwrap();
        core.initial = core.state().clone();
        core.steps.clear();
        core.current = 0;
        self.refresh_snapshot(slot, &core);
        Ok(())
    }

    fn refresh_snapshot(&self, slot: &DocSlot, core: &Core) {
        let mut info = core.state().info(slot.id, core.revision, core.history_id(), core.saved);
        info.guides.extend(core.mirror_guides.iter().copied());
        if let Some(n) = &core.name {
            info.name = n.clone();
        }
        info.simulation = core.simulation.clone();
        *slot.snapshot.write().unwrap() = Arc::new(info);
    }

    fn begin(self: &Arc<Self>, doc: DocId, label: &str, ctl: Ctl) -> Result<MemTx> {
        let slot = self.slot(doc)?;
        if slot.busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return Err(EngineError::DocumentBusy(doc));
        }
        let base = slot.core.lock().unwrap().state().clone();
        let mut work = Work::new((*base).clone(), slot.next_layer_id.clone());
        work.background = *self.background.lock().unwrap();
        Ok(MemTx {
            eng: self.clone(),
            slot,
            work: Some(work),
            label: label.to_owned(),
            id: TransactionId(self.next_tx.fetch_add(1, Ordering::Relaxed)),
            ctl,
        })
    }

    /// 提交交易:新增歷史步驟、失效快取、發事件。
    fn commit(&self, slot: &DocSlot, work: Work, label: &str) -> Revision {
        let Work { state, dirty, structure_changed, selection_changed, resized, cropped, xform, scaled, turned, activated, edited, .. } = work;
        if dirty.is_none() && !structure_changed && !selection_changed {
            return slot.core.lock().unwrap().revision;
        }
        // 只換了作用中圖層:寫進目前這一步,不新增步驟、不丟掉重做、不算有未存檔的修改。
        if activated && !edited {
            let mut core = slot.core.lock().unwrap();
            match core.current {
                0 => core.initial = Arc::new(state),
                n => core.steps[n - 1].after = Arc::new(state),
            }
            core.revision = Revision(core.revision.0 + 1);
            self.refresh_snapshot(slot, &core);
            let revision = core.revision;
            drop(core);
            self.emit(EngineEvent::StructureChanged { doc: slot.id, revision });
            return revision;
        }
        slot.transforming.lock().unwrap().take();
        let mut preview = slot.preview.lock().unwrap();
        let mut cache = slot.cache.lock().unwrap();
        let mut core = slot.core.lock().unwrap();
        if let Some(rect) = cropped {
            core.shift_mirror_guides(rect);
        }
        if let Some((op, old)) = xform {
            imgxform::map_guides(&mut core.mirror_guides, op, old);
        }
        if let Some((old, new)) = scaled {
            scale::map_guides(&mut core.mirror_guides, old, new);
        }
        if let Some((m, old, new)) = turned {
            imgxform::turn_guides(&mut core.mirror_guides, &m, old, new);
        }
        if state.layers.len() > 1 && state.layers.iter().zip(&core.state().layers).any(|(a, b)| a.id == b.id && a.opacity != b.opacity) {
            slot.draft_once.store(true, Ordering::Relaxed);
        }
        let keep = core.current;
        core.steps.truncate(keep);
        let id = HistoryId(slot.next_history.fetch_add(1, Ordering::Relaxed));
        // 連續改同一個文字圖層的文字只算一步(GIMP 的文字 Undo 也是這樣合併);新的歷史 ID 讓「有未存檔修改」的判斷仍然正確。
        let merge = label == "Edit Text" && core.steps.last().is_some_and(|s| s.label == "Edit Text" && s.after.active == state.active);
        if merge {
            let last = core.steps.last_mut().expect("checked");
            let bytes = last.bytes + history::retained(&last.after, &state);
            *last = Step { id, label: label.to_owned(), after: Arc::new(state), bytes };
        } else {
            let bytes = history::retained(core.state(), &state);
            core.steps.push(Step { id, label: label.to_owned(), after: Arc::new(state), bytes });
        }
        // 超過上限:最舊的一步併進起點。
        let limit = self.undo_size.load(Ordering::Relaxed);
        let mut total: u64 = core.steps.iter().map(|s| s.bytes).sum();
        let levels = self.undo_levels.load(Ordering::Relaxed) as usize;
        while core.steps.len() > history::MAX_STEPS || (core.steps.len() > levels && total > limit) {
            let oldest = core.steps.remove(0);
            total -= oldest.bytes;
            (core.initial, core.initial_id) = (oldest.after, oldest.id);
        }
        core.current = core.steps.len();
        core.revision = Revision(core.revision.0 + 1);
        // 預覽快取在每次 `execute` 後都已套用髒區域,內容就是最終狀態:直接接手,剛看過的分塊不必重算,版本號也不變。
        match preview.take() {
            // 畫布大小變了:所有快取分塊都對不上,整個丟掉。
            _ if resized => cache.clear(),
            Some(Preview { cache: Some(pc), .. }) => *cache = pc,
            _ => {
                if let Some(d) = dirty {
                    cache.invalidate(d);
                }
            }
        }
        self.refresh_snapshot(slot, &core);
        let (rev, hist) = (core.revision, core.history_id());
        drop((core, cache, preview));
        if structure_changed {
            self.emit(EngineEvent::StructureChanged { doc: slot.id, revision: rev });
        }
        if let Some(region) = dirty {
            self.emit(EngineEvent::PixelsChanged { doc: slot.id, revision: rev, region });
        }
        if selection_changed {
            self.emit(EngineEvent::SelectionChanged { doc: slot.id, revision: rev });
        }
        self.emit(EngineEvent::HistoryChanged { doc: slot.id, history: hist });
        rev
    }

    fn move_in_history(&self, doc: DocId, target: usize) -> Result<()> {
        let slot = self.slot(doc)?;
        slot.transforming.lock().unwrap().take();
        if slot.busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return Err(EngineError::DocumentBusy(doc));
        }
        let result = (|| {
            let mut cache = slot.cache.lock().unwrap();
            let mut core = slot.core.lock().unwrap();
            let target = target.min(core.steps.len());
            if target == core.current {
                return None;
            }
            let old = core.state().clone();
            core.current = target;
            core.revision = Revision(core.revision.0 + 1);
            let new = core.state().clone();
            let dirty = diff_dirty(&old, &new);
            let selection_changed = match (&old.selection, &new.selection) {
                (None, None) => false,
                (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                _ => true,
            };
            match dirty {
                Some(d) => cache.invalidate(d),
                None => cache.clear(),
            }
            self.refresh_snapshot(&slot, &core);
            Some((core.revision, core.history_id(), dirty, selection_changed))
        })();
        slot.busy.store(false, Ordering::Release);
        if let Some((rev, hist, dirty, selection_changed)) = result {
            self.emit(EngineEvent::StructureChanged { doc, revision: rev });
            let region = dirty.unwrap_or_else(|| {
                let s = slot.snapshot.read().unwrap().size;
                Rect::new(0, 0, s.w, s.h)
            });
            self.emit(EngineEvent::PixelsChanged { doc, revision: rev, region });
            if selection_changed {
                self.emit(EngineEvent::SelectionChanged { doc, revision: rev });
            }
            self.emit(EngineEvent::HistoryChanged { doc, history: hist });
        }
        Ok(())
    }

    fn find_format(&self, name: Option<&str>, path: &Path, header: Option<&[u8]>) -> Option<Arc<dyn FileFormat>> {
        let ext = path.extension().and_then(|e| e.to_str()).map(str::to_lowercase);
        self.formats
            .iter()
            .find(|f| {
                name.is_some_and(|n| f.name() == n)
                    || header.is_some_and(|h| f.probe(h))
                    || ext.as_deref().is_some_and(|e| f.extensions().contains(&e))
            })
            .cloned()
    }

    /// 依檔頭與副檔名找出格式並載入檔案。
    /// *Image > Duplicate*:把 `src` 引擎裡的文件複製成這個引擎的新文件(像素分塊是 COW,複製很便宜)。
    /// 新文件沒有歷史,視為有未存檔修改(GIMP 複製後 `gimp_image_dirty`),保留名稱與軟校樣設定。
    fn duplicate_from(&self, src: &Inner, doc: DocId) -> Result<DocId> {
        let slot = src.slot(doc)?;
        let (st, simulation) = {
            let core = slot.core.lock().unwrap();
            let mut st: State = (**core.state()).clone();
            if let Some(n) = &core.name {
                st.name = n.clone();
            }
            (st, core.simulation.clone())
        };
        let new = self.make_slot(st, false);
        let mut core = new.core.lock().unwrap();
        core.simulation = simulation;
        self.refresh_snapshot(&new, &core);
        Ok(new.id)
    }

    /// 連結圖層的像素:整個來源影像合併後的樣子(`gimp_link_layer_render_link`)。
    fn link_source(&self, path: &Path, doc: DocId) -> Result<(gimp_engine::extension::LoadedImage, PixelBuffer)> {
        let pixels = flatten(&self.with_effects(state_from_loaded(self.load_file(path)?)?, doc)?);
        Ok((self.load_file(path)?, pixels))
    }

    fn is_embedded(&self, doc: DocId, layer: LayerId) -> Result<bool> {
        let slot = self.slot(doc)?;
        let core = slot.core.lock().unwrap();
        let l = core.state().layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
        Ok(l.link.as_ref().is_some_and(|k| k.embedded.is_some()))
    }

    /// 智慧型物件:解碼內嵌的來源,PSD 讀入的另外依它擺放圖層。來源格式不支援時保留點陣,不當智慧型物件。
    fn open_embedded(&self, st: &mut State, doc: DocId) {
        for i in 0..st.layers.len() {
            let Some(link) = st.layers[i].link.clone() else { continue };
            let Some(embedded) = link.embedded.as_ref().filter(|e| e.image.is_none()) else { continue };
            let image = self.embedded_source(st, &link.path, &embedded.data, doc);
            match (image, embedded.pending) {
                (Ok(image), Some(pending)) => {
                    if smart::place_layer(st, i, image, pending).is_err() {
                        smart::unlink(&mut st.layers[i], pending.filters);
                    }
                }
                (Ok(image), None) => {
                    let embedded = smart::Embedded { data: embedded.data.clone(), pad: embedded.pad, image: Some(smart::pad_layer(&image, embedded.pad)), pending: None };
                    st.layers[i].link = Some(Arc::new(Link { embedded: Some(Arc::new(embedded)), ..(*link).clone() }));
                }
                (Err(_), Some(pending)) => smart::unlink(&mut st.layers[i], pending.filters),
                (Err(_), None) => {}
            }
        }
    }

    /// 來源檔合成成一層,轉成 `st` 的像素格式。
    fn embedded_source(&self, st: &State, name: &Path, data: &[u8], doc: DocId) -> Result<Layer> {
        let load = || {
            let format = self.find_format(None, name, Some(&data[..data.len().min(16)])).ok_or_else(|| EngineError::UnsupportedFormat(name.display().to_string()))?;
            format.load_with(&mut &data[..], Some(name), &Default::default())
        };
        let pixels = flatten(&self.with_effects(state_from_loaded(load()?)?, doc)?);
        let from = state_from_loaded(LoadedImage { layers: vec![], ..load()? })?;
        let mut fresh = Layer::new(st.layers.first().map_or(LayerId(1), |l| l.id), String::new(), pixels.size).with_format(from.format, from.light());
        write_pixels(&mut fresh, &pixels)?;
        merge::convert_layer(&fresh, &from, st)
    }

    fn load_file(&self, path: &Path) -> Result<gimp_engine::extension::LoadedImage> {
        self.load_file_with(path, &[])
    }

    fn load_file_with(&self, path: &Path, options: &[(String, Value)]) -> Result<gimp_engine::extension::LoadedImage> {
        let mut file = std::fs::File::open(path)?;
        let mut header = [0u8; 16];
        let n = file.read(&mut header)?;
        let fmt = self.find_format(None, path, Some(&header[..n])).ok_or_else(|| EngineError::UnsupportedFormat(path.display().to_string()))?;
        let mut file = std::fs::File::open(path)?;
        fmt.load_with(&mut file, Some(path), &options.iter().cloned().collect())
    }

    /// 執行任何命令(文件層級命令在這裡處理,其餘走隱含的單命令交易)。
    /// 鏡射軸(自訂參考線)的命令:立即生效、不進歷史。`SetMirrorGuide`,以及指向鏡射軸的 `MoveGuide` / `RemoveGuide`
    /// (拖曳移動工具抓到的軸);其他命令回 `None`。
    fn mirror_guide_command(&self, cmd: &Command) -> Option<Result<CommandOutcome>> {
        let (doc, key, position) = match *cmd {
            Command::SetMirrorGuide { doc, orientation, position } => (doc, Err(orientation), position),
            Command::MoveGuide { doc, guide, position } => (doc, Ok(guide), Some(position)),
            Command::RemoveGuide { doc, guide } => (doc, Ok(guide), None),
            _ => return None,
        };
        let slot = match self.slot(doc) {
            Ok(s) => s,
            Err(e) => return Some(Err(e)),
        };
        let revision = {
            let mut core = slot.core.lock().unwrap();
            let at = core.mirror_guides.iter().position(|g| match key {
                Ok(id) => g.id == id,
                Err(o) => g.orientation == o,
            });
            match (at, position, key) {
                (Some(i), Some(p), _) => core.mirror_guides[i].position = p,
                (None, Some(p), Err(orientation)) => {
                    let id = apply::next_guide_id();
                    core.mirror_guides.push(Guide { id, orientation, position: p, style: GuideStyle::Mirror });
                }
                (Some(i), None, _) => {
                    core.mirror_guides.remove(i);
                }
                // 不是鏡射軸的 id:交給一般參考線的路徑。
                (None, _, Ok(_)) => return None,
                (None, None, Err(_)) => return Some(Ok(CommandOutcome::default())),
            }
            self.refresh_snapshot(&slot, &core);
            core.revision
        };
        self.emit(EngineEvent::StructureChanged { doc, revision });
        Some(Ok(CommandOutcome { revision, ..Default::default() }))
    }

    fn run(self: &Arc<Self>, cmd: Command, ctl: Ctl) -> Result<CommandOutcome> {
        if let Some(r) = self.mirror_guide_command(&cmd) {
            return r;
        }
        let cmd = match cmd {
            Command::OpenDocument { path } => Command::OpenDocumentWith { path, options: Vec::new() },
            other => other,
        };
        match cmd {
            Command::NewDocument { size, format, color_space, blend_space, background, resolution, unit, icc_profile } => {
                // 儲存有 8 位元與 16 位元整數;其他精度(浮點)要等 `docs/gimp_new_file_phase3_design.md` 的 3b 後段,
                // 不能默默用別的精度存、卻回報這個精度。16 位元只在線性光合成(感知空間的累加器是 8 位元)。
                match format.precision {
                    gimp_engine::Precision::U8 => {}
                    gimp_engine::Precision::U16 if blend_space == gimp_engine::BlendSpace::Linear => {}
                    gimp_engine::Precision::U16 => {
                        return Err(EngineError::NotAllowed("16-bit images only support linear-light blending".into()))
                    }
                    // 浮點:線性光合成;傳遞函數可線性或 sRGB(`State::float_storage_is_encoded`)。
                    _ if format.is_float() && blend_space == gimp_engine::BlendSpace::Linear => {}
                    _ if format.is_float() => {
                        return Err(EngineError::NotAllowed("32-bit and floating point images need linear-light blending".into()))
                    }
                    _ => return Err(EngineError::NotAllowed("this precision is not implemented".into())),
                }
                // 儲存的傳遞函數:sRGB(非線性)或線性;線性儲存只配線性光合成。
                match color_space.transfer {
                    gimp_engine::TransferFunction::Srgb => {}
                    gimp_engine::TransferFunction::Linear if blend_space == gimp_engine::BlendSpace::Linear => {}
                    gimp_engine::TransferFunction::Linear => {
                        return Err(EngineError::NotAllowed("linear-light storage only supports linear-light blending".into()))
                    }
                    _ => return Err(EngineError::NotAllowed("only sRGB and linear transfer functions are implemented".into())),
                }
                if let Some(p) = &icc_profile {
                    colormgmt::validate(p, format.is_gray())?;
                }
                let mut st = State {
                    colormap: None,
                    name: "Untitled".into(),
                    size,
                    format,
                    color_space,
                    icc_profile: icc_profile.map(Arc::new),
                    hidden_profile: None,
                    blend_space,
                    layers: vec![],
                    channels: vec![],
                    active_channel: None,
                    quick_mask: false,
                    quick_mask_inverted: false,
                    quick_mask_color: crate::channel::QUICK_MASK_COLOR,
                    paths: vec![],
                    active_path: None,
                    sample_points: vec![],
                    active: None,
                    selection: None,
                    guides: vec![],
                    grid: *self.default_grid.lock().unwrap(),
                    resolution,
                    unit,
                    comment: String::new(),
                    extra: Default::default(),
                };
                let mut bg = Layer::new(LayerId(1), self.background_name.lock().unwrap().clone().unwrap_or_else(|| "Background".into()), size).with_format(format, st.light());
                if let Some(c) = background {
                    let px = apply::color_px(format, st.light(), c);
                    bg.fill_solid(&px, true);
                }
                // GIMP:用不透明顏色填的 Background 沒有 Alpha 色版;填透明(或帶透明度的顏色)才有。
                bg.has_alpha = background.is_none_or(|c| c.a < 1.0);
                st.active = Some(bg.id);
                st.layers.push(bg);
                let slot = self.make_slot(st, true);
                Ok(CommandOutcome { created_docs: vec![slot.id], ..Default::default() })
            }
            Command::ImportLayers { doc, path, at } => {
                let src = self.with_effects(state_from_loaded(self.load_file(&path)?)?, doc)?;
                let mut tx = self.begin(doc, "Open as Layers", ctl)?;
                let out = tx.import(src, at)?;
                tx.commit_inner(out)
            }
            Command::ImportLinkLayer { doc, path, at } => {
                let (img, pixels) = self.link_source(&path, doc)?;
                let mut src = state_from_loaded(LoadedImage { layers: vec![], ..img })?;
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Link").to_owned();
                let mut layer = Layer::new(LayerId(1), name, pixels.size).with_format(src.format, src.light());
                write_pixels(&mut layer, &pixels)?;
                layer.link = Some(Arc::new(Link { path, rendered: layer.tiles.clone(), source: layer.size, transform: None, embedded: None }));
                src.layers.push(layer);
                let mut tx = self.begin(doc, "Open as Link Layer", ctl)?;
                let out = tx.import(src, at)?;
                tx.commit_inner(out)
            }
            Command::ReloadLink { doc, layer } if self.is_embedded(doc, layer)? => {
                let mut tx = self.begin(doc, "Reload Linked Layer", ctl)?;
                tx.reload_embedded(layer)?;
                tx.commit_inner(CommandOutcome::default())
            }
            Command::ReloadLink { doc, layer } => {
                let path = {
                    let slot = self.slot(doc)?;
                    let core = slot.core.lock().unwrap();
                    let l = core.state().layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
                    l.link.as_ref().ok_or_else(|| EngineError::NotAllowed("not a link layer".into()))?.path.clone()
                };
                let (img, pixels) = self.link_source(&path, doc)?;
                let from = state_from_loaded(LoadedImage { layers: vec![], ..img })?;
                let mut tx = self.begin(doc, "Reload Linked Layer", ctl)?;
                tx.reload_link(layer, &from, &pixels)?;
                tx.commit_inner(CommandOutcome::default())
            }
            Command::OpenDocumentWith { path, options } => {
                let loaded = self.load_file_with(&path, &options)?;
                let simulation = loaded.simulation.clone();
                let mut st = self.with_effects(state_from_loaded(loaded)?, DocId(0))?;
                st.name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Untitled").to_owned();
                // `name.xcf.gz` 的名稱是 `name`。
                if is_xcf_path(&path) && st.name.to_ascii_lowercase().ends_with(".xcf") {
                    st.name.truncate(st.name.len() - 4);
                }
                let slot = self.make_slot(st, true);
                {
                    let mut core = slot.core.lock().unwrap();
                    core.simulation = simulation;
                    self.refresh_snapshot(&slot, &core);
                }
                self.import_conversions(&slot, &path, &options, ctl)?;
                Ok(CommandOutcome { created_docs: vec![slot.id], ..Default::default() })
            }
            Command::ExportImage { doc, path, format, options } => {
                let slot = self.slot(doc)?;
                let fmt = self
                    .find_format(format.as_deref(), &path, None)
                    .ok_or_else(|| EngineError::UnsupportedFormat(format.unwrap_or_else(|| path.display().to_string())))?;
                if !fmt.can_write() {
                    return Err(EngineError::UnsupportedFormat(fmt.name().into()));
                }
                // 像素與描述資訊在同一次鎖定內取得:中途有背景工作提交時,兩者才不會錯開。
                let (st, info) = {
                    let core = slot.core.lock().unwrap();
                    {
                        let mut info = core.state().info(doc, core.revision, core.history_id(), core.saved);
                        info.simulation = core.simulation.clone();
                        (core.state().clone(), Arc::new(info))
                    }
                };
                // PSD / PSB 放不下任意的非破壞性濾鏡:圖層換成烘好(或可編輯表示)的那一份;合併影像仍由原狀態算。
                let psd = matches!(fmt.name(), "psd" | "psb");
                let option = |name: &str| options.iter().any(|(k, v)| k == name && *v == gimp_engine::Value::Bool(true));
                let plan = if psd { Some(psd_export::plan(&st, option("editable-filters"), option("cmyk"), &|st, l| smart_source(&*fmt, st, &info, l))?) } else { None };
                let mut info = info;
                if let Some(plan) = &plan {
                    Arc::make_mut(&mut info).layers = plan.layers.clone();
                }
                let layers = plan.as_ref().map_or(&*st, |p| &p.state);
                check_size_fits(&info)?;
                let read_mask = |id: LayerId| -> Result<Option<PixelBuffer>> { Ok(plan.as_ref().and_then(|p| p.masks.get(&id).cloned()).or_else(|| layers.layer(id).and_then(layermask::pixels))) };
                let read_channel = |id: gimp_engine::ChannelId| -> Result<PixelBuffer> { st.channels.iter().find(|c| c.id == id).map(|c| channel::pixels(st.size, c)).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into())) };
                let read_layer = |layer: Option<LayerId>| -> Result<PixelBuffer> {
                    match layer {
                        None => Ok(flatten(&st)),
                        Some(id) => {
                            let l = layers.layer(id).ok_or(EngineError::LayerNotFound(doc, id))?;
                            let pixels = layer_pixels(&group_or_layer(layers, l));
                            Ok(if psd && st.light().raw() { psd_export::encode_linear(pixels) } else { pixels })
                        }
                    }
                };
                let mut out = std::fs::File::create(&path)?;
                let mut args: gimp_engine::extension::Args = options.into_iter().collect();
                // 不支援透明的格式(JPEG)壓到背景色;呼叫端沒指定就用引擎目前的背景色。
                let bg = *self.background.lock().unwrap();
                for (name, v) in [("background-r", bg.r), ("background-g", bg.g), ("background-b", bg.b)] {
                    if !args.iter().any(|(k, _)| k.as_str() == name) {
                        args.extend([(name.into(), gimp_engine::Value::Float(v as f64))]);
                    }
                }
                // `include-exif` / `include-xmp` / `include-iptc`(名稱照 `GimpExportProcedure`,預設都帶出)。
                let mut extra = layermask::with_vector_links(&st, metadata::included(&st.extra, &args));
                extra.extend(plan.as_ref().map(|p| p.extra.clone()).unwrap_or_default());
                // `include-comment` / `include-color-profile`:關掉時寫檔的那一份文件資訊沒有它們。
                let off = |name: &str| matches!(args.get(name), Some(gimp_engine::Value::Bool(false)));
                if off("include-comment") || off("include-color-profile") {
                    let info = Arc::make_mut(&mut info);
                    if off("include-comment") {
                        info.comment.clear();
                    }
                    if off("include-color-profile") {
                        info.icc_profile = None;
                    }
                }
                fmt.save(&SaveInput { info: &info, read_layer: &read_layer, read_mask: &read_mask, read_channel: &read_channel, extra: &extra }, &mut out, &args)?;
                Ok(CommandOutcome { revision: info.revision, ..Default::default() })
            }
            command @ (Command::SaveDocument { .. } | Command::SaveDocumentWith { .. } | Command::SaveCopy { .. }) => {
                let copy = matches!(command, Command::SaveCopy { .. });
                let (doc, path, options) = match command {
                    Command::SaveDocument { doc, path } | Command::SaveCopy { doc, path } => (doc, path, Vec::new()),
                    Command::SaveDocumentWith { doc, path, options } => (doc, path, options),
                    _ => unreachable!(),
                };
                let slot = self.slot(doc)?;
                let fmt = self
                    .find_format(None, &path, None)
                    .filter(|f| f.is_native() && f.can_write())
                    .ok_or_else(|| EngineError::UnsupportedFormat(format!("{} is not a native format; use ExportImage", path.display())))?;
                let (st, history, mut info) = {
                    let core = slot.core.lock().unwrap();
                    let history = core.history_id();
                    {
                        let mut info = core.state().info(doc, core.revision, history, core.saved);
                        info.simulation = core.simulation.clone();
                        (core.state().clone(), history, info)
                    }
                };
                check_size_fits(&info)?;
                // 鏡射軸是自訂參考線,不存進檔案(`gimp_guide_is_custom`)。
                info.guides.retain(|g| g.style != GuideStyle::Mirror);
                let read_mask = |id: LayerId| -> Result<Option<PixelBuffer>> { Ok(st.layer(id).and_then(layermask::pixels)) };
                let read_channel = |id: gimp_engine::ChannelId| -> Result<PixelBuffer> { st.channels.iter().find(|c| c.id == id).map(|c| channel::pixels(st.size, c)).ok_or_else(|| EngineError::NotAllowed("the channel does not exist".into())) };
                let read_layer = |layer: Option<LayerId>| -> Result<PixelBuffer> {
                    match layer {
                        None => Ok(flatten(&st)),
                        Some(id) => {
                            let l = st.layer(id).ok_or(EngineError::LayerNotFound(doc, id))?;
                            Ok(layer_pixels(&group_or_layer(&st, l)))
                        }
                    }
                };
                // 先寫到暫存檔再改名:寫到一半失敗不會毀掉原檔。
                let tmp = path.with_extension("xcf.tmp");
                {
                    let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
                    let extra = plugin_record::written(&st, &self.registry, layermask::with_vector_links(&st, st.extra.to_vec()));
                    let extra = param_record::written(&st, extra);
                    let result = fmt.save(&SaveInput { info: &info, read_layer: &read_layer, read_mask: &read_mask, read_channel: &read_channel, extra: &extra }, &mut out, &options.into_iter().collect());
                    if let Err(e) = result.and_then(|_| out.flush().map_err(Into::into)) {
                        drop(out);
                        let _ = std::fs::remove_file(&tmp);
                        return Err(e);
                    }
                }
                if let Err(e) = std::fs::rename(&tmp, &path) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e.into());
                }
                if copy {
                    return Ok(CommandOutcome::default());
                }
                let revision = {
                    let mut core = slot.core.lock().unwrap();
                    core.saved = Some(history);
                    core.name = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned);
                    self.refresh_snapshot(&slot, &core);
                    core.revision
                };
                self.emit(EngineEvent::StructureChanged { doc, revision });
                Ok(CommandOutcome { revision, ..Default::default() })
            }
            Command::Copy { doc, layer } => {
                let slot = self.slot(doc)?;
                let st = slot.core.lock().unwrap().state().clone();
                *clipboard::CLIPBOARD.lock().unwrap() = Some(Arc::new(clipboard::copy(&st, doc, layer)?));
                Ok(CommandOutcome::default())
            }
            Command::CopyVisible { doc } => {
                let slot = self.slot(doc)?;
                let st = slot.core.lock().unwrap().state().clone();
                *clipboard::CLIPBOARD.lock().unwrap() = Some(Arc::new(clipboard::copy_visible(&st, doc)?));
                Ok(CommandOutcome::default())
            }
            Command::CopyNamed { doc, layer, name } => {
                let slot = self.slot(doc)?;
                let st = slot.core.lock().unwrap().state().clone();
                let content = match layer {
                    Some(layer) => clipboard::copy(&st, doc, layer)?,
                    None => clipboard::copy_visible(&st, doc)?,
                };
                clipboard::add_buffer(&name, content);
                Ok(CommandOutcome::default())
            }
            Command::PasteAsNewImage => {
                let clip = clipboard::CLIPBOARD.lock().unwrap().clone().ok_or_else(|| EngineError::NotAllowed("the clipboard is empty".into()))?;
                let slot = self.make_slot(clipboard::as_new_image(&clip)?, false);
                Ok(CommandOutcome { created_docs: vec![slot.id], ..Default::default() })
            }
            Command::PasteNamedAsNewImage { name } => {
                let clip = clipboard::buffer(&name).ok_or_else(|| EngineError::NotAllowed("there is no such buffer".into()))?;
                let slot = self.make_slot(clipboard::as_new_image(&clip)?, false);
                Ok(CommandOutcome { created_docs: vec![slot.id], ..Default::default() })
            }
            Command::Animation { doc, op } => {
                let slot = self.slot(doc)?;
                let st = slot.core.lock().unwrap().state().clone();
                let frames: Vec<animation::Frame> = st.layers.iter().filter(|l| l.floating_of.is_none() && l.parent.is_none()).rev()
                    .map(|l| animation::Frame { name: l.name.clone(), offset: l.offset, size: l.size, rgba: layer_rgba8(l) })
                    .collect();
                let mut image = animation::run(&frames, st.size, op)?;
                image.format = if st.format.is_gray() { gimp_engine::PixelFormat::GRAY_A8 } else { gimp_engine::PixelFormat::RGBA8 };
                let slot = self.make_slot(state_from_loaded(image)?, false);
                Ok(CommandOutcome { created_docs: vec![slot.id], ..Default::default() })
            }
            Command::Decompose { doc, layer, kind, as_layers } => {
                let slot = self.slot(doc)?;
                let st = slot.core.lock().unwrap().state().clone();
                let source = st.layers.iter().find(|l| l.id == layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
                let kind = (kind as usize).min(decompose::KINDS.len() - 1);
                let (label, names) = decompose::KINDS[kind];
                if names.contains(&"alpha") && !source.has_alpha {
                    return Err(EngineError::NotAllowed("this decomposition needs an alpha channel".into()));
                }
                let size = source.size;
                let layers = decompose::split(&layer_rgba8(source), kind).into_iter().zip(names).map(|(data, name)| {
                    let mut l = raster_formats::single_layer(size, data, false, None, None).layers.remove(0);
                    l.name = (*name).to_owned();
                    l
                });
                let image = |layers: Vec<_>| {
                    let mut image = raster_formats::single_layer(size, vec![], false, None, Some(st.resolution));
                    image.format = gimp_engine::PixelFormat::GRAY_A8;
                    image.layers = layers;
                    state_from_loaded(image)
                };
                let states = if as_layers { vec![(label, image(layers.collect())?)] } else { layers.zip(names).map(|(l, name)| Ok((*name, image(vec![l])?))).collect::<Result<Vec<_>>>()? };
                let created_docs = states.into_iter().map(|(name, mut st)| {
                    st.name = name.into();
                    self.make_slot(st, false).id
                }).collect();
                Ok(CommandOutcome { created_docs, ..Default::default() })
            }
            Command::SmoothPalette { doc, layer, width, height, tries } => {
                let slot = self.slot(doc)?;
                let st = slot.core.lock().unwrap().state().clone();
                let source = st.layers.iter().find(|l| l.id == layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
                if !(2..=16_384).contains(&width) || !(2..=16_384).contains(&height) {
                    return Err(EngineError::NotAllowed("the palette size is out of range".into()));
                }
                let mut pixels = layer_rgba8(source);
                // 只在選取範圍的外框內取樣(`gimp_drawable_mask_intersect`)。
                if let Some(sel) = &st.selection {
                    let b = sel.bounds();
                    let (ox, oy, w) = (source.offset.x, source.offset.y, source.size.w as i32);
                    pixels = pixels
                        .chunks_exact(4)
                        .enumerate()
                        .filter(|(i, _)| {
                            let (x, y) = (ox + *i as i32 % w, oy + *i as i32 / w);
                            x >= b.x && y >= b.y && x < b.x + b.w as i32 && y < b.y + b.h as i32
                        })
                        .flat_map(|(_, p)| p.to_vec())
                        .collect();
                }
                if pixels.is_empty() {
                    return Err(EngineError::NotAllowed("the selection does not touch the layer".into()));
                }
                let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
                let row = smooth::palette(&pixels, width as usize, tries.clamp(1, 1024), seed);
                let data = row.repeat(height as usize);
                let image = raster_formats::single_layer(gimp_engine::Size { w: width, h: height }, data, source.has_alpha, None, Some(st.resolution));
                let slot = self.make_slot(state_from_loaded(image)?, false);
                Ok(CommandOutcome { created_docs: vec![slot.id], ..Default::default() })
            }
            Command::Compose { doc, kind } => {
                let slot = self.slot(doc)?;
                let st = slot.core.lock().unwrap().state().clone();
                let kind = (kind as usize).min(decompose::KINDS.len() - 1);
                let count = decompose::KINDS[kind].1.len();
                let sources: Vec<_> = st.layers.iter().filter(|l| l.floating_of.is_none() && l.parent.is_none()).collect();
                if sources.len() < count || sources[..count].iter().any(|l| l.size != st.size) {
                    return Err(EngineError::NotAllowed(format!("compose needs {count} layers of the image size, one per channel from the top")));
                }
                let planes: Vec<Vec<u8>> = sources[..count].iter().map(|l| layer_rgba8(l)).collect();
                let alpha = matches!(kind, 1 | 2);
                let image = raster_formats::single_layer(st.size, decompose::join(&planes, kind), alpha, None, Some(st.resolution));
                let slot = self.make_slot(state_from_loaded(image)?, false);
                Ok(CommandOutcome { created_docs: vec![slot.id], ..Default::default() })
            }
            Command::CloseDocument { doc } => {
                self.docs.lock().unwrap().remove(&doc).ok_or(EngineError::DocumentNotFound(doc))?;
                self.emit(EngineEvent::DocumentClosed(doc));
                Ok(CommandOutcome::default())
            }
            c @ Command::SetMirrorGuide { .. } => self.mirror_guide_command(&c).expect("a mirror guide command"),
            Command::SetSimulation { doc, profile, intent, black_point_compensation } => {
                let slot = self.slot(doc)?;
                // GIMP 驗證模擬描述檔能開啟;種類(RGB / CMYK / 灰階)不限,能不能用於轉換在顯示時才知道。
                if let Some(p) = &profile {
                    colormgmt::validate_any(p)?;
                }
                let simulation = gimp_engine::Simulation { profile: profile.map(Arc::new), intent, black_point_compensation };
                let (revision, size) = {
                    let mut preview = slot.preview.lock().unwrap();
                    if let Some(c) = preview.as_mut().and_then(|p| p.cache.as_mut()) {
                        c.clear();
                    }
                    let mut cache = slot.cache.lock().unwrap();
                    cache.clear();
                    let mut core = slot.core.lock().unwrap();
                    core.simulation = simulation;
                    self.refresh_snapshot(&slot, &core);
                    (core.revision, core.state().size)
                };
                self.emit(EngineEvent::PixelsChanged { doc, revision, region: Rect::new(0, 0, size.w, size.h) });
                Ok(CommandOutcome { revision, ..Default::default() })
            }
            Command::SetComponents { doc, components } => {
                let slot = self.slot(doc)?;
                *slot.components.lock().unwrap() = components;
                let (revision, size) = {
                    let mut preview = slot.preview.lock().unwrap();
                    if let Some(c) = preview.as_mut().and_then(|p| p.cache.as_mut()) {
                        c.clear();
                    }
                    let mut cache = slot.cache.lock().unwrap();
                    cache.clear();
                    let core = slot.core.lock().unwrap();
                    (core.revision, core.state().size)
                };
                self.emit(EngineEvent::PixelsChanged { doc, revision, region: Rect::new(0, 0, size.w, size.h) });
                Ok(CommandOutcome { revision, ..Default::default() })
            }
            Command::SetDisplayColor { doc, display } => {
                let slot = self.slot(doc)?;
                // 先驗證:用內建 sRGB 當文件試建一次轉換。
                colormgmt::DisplayXform::new(None, false, &display, &Default::default())?;
                *slot.display.lock().unwrap() = DisplayState { settings: display, built: None };
                // 顯示分塊整個作廢(預覽快取也是)。鎖的順序:preview → cache → core。
                let (revision, size) = {
                    let mut preview = slot.preview.lock().unwrap();
                    if let Some(c) = preview.as_mut().and_then(|p| p.cache.as_mut()) {
                        c.clear();
                    }
                    let mut cache = slot.cache.lock().unwrap();
                    cache.clear();
                    let core = slot.core.lock().unwrap();
                    (core.revision, core.state().size)
                };
                self.emit(EngineEvent::PixelsChanged { doc, revision, region: Rect::new(0, 0, size.w, size.h) });
                Ok(CommandOutcome { revision, ..Default::default() })
            }
            other => {
                let doc = doc_of(&other).ok_or_else(|| EngineError::InvalidArgument { name: "doc".into(), reason: "command does not name a document".into() })?;
                let label = label_of(&other);
                let mut tx = self.begin(doc, &label, ctl)?;
                let out = tx.execute_inner(other)?;
                tx.commit_inner(out)
            }
        }
    }
}

fn doc_of(cmd: &Command) -> Option<DocId> {
    use Command::*;
    match cmd {
        MeshWarp { doc, .. } | CageTransform { doc, .. } | SeamlessClone { doc, .. } | AddLayer { doc, .. } | RemoveLayer { doc, .. } | DuplicateLayer { doc, .. } | MoveLayer { doc, .. } | MergeGroup { doc, .. }
        | MergeDown { doc, .. } | SetLayer { doc, .. } | SetActiveLayer { doc, .. } | SetLayerMask { doc, .. } | SetVectorMask { doc, .. } | ApplyLayerMask { doc, .. } | SetMaskState { doc, .. } | FillMask { doc, .. }
        | AddEffect { doc, .. } | SetEffect { doc, .. } | SetEffectBlend { doc, .. } | RemoveEffect { doc, .. } | MoveEffect { doc, .. }
        | MergeEffects { doc, .. } | Select { doc, .. } | ApplyFilter { doc, .. } | Transform { doc, .. } | Warp { doc, .. } | Flip { doc, .. } | FloatSelection { doc, .. } | MoveSelectedPixels { doc, .. } | Paste { doc, .. } | PasteNamed { doc, .. } | PasteNamedInto { doc, .. } | PasteInView { doc, .. } | CopyNamed { doc, .. } | FillSelectionOutline { doc, .. } | PasteInto { doc, .. } | Copy { doc, .. } | AnchorFloating { doc } | FloatingToLayer { doc } | CancelFloating { doc } | BucketFill { doc, .. } | Gradient { doc, .. } | AddTextLayer { doc, .. } | SetText { doc, .. } | AddVectorLayer { doc, .. } | SetVectorLayer { doc, .. } | PatternFill { doc, .. } | StrokeSelection { doc, .. } | AddSamplePoint { doc, .. } | MoveSamplePoint { doc, .. } | RemoveSamplePoint { doc, .. } | SetSamplePointMode { doc, .. } | EditPath { doc, .. } | TransformPath { doc, .. } | SetActivePath { doc, .. } | SetPathVisible { doc, .. } | SetPathLock { doc, .. } | SetItemColorTag { doc, .. } | DeletePath { doc, .. } | RenamePath { doc, .. } | DuplicatePath { doc, .. } | SelectionToPath { doc, .. } | TextToPath { doc, .. } | DistortSelection { doc, .. } | FillPath { doc, .. } | DrawShape { doc, .. } | StrokePath { doc, .. } | StrokeWithBrush { doc, .. } | SaveSelectionToChannel { doc } | SetActiveChannel { doc, .. } | SetChannelProps { doc, .. } | SetChannelLock { doc, .. } | NewLayer { doc, .. } | FillChannel { doc, .. } | SetQuickMask { doc, .. } | SetQuickMaskStyle { doc, .. } | SetQuickMaskColor { doc, .. } | SetQuickMaskInverted { doc, .. } | DeleteChannel { doc, .. } | RenameChannel { doc, .. } | DuplicateChannel { doc, .. } | LayerFromChannel { doc, .. } | NewChannel { doc } | MoveChannel { doc, .. } | AddPath { doc, .. } | MovePath { doc, .. } | MergeVisiblePaths { doc } | ImportPaths { doc, .. }
        | Fill { doc, .. } | StrokeBegin { doc, .. } | CloneBegin { doc, .. } | RetouchBegin { doc, .. } | AirbrushBegin { doc, .. } | AntiEraseBegin { doc, .. } | InkBegin { doc, .. } | MyPaintBegin { doc, .. } | ConvertToIndexed { doc, .. } | ConvertToRgb { doc } | EditColormap { doc, .. } | StrokeStamp { doc, .. } | AlignLayers { doc, .. } | StrokeSegment { doc, .. } | RetouchSetEffect { doc, .. } | StrokeEnd { doc, .. }
        | ResizeLayer { doc, .. } | ScaleImage { doc, .. } | ScaleLayer { doc, .. } | FlipImage { doc, .. } | RotateImage { doc, .. } | RotateImageBy { doc, .. } | TransformImage { doc, .. } | Rasterize { doc, .. } | RevertRasterize { doc, .. } | FlipLayer { doc, .. } | RotateLayer { doc, .. } | FlattenImage { doc, .. } | AddAlphaChannel { doc, .. } | RemoveAlphaChannel { doc, .. } | MergeVisibleLayers { doc, .. } | CopyFloatSelection { doc, .. } | NewLayerFromVisible { doc } | CropLayerToContent { doc, .. } | WaveletDecompose { doc, .. } | Decompose { doc, .. } | SmoothPalette { doc, .. } | ReplacePixels { doc, .. } | SetMetadata { doc, .. } | Compose { doc, .. } | SaveCopy { doc, .. } | CopyVisible { doc } | CropImageToContent { doc }
        | ResizeCanvas { doc, .. } | Crop { doc, .. } | ImportLayers { doc, .. } | AddGuide { doc, .. } | SetGrid { doc, .. } | SetResolution { doc, .. } | SetImageComment { doc, .. } | AssignProfile { doc, .. } | ConvertProfile { doc, .. } | ConvertToGrayscale { doc } | ConvertPrecision { doc, .. } | SetUseSrgbProfile { doc, .. } | MoveGuide { doc, .. } | RemoveGuide { doc, .. } => Some(*doc),
        Call(ProcedureCall { args, .. }) => args.iter().find_map(|(k, v)| match (k.as_str(), v) {
            ("doc", Value::Doc(d)) => Some(*d),
            _ => None,
        }),
        _ => None,
    }
}

/// 兩個狀態之間變動的文件範圍;結構性差異(圖層增減、屬性)回傳 `None` = 全部。
fn diff_dirty(old: &State, new: &State) -> Option<Rect> {
    if old.layers.len() != new.layers.len() || old.size != new.size {
        return None;
    }
    let mut dirty: Option<Rect> = None;
    for (a, b) in old.layers.iter().zip(&new.layers) {
        if a.id != b.id || a.visible != b.visible || a.opacity != b.opacity || a.blend != b.blend || a.flags != b.flags || a.offset != b.offset {
            return None;
        }
        // 效果堆疊的輸出與圖層遮罩不在 `tiles` 裡,有變就整張重畫。
        let same_effected = match (&a.effected, &b.effected) {
            (None, None) => true,
            (Some(x), Some(y)) => Arc::ptr_eq(x, y),
            _ => false,
        };
        let same_mask = match (&a.mask, &b.mask) {
            (None, None) => true,
            (Some(x), Some(y)) => {
                (x.show, x.apply) == (y.show, y.apply) && x.tiles.len() == y.tiles.len() && x.tiles.iter().all(|(c, t)| y.tiles.get(c).is_some_and(|u| Arc::ptr_eq(t, u)))
            }
            _ => false,
        };
        if !same_effected || !same_mask {
            return None;
        }
        let mut coords: Vec<TileCoord> = a.tiles.keys().chain(b.tiles.keys()).copied().collect();
        coords.sort();
        coords.dedup();
        for c in coords {
            let same = match (a.tiles.get(&c), b.tiles.get(&c)) {
                (Some(x), Some(y)) => Arc::ptr_eq(x, y),
                (None, None) => true,
                _ => false,
            };
            if !same {
                let r = Layer::tile_rect(c);
                let d = Rect::new(r.x + a.offset.x, r.y + a.offset.y, r.w, r.h);
                dirty = Some(match dirty {
                    None => d,
                    Some(u) => {
                        let (x0, y0) = (u.x.min(d.x), u.y.min(d.y));
                        let (x1, y1) = ((u.x + u.w as i32).max(d.x + d.w as i32), (u.y + u.h as i32).max(d.y + d.h as i32));
                        Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
                    }
                });
            }
        }
    }
    Some(dirty.unwrap_or(Rect::new(0, 0, 0, 0)))
}

/// 一個儲存像素(RGBA8 或小端 RGBA16)的 8 位元視圖:檢色與縮圖用,16 位元圖層在這裡降成 8 位元。
pub(crate) fn px8(p: &[u8], raw: bool) -> [u8; 4] {
    if p.len() == 16 {
        // 浮點:線性值 → sRGB 編碼的 8 位元(截斷到 0..1)。
        let f = |c: usize| f32::from_le_bytes([p[c * 4], p[c * 4 + 1], p[c * 4 + 2], p[c * 4 + 3]]);
        let e = |c: usize| (fcomp::encode(f(c)) * 255.0 + 0.5) as u8;
        return [e(0), e(1), e(2), (f(3).clamp(0.0, 1.0) * 255.0 + 0.5) as u8];
    }
    let light = if raw { linear::Light::Raw } else { linear::Light::Srgb };
    if p.len() == 4 {
        return [linear::view8(light, p[0]), linear::view8(light, p[1]), linear::view8(light, p[2]), p[3]];
    }
    let v = |c: usize| u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]);
    [linear::view8_from16(light, v(0)), linear::view8_from16(light, v(1)), linear::view8_from16(light, v(2)), ((v(3) as u32 * 255 + 32767) / 65535) as u8]
}

/// 存檔與匯出把每張圖層與整張圖攤成 RGBA8 緩衝區,位元組數用 `u32` 計(XCF 的寫入端也是):放不下就先報錯。
/// 圖層樹裡的圖層總數(群組與子層都算)。
fn count_layers(layers: &[gimp_engine::LayerInfo]) -> usize {
    layers.iter().map(|l| 1 + count_layers(&l.children)).sum()
}

fn check_size_fits(info: &gimp_engine::model::DocumentInfo) -> Result<()> {
    let too_big = |s: Size| (s.w as u64) * (s.h as u64) * 16 > u32::MAX as u64;
    if too_big(info.size) || info.layers.iter().any(|l| too_big(l.size)) {
        return Err(EngineError::InvalidArgument { name: "size".into(), reason: "the image or a layer is too large to save or export".into() });
    }
    Ok(())
}

/// 智慧型物件內嵌的來源:只有一個圖層(套濾鏡前的像素)的 PSD,帶原文件的描述檔與解析度。
fn smart_source(fmt: &dyn FileFormat, st: &State, info: &gimp_engine::DocumentInfo, l: &Layer) -> Result<Vec<u8>> {
    let pixels = layer_pixels(l);
    let pixels = if st.light().raw() { psd_export::encode_linear(pixels) } else { pixels };
    let mut one = st.layer_tree().into_iter().next().ok_or_else(|| EngineError::NotAllowed("the image has no layer".into()))?;
    (one.id, one.name, one.kind, one.offset, one.size) = (l.id, l.name.clone(), gimp_engine::LayerKind::Raster, gimp_engine::Point { x: 0, y: 0 }, l.size);
    (one.visible, one.opacity, one.blend, one.has_alpha, one.has_mask) = (true, 1.0, gimp_engine::BlendMode::Normal, l.has_alpha, false);
    one.flags = Default::default();
    one.children.clear();
    one.effects.clear();
    let mut info = info.clone();
    (info.size, info.layers, info.paths) = (l.size, vec![one], Vec::new());
    let read_layer = |_: Option<LayerId>| -> Result<PixelBuffer> { Ok(pixels.clone()) };
    let read_mask = |_: LayerId| -> Result<Option<PixelBuffer>> { Ok(None) };
    let read_channel = |_: gimp_engine::ChannelId| -> Result<PixelBuffer> { Err(EngineError::NotAllowed("the channel does not exist".into())) };
    let mut out = Vec::new();
    fmt.save(&SaveInput { info: &info, read_layer: &read_layer, read_mask: &read_mask, read_channel: &read_channel, extra: &[] }, &mut out, &Default::default())?;
    Ok(out)
}

/// 存檔時圖層的像素:群組存它子層合成的結果(其他軟體當作圖層讀時看得到),其餘原樣。
fn group_or_layer(st: &State, l: &Layer) -> Layer {
    if l.kind != gimp_engine::LayerKind::Group {
        return l.clone();
    }
    let i = st.index_of(l.id).expect("a listed layer");
    st.project_group(i, st.subtree_len(i), true)
}

/// 圖層的完整像素,格式是圖層儲存的格式(RGBA8 或 RGBA16)。
/// 整個圖層(自己的範圍)的 RGBA8。
fn layer_rgba8(l: &Layer) -> Vec<u8> {
    let mut rgba = vec![0u8; l.size.w as usize * l.size.h as usize * 4];
    for (i, p) in rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i as u32 % l.size.w, i as u32 / l.size.w);
        let s = STORE_TILE;
        if let Some(tile) = l.tiles.get(&TileCoord { tx: (x / s) as _, ty: (y / s) as _ }) {
            let at = ((y % s) * s + x % s) as usize * l.bpp;
            p.copy_from_slice(&px8(&tile[at..at + l.bpp], l.raw));
        }
    }
    rgba
}

fn layer_pixels(l: &Layer) -> PixelBuffer {
    let (w, h) = (l.size.w, l.size.h);
    let bpp = l.bpp as u32;
    let mut data = vec![0u8; (w * h * bpp) as usize];
    for coord in Layer::coords_in(l.local_rect()) {
        let Some(tile) = l.tiles.get(&coord) else { continue };
        let tr = Layer::tile_rect(coord);
        let (x1, y1) = ((tr.x + tr.w as i32).min(w as i32), (tr.y + tr.h as i32).min(h as i32));
        for y in tr.y..y1 {
            let src = (((y - tr.y) * STORE_TILE as i32) as u32 * bpp) as usize;
            let dst = ((y as u32 * w + tr.x as u32) * bpp) as usize;
            let n = ((x1 - tr.x) as u32 * bpp) as usize;
            data[dst..dst + n].copy_from_slice(&tile[src..src + n]);
        }
    }
    let format = match bpp {
        16 => gimp_engine::PixelFormat::RGBA_F32,
        8 => gimp_engine::PixelFormat::RGBA16,
        _ => gimp_engine::PixelFormat::RGBA8,
    };
    PixelBuffer { size: Size { w, h }, format, data }
}

/// 16 位元文件:合成整張圖 → RGBA16 非預乘(sRGB 編碼)。直接取線性累加器,不經過 8 位元的顯示分塊。
fn flatten16(st: &State, light: linear::Light) -> PixelBuffer {
    let (w, h) = (st.size.w, st.size.h);
    let mut data = vec![0u8; (w * h * 8) as usize];
    let end = st.layers.len();
    for ty in 0..h.div_ceil(DISPLAY_TILE) {
        for tx in 0..w.div_ceil(DISPLAY_TILE) {
            let c = composite::compose_tile(st, tx, ty, false, None, Some(end));
            let acc = c.snapshot.expect("a snapshot was asked for");
            let mut out = vec![0u8; (c.w * c.h * 8) as usize];
            linear::to_rgba16(light, &mut out, &acc);
            for y in 0..c.h {
                let s = (y * c.w * 8) as usize;
                let d = (((ty * DISPLAY_TILE + y) * w + tx * DISPLAY_TILE) * 8) as usize;
                data[d..d + (c.w * 8) as usize].copy_from_slice(&out[s..s + (c.w * 8) as usize]);
            }
        }
    }
    PixelBuffer { size: Size { w, h }, format: gimp_engine::PixelFormat::RGBA16, data }
}

/// 32 位元浮點文件:合成整張圖 → 線性、非預乘的 RGBA f32(不截斷,可超過 1.0)。
fn flatten_f32(st: &State) -> PixelBuffer {
    let (w, h) = (st.size.w, st.size.h);
    let mut data = vec![0u8; (w * h * 16) as usize];
    let end = st.layers.len();
    for ty in 0..h.div_ceil(DISPLAY_TILE) {
        for tx in 0..w.div_ceil(DISPLAY_TILE) {
            let c = fcomp::compose_tile(st, tx, ty, None, Some(end));
            let out = fcomp::unpremultiply(&c.snapshot.expect("a snapshot was asked for"));
            for y in 0..c.h {
                let s = (y * c.w * 16) as usize;
                let d = (((ty * DISPLAY_TILE + y) * w + tx * DISPLAY_TILE) * 16) as usize;
                data[d..d + (c.w * 16) as usize].copy_from_slice(&out[s..s + (c.w * 16) as usize]);
            }
        }
    }
    PixelBuffer { size: Size { w, h }, format: gimp_engine::PixelFormat::RGBA_F32, data }
}

/// 文件矩形 `area` 的合成結果,線性光、非預乘;超出畫布的部分是全透明。只合成碰到的顯示分塊(塗抹的合併取樣)。
pub(crate) fn merged_linear(st: &State, area: Rect) -> Vec<[f32; 4]> {
    let projected = st.projected();
    let st = &*projected;
    let mut out = vec![[0.0; 4]; area.w as usize * area.h as usize];
    let inside = |v: i32, size: u32| v.clamp(0, size as i32) as u32;
    let (x0, y0) = (inside(area.x, st.size.w), inside(area.y, st.size.h));
    let (x1, y1) = (inside(area.x + area.w as i32, st.size.w), inside(area.y + area.h as i32, st.size.h));
    if x0 >= x1 || y0 >= y1 {
        return out;
    }
    let linear = |p: [f32; 4]| [fcomp::decode_ext(p[0]), fcomp::decode_ext(p[1]), fcomp::decode_ext(p[2]), p[3]];
    for ty in y0 / DISPLAY_TILE..=(y1 - 1) / DISPLAY_TILE {
        for tx in x0 / DISPLAY_TILE..=(x1 - 1) / DISPLAY_TILE {
            let end = st.layers.len();
            let (ox, oy) = (tx * DISPLAY_TILE, ty * DISPLAY_TILE);
            let tw = DISPLAY_TILE.min(st.size.w - ox);
            let pixel: Box<dyn Fn(usize) -> [f32; 4]> = match st.format.precision {
                gimp_engine::Precision::U16 => {
                    let c = composite::compose_tile(st, tx, ty, false, None, Some(end));
                    let mut px = vec![0u8; (c.w * c.h * 8) as usize];
                    linear::to_rgba16(linear::Light::Srgb, &mut px, &c.snapshot.expect("a snapshot was asked for"));
                    Box::new(move |i| linear(std::array::from_fn(|k| u16::from_le_bytes([px[i * 8 + k * 2], px[i * 8 + k * 2 + 1]]) as f32 / 65535.0)))
                }
                _ if st.format.is_float() => {
                    let c = fcomp::compose_tile(st, tx, ty, None, Some(end));
                    let px = fcomp::unpremultiply(&c.snapshot.expect("a snapshot was asked for"));
                    Box::new(move |i| std::array::from_fn(|k| f32::from_le_bytes(px[i * 16 + k * 4..i * 16 + k * 4 + 4].try_into().expect("4 bytes"))))
                }
                _ => {
                    let (_, _, bgra) = composite_l0(st, tx, ty);
                    Box::new(move |i| {
                        let a = bgra[i * 4 + 3] as f32 / 255.0;
                        let un = |v: u8| if a > 0.0 { (v as f32 / 255.0 / a).min(1.0) } else { 0.0 };
                        linear([un(bgra[i * 4 + 2]), un(bgra[i * 4 + 1]), un(bgra[i * 4]), a])
                    })
                }
            };
            for y in y0.max(oy)..y1.min(oy + DISPLAY_TILE) {
                for x in x0.max(ox)..x1.min(ox + DISPLAY_TILE) {
                    let to = (y as i32 - area.y) as usize * area.w as usize + (x as i32 - area.x) as usize;
                    out[to] = pixel(((y - oy) * tw + (x - ox)) as usize);
                }
            }
        }
    }
    out
}

/// 合成整張圖的 8 位元視圖(魔術棒與油漆桶取樣用):16 位元文件降成 8 位元。
/// **未對齊 GIMP**:16 位元影像的相似度比較在 8 位元量化後進行,門檻在 16 位元上的邊界可能差一個 8 位元色階。
pub(crate) fn flatten8(st: &State) -> PixelBuffer {
    let mut flat = flatten(st);
    if flat.format == gimp_engine::PixelFormat::RGBA16 {
        flat.data = flat.data.chunks_exact(8).flat_map(|p| px8(p, false)).collect();
        flat.format = gimp_engine::PixelFormat::RGBA8;
    } else if flat.format == gimp_engine::PixelFormat::RGBA_F32 {
        flat.data = flat.data.chunks_exact(16).flat_map(|p| px8(p, true)).collect();
        flat.format = gimp_engine::PixelFormat::RGBA8;
    }
    flat
}

/// 合成整張圖,結果是文件自己的儲存格式與編碼(可以原樣寫回圖層):線性儲存的整數文件給線性值,其他同 [`flatten`]。
pub(crate) fn flatten_stored(st: &State) -> PixelBuffer {
    if !st.light().raw() || st.format.is_float() {
        return flatten(st);
    }
    let projected = st.projected();
    let mut flat = flatten16(&projected, linear::Light::Raw);
    if st.format.precision == gimp_engine::Precision::U8 {
        flat.data = flat.data.chunks_exact(2).map(|v| ((u16::from_le_bytes([v[0], v[1]]) as u32 * 255 + 32767) / 65535) as u8).collect();
        flat.format = gimp_engine::PixelFormat::RGBA8;
    }
    flat
}

/// 合成整張圖 → RGBA8 非預乘。
pub(crate) fn flatten(st: &State) -> PixelBuffer {
    let projected = st.projected();
    let st = &*projected;
    if st.format.precision == gimp_engine::Precision::U16 {
        // 匯出與檢色要的是 sRGB 編碼的結果,不管文件怎麼儲存(累加器永遠是線性的)。
        return flatten16(st, linear::Light::Srgb);
    }
    if st.format.is_float() {
        return flatten_f32(st);
    }
    let (w, h) = (st.size.w, st.size.h);
    let mut data = vec![0u8; (w * h * 4) as usize];
    // 一列顯示分塊是一段,各段平行合成。匯出與存檔都走這裡。
    use rayon::prelude::*;
    composite::pool().install(|| {
        data.par_chunks_mut((w * DISPLAY_TILE * 4).max(1) as usize).enumerate().for_each(|(ty, band)| {
            for tx in 0..w.div_ceil(DISPLAY_TILE) {
                let (tw, th, bgra) = composite_l0(st, tx, ty as u32);
                for y in 0..th {
                    for x in 0..tw {
                        let s = ((y * tw + x) * 4) as usize;
                        let d = ((y * w + tx * DISPLAY_TILE + x) * 4) as usize;
                        let a = bgra[s + 3] as f32 / 255.0;
                        let un = |v: u8| if a > 0.0 { ((v as f32 / a).min(255.0) + 0.5) as u8 } else { 0 };
                        band[d] = un(bgra[s + 2]);
                        band[d + 1] = un(bgra[s + 1]);
                        band[d + 2] = un(bgra[s]);
                        band[d + 3] = bgra[s + 3];
                    }
                }
            }
        });
    });
    PixelBuffer { size: Size { w, h }, format: gimp_engine::PixelFormat::RGBA8, data }
}

/// 把一整塊像素寫進圖層的稀疏分塊(全透明的分塊不配置)。
fn write_pixels(layer: &mut Layer, buf: &PixelBuffer) -> Result<()> {
    let (w, h) = (buf.size.w as i32, buf.size.h as i32);
    let bpp = layer.bpp as i32;
    if buf.data.len() != (w as usize) * (h as usize) * bpp as usize {
        return Err(EngineError::NotAllowed("a loaded layer's pixels do not match the document's precision".into()));
    }
    for coord in Layer::coords_in(layer.local_rect()) {
        let tr = Layer::tile_rect(coord);
        let (x1, y1) = ((tr.x + tr.w as i32).min(w), (tr.y + tr.h as i32).min(h));
        // 全透明的分塊不配置(稀疏)。alpha 是每像素最後的 1 個(8 位元)或 2 個(16 位元)位元組。
        let mut any = false;
        'scan: for y in tr.y..y1 {
            let row = ((y * w + tr.x) * bpp) as usize;
            for x in 0..(x1 - tr.x) as usize {
                let p = row + x * bpp as usize;
                if buf.data[p + bpp as usize - bpp as usize / 4..p + bpp as usize].iter().any(|&b| b != 0) {
                    any = true;
                    break 'scan;
                }
            }
        }
        if !any {
            continue;
        }
        let t = layer.tile_for_write(coord);
        for y in tr.y..y1 {
            let src = ((y * w + tr.x) * bpp) as usize;
            let dst = (((y - tr.y) * STORE_TILE as i32) * bpp) as usize;
            let n = ((x1 - tr.x) * bpp) as usize;
            t[dst..dst + n].copy_from_slice(&buf.data[src..src + n]);
        }
    }
    Ok(())
}

fn state_from_loaded(img: LoadedImage) -> Result<State> {
    let mut st = State {
        colormap: img.colormap.map(indexed::Colormap::new),
        name: String::new(),
        size: img.size,
        format: img.format,
        color_space: img.color_space,
        icc_profile: img.icc_profile.map(Arc::new),
        hidden_profile: None,
        blend_space: img.blend_space,
        layers: vec![],
        channels: img.channels.iter().enumerate().map(|(i, c)| {
            let (mask, fine) = channel::loaded(&c.mask);
            channel::Channel { grayscale: false, id: gimp_engine::ChannelId(i as u64 + 1), name: c.name.clone(), mask, color: c.color, visible: c.visible, show_masked: c.show_masked, color_tag: c.color_tag, lock_pixels: c.lock_pixels, lock_position: c.lock_position, fine }
        }).collect(),
        active_channel: img.channels.iter().position(|c| c.active).map(|i| gimp_engine::ChannelId(i as u64 + 1)),
        quick_mask: false,
        quick_mask_inverted: false,
        quick_mask_color: crate::channel::QUICK_MASK_COLOR,
        paths: img.paths.iter().enumerate().map(|(i, p)| gimp_engine::PathInfo { id: gimp_engine::PathId(i as u64 + 1), ..p.clone() }).collect(),
        active_path: img.active_path.map(|i| gimp_engine::PathId(i as u64 + 1)),
        sample_points: img.sample_points.iter().enumerate().map(|(i, p)| gimp_engine::SamplePoint { id: gimp_engine::SamplePointId(i as u64 + 1), ..*p }).collect(),
        active: None,
        selection: None,
        guides: img
            .guides
            .iter()
            .map(|&(orientation, position)| Guide { id: apply::next_guide_id(), orientation, position, style: GuideStyle::Normal })
            .collect(),
        grid: img.grid.unwrap_or_default(),
        resolution: img.resolution.unwrap_or_default(),
        unit: img.unit.unwrap_or_default(),
        comment: img.comment,
        extra: Arc::new(img.extra),
    };
    let (mut active, mut next) = (None, 1u64);
    add_loaded(&mut st, img.layers, None, &mut next, &mut active)?;
    param_record::apply(&mut st);
    st.refresh_groups();
    st.active = active.or_else(|| st.layers.first().map(|l| l.id));
    Ok(st)
}

/// 檔案裡的濾鏡,配上新的效果 ID。
fn loaded_effects(effects: Vec<gimp_engine::extension::LoadedEffect>) -> Vec<gimp_engine::EffectInfo> {
    effects
        .into_iter()
        .map(|e| gimp_engine::EffectInfo {
            id: apply::next_effect_id(),
            procedure: e.procedure,
            args: e.args.into_iter().collect(),
            enabled: e.enabled,
            opacity: e.opacity,
            mode: e.mode,
            mask: e.mask.map(std::sync::Arc::new),
            clip: e.clip,
        })
        .collect()
}

/// 圖層 parasite 放在影像狀態裡,鍵帶圖層 ID(複製圖層時不跟著複製)。
fn keep_parasites(st: &mut State, id: LayerId, blocks: Vec<gimp_engine::extension::ExtraBlock>) {
    if !blocks.is_empty() {
        std::sync::Arc::make_mut(&mut st.extra).extend(blocks.into_iter().map(|b| gimp_engine::extension::ExtraBlock { key: format!("{}{}:{}", xcf::LAYER_PARASITE_KEY, id.0, b.key), data: b.data }));
    }
}

/// 把載入的圖層樹依前序加進 `st`(群組在前、子層在後),ID 依序編號。
fn add_loaded(st: &mut State, layers: Vec<LoadedLayer>, parent: Option<LayerId>, next: &mut u64, active: &mut Option<LayerId>) -> Result<()> {
    for l in layers {
        let id = LayerId(*next);
        *next += 1;
        if l.active && active.is_none() {
            *active = Some(id);
        }
        // XCF 的浮動選取附著在它下面那一層(前序的下一個編號)。
        let mut extra = l.extra;
        let floating = extra.iter().any(|b| b.key == xcf::FLOATING_KEY);
        extra.retain(|b| b.key != xcf::FLOATING_KEY);
        let mut vector = None;
        let buf = match l.content {
            LoadedContent::Raster(buf) => buf,
            LoadedContent::Vector { params, raster } => {
                vector = st.paths.iter().find(|p| p.id == params.path).map(|p| (params, p.strokes.clone()));
                raster
            }
            LoadedContent::Group(children) => {
                let mut g = Layer::new(id, l.name, Size { w: 0, h: 0 }).with_format(st.format, st.light());
                g.kind = gimp_engine::LayerKind::Group;
                g.visible = l.visible;
                g.locked = l.locked;
                g.flags = l.flags;
                g.opacity = l.opacity;
                g.blend = l.blend as BlendMode;
                g.parent = parent;
                g.effects = loaded_effects(l.effects);
                // 遮罩依檔案裡群組的矩形;子層加完後 `refresh_groups` 會把範圍換成後代的聯集(遮罩依文件座標對齊)。
                if let Some(m) = &l.mask {
                    g.offset = l.offset;
                    g.size = m.size;
                    g.mask = Some(layermask::from_pixels(m, (l.mask_show, l.mask_edit, l.mask_apply), layermask::bytes(&g)));
                }
                layermask::take_vector_link(&mut g, &st.paths, &mut extra);
                layermask::take_mask_first(&mut g, &mut extra);
                st.layers.push(g);
                keep_parasites(st, id, extra);
                add_loaded(st, children, Some(id), next, active)?;
                continue;
            }
            _ => return Err(EngineError::NotAllowed("the in-memory engine only supports raster layers and layer groups".into())),
        };
        let mut layer = Layer::new(id, l.name, buf.size).with_format(st.format, st.light());
        layer.parent = parent;
        layer.has_alpha = l.has_alpha;
        layer.visible = l.visible;
        layer.locked = l.locked;
        layer.flags = l.flags;
        layer.opacity = l.opacity;
        layer.blend = l.blend as BlendMode;
        layer.offset = l.offset;
        layer.effects = loaded_effects(l.effects);
        layer.mask = l.mask.as_ref().map(|m| layermask::from_pixels(m, (l.mask_show, l.mask_edit, l.mask_apply), layermask::bytes(&layer)));
        layermask::take_vector_link(&mut layer, &st.paths, &mut extra);
        layermask::take_mask_first(&mut layer, &mut extra);
        let embedded = extra.iter().position(|b| b.key == smart::PARASITE).map(|at| extra.remove(at));
        keep_parasites(st, id, extra);
        if let Some(t) = l.text {
            layer.kind = gimp_engine::LayerKind::Text;
            layer.text = Some(Arc::new(t));
        }
        let link = l.link;
        write_pixels(&mut layer, &buf)?;
        if let Some((params, strokes)) = vector {
            vector::attach(&mut layer, Arc::new(params), strokes);
        }
        if let Some(k) = link {
            // 改過的連結圖層:快照留空,永遠算「改過」。
            let rendered = if k.modified { Default::default() } else { layer.tiles.clone() };
            layer.link = Some(Arc::new(Link { path: k.path, rendered, source: k.source, transform: k.transform, embedded: None }));
        }
        if let Some(link) = embedded.and_then(|b| smart::link(&b.data, &layer)) {
            layer.link = Some(Arc::new(link));
        }
        st.layers.push(layer);
        if floating {
            st.layers.last_mut().expect("just pushed").floating_of = Some(LayerId(id.0 + 1));
        }
    }
    Ok(())
}

// ───────────────────────── 交易 ─────────────────────────

struct MemTx {
    eng: Arc<Inner>,
    slot: Arc<DocSlot>,
    work: Option<Work>,
    label: String,
    id: TransactionId,
    ctl: Ctl,
}

impl MemTx {
    /// 智慧型物件的重新載入:從內嵌的來源重算。
    fn reload_embedded(&mut self, layer: LayerId) -> Result<()> {
        let work = self.work.as_mut().ok_or(EngineError::TransactionClosed)?;
        let light = work.state.light();
        let doc = self.slot.id;
        let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
        let old = l.doc_rect();
        let link = l.link.clone().ok_or_else(|| EngineError::NotAllowed("not a link layer".into()))?;
        let image = link.embedded.as_ref().and_then(|e| e.image.as_ref()).filter(|i| i.bpp == l.bpp && i.raw == l.raw).ok_or_else(|| EngineError::UnsupportedFormat(link.path.display().to_string()))?;
        let fresh = smart::render(image, link.transform, light)?;
        (l.tiles, l.size) = (fresh.tiles, fresh.size);
        l.link = Some(Arc::new(Link { rendered: l.tiles.clone(), ..(*link).clone() }));
        let new = l.doc_rect();
        work.edited = true;
        work.mark_dirty(old);
        work.mark_dirty(new);
        work.mark_structure();
        self.publish_preview();
        Ok(())
    }

    /// File > Open as Layers:把載入的檔案(`src`)的圖層加進這個交易的文件。
    fn reload_link(&mut self, layer: LayerId, from: &State, pixels: &PixelBuffer) -> Result<()> {
        let work = self.work.as_mut().ok_or(EngineError::TransactionClosed)?;
        // 來源的像素先寫成來源格式,再轉成影像的格式。
        let mut fresh = Layer::new(layer, String::new(), pixels.size).with_format(from.format, from.light());
        write_pixels(&mut fresh, pixels)?;
        let fresh = merge::convert_layer(&fresh, from, &work.state)?;
        let doc = self.slot.id;
        let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
        let old = l.doc_rect();
        let link = l.link.clone().ok_or_else(|| EngineError::NotAllowed("not a link layer".into()))?;
        let light = work.state.light();
        let l = work.state.layer_mut(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
        l.size = pixels.size;
        l.tiles = fresh.tiles;
        // 變換過的:對來源重做一次,結果放在圖層目前的位置。
        let offset = l.offset;
        if let Some((matrix, interpolation)) = link.transform {
            transform::transform_layer(l, None, &matrix, interpolation, light, None, Default::default())?;
            l.offset = offset;
        }
        l.link = Some(Arc::new(Link { path: link.path.clone(), rendered: l.tiles.clone(), source: pixels.size, transform: link.transform, embedded: None }));
        let new = l.doc_rect();
        work.edited = true;
        work.mark_dirty(old);
        work.mark_dirty(new);
        work.mark_structure();
        self.publish_preview();
        Ok(())
    }

    fn import(&mut self, src: State, at: gimp_engine::command::LayerPosition) -> Result<CommandOutcome> {
        let work = self.work.as_mut().ok_or(EngineError::TransactionClosed)?;
        let mut out = CommandOutcome::default();
        work.edited = true;
        // 來源的色彩描述檔和影像不同時,先轉到影像的(GIMP `file_open_layers` 的 `gimp_item_convert`:
        // 相對色度、黑點補償)。索引色、灰階對彩色的組合不轉。
        let mut src = src;
        if src.icc_profile != work.state.icc_profile && src.colormap.is_none() && work.state.colormap.is_none() && src.format.is_gray() == work.state.format.is_gray() {
            let dest = work.state.icc_profile.as_deref().cloned();
            let mut from = Work::new(src, Arc::new(AtomicU64::new(1)));
            let env = Env { doc: self.slot.id, registry: &self.eng.registry, brushes: &self.eng.brushes, is_cancelled: &|| false, progress: &|_, _| {}, active: [true; 4] };
            colormgmt::convert(&mut from, dest, gimp_engine::RenderingIntent::RelativeColorimetric, true, &env)?;
            src = from.state;
        }
        merge::import_layers(work, self.slot.id, src, at, &mut out)?;
        self.publish_preview();
        Ok(out)
    }

    fn execute_inner(&mut self, cmd: Command) -> Result<CommandOutcome> {
        let work = self.work.as_mut().ok_or(EngineError::TransactionClosed)?;
        if doc_of(&cmd).is_some_and(|d| d != self.slot.id) {
            return Err(EngineError::InvalidArgument { name: "doc".into(), reason: "command targets a different document than the transaction".into() });
        }
        if let Some(r) = self.eng.mirror_guide_command(&cmd) {
            return r;
        }
        let paste = match &cmd {
            Command::Paste { floating, in_place, .. } => Some((*floating, *in_place, false, None)),
            Command::PasteInto { in_place, .. } => Some((true, *in_place, true, None)),
            Command::PasteNamed { name, floating, in_place, .. } => Some((*floating, *in_place, false, Some(name))),
            Command::PasteNamedInto { name, in_place, .. } => Some((true, *in_place, true, Some(name))),
            Command::PasteInView { floating, .. } => Some((*floating, false, false, None)),
            _ => None,
        };
        if let Some((floating, in_place, into, name)) = paste {
            let clip = match name {
                Some(name) => clipboard::buffer(name).ok_or_else(|| EngineError::NotAllowed("there is no such buffer".into()))?,
                None => clipboard::CLIPBOARD.lock().unwrap().clone().ok_or_else(|| EngineError::NotAllowed("the clipboard is empty".into()))?,
            };
            work.edited = true;
            let view = match &cmd {
                Command::PasteInView { view, .. } => Some(*view),
                _ => None,
            };
            let result = clipboard::paste(work, self.slot.id, &clip, floating, in_place, into, view);
            self.publish_preview();
            return result.map(|id| CommandOutcome { created_layers: vec![id], ..Default::default() });
        }
        if let Command::CageTransform { layer, source, dest, fill, draft, .. } = &cmd {
            let selection = work.state.selection.clone();
            let target = work.state.layer_mut(*layer).ok_or(EngineError::LayerNotFound(self.slot.id, *layer))?;
            let step = meshwarp::draft_step(target, *draft);
            let rect = composite::pool().install(|| cage::apply(target, source, dest, *fill, selection.as_deref(), step));
            work.edited = true;
            work.mark_dirty(rect);
            self.publish_preview();
            return Ok(CommandOutcome::default());
        }
        if let Command::MeshWarp { layer, quads, draft, .. } = &cmd {
            let selection = work.state.selection.clone();
            let target = work.state.layer_mut(*layer).ok_or(EngineError::LayerNotFound(self.slot.id, *layer))?;
            let step = meshwarp::draft_step(target, *draft);
            let rect = composite::pool().install(|| meshwarp::apply(target, quads, selection.as_deref(), step));
            work.edited = true;
            work.mark_dirty(rect);
            self.publish_preview();
            return Ok(CommandOutcome::default());
        }
        if let Command::SeamlessClone { layer, center, refine, .. } = &cmd {
            let clip = clipboard::CLIPBOARD.lock().unwrap().clone().ok_or_else(|| EngineError::NotAllowed("the clipboard is empty".into()))?;
            let paste = clip.layers.first().ok_or_else(|| EngineError::NotAllowed("the clipboard is empty".into()))?;
            let selection = work.state.selection.clone();
            let target = work.state.layer_mut(*layer).ok_or(EngineError::LayerNotFound(self.slot.id, *layer))?;
            let rect = seamless::apply(target, paste, *center, *refine, selection.as_deref())?;
            work.edited = true;
            work.mark_dirty(rect);
            self.publish_preview();
            return Ok(CommandOutcome::default());
        }
        let cancel = self.ctl.cancel.clone();
        let is_cancelled = move || cancel.load(Ordering::Relaxed);
        let (eng, task, doc) = (self.eng.clone(), self.ctl.task, self.slot.id);
        let progress = move |fraction: f32, label: &str| {
            if let Some(task) = task {
                eng.emit(EngineEvent::TaskChanged { task, doc: Some(doc), state: TaskState::Running, fraction, label: label.to_owned() });
            }
        };
        let env = Env { doc, registry: &self.eng.registry, brushes: &self.eng.brushes, is_cancelled: &is_cancelled, progress: &progress, active: self.slot.components.lock().unwrap().active };
        let draft = if self.slot.interactive.load(Ordering::Relaxed)
            && matches!(cmd, Command::ApplyFilter { .. } | Command::AddEffect { .. })
            && let Some(mut batch) = preview::filter_draft(&work.state, &cmd, &env, self.slot.snapshot.read().unwrap().revision)
        {
            display_color(&self.slot, &mut batch);
            *self.slot.draft.lock().unwrap() = Some(batch);
            self.eng.emit(EngineEvent::PreviewChanged { doc, region: Rect::new(0, 0, work.state.size.w, work.state.size.h) });
            true
        } else {
            false
        };
        let result = apply(work, cmd, &env);
        // 失敗的命令也可能已改了一部分(沒有自動回復),所以不論成敗都發布。
        self.publish_preview();
        if draft {
            self.slot.draft.lock().unwrap().take();
        }
        result
    }

    /// 把工作副本目前的狀態發布成即時預覽,並通知前端。沒有新的變動時什麼都不做。
    fn publish_preview(&mut self) {
        let Some(work) = self.work.as_mut() else { return };
        work.enforce_colormap();
        if work.delta.is_none() && !work.structure_delta {
            return;
        }
        // 結構變動(沒有像素髒區域)時,預覽事件的範圍是整張圖;快取失效則與提交路徑一致,只看像素髒區域。
        let delta = work.delta.take();
        work.structure_delta = false;
        let snapshot = Arc::new(work.state.clone());
        let region = delta.unwrap_or_else(|| Rect::new(0, 0, work.state.size.w, work.state.size.h));
        {
            let mut guard = self.slot.preview.lock().unwrap();
            let p = guard.get_or_insert_with(|| Preview { state: snapshot.clone(), cache: None, backlog: vec![], touched: None, moving: Default::default() });
            p.state = snapshot;
            p.moving.moved();
            if let Some(d) = delta {
                match p.cache.as_mut() {
                    Some(c) => c.apply_dirty(d),
                    None => p.backlog.push(d),
                }
            }
            p.touched = apply::union(p.touched, region);
        }
        self.eng.emit(EngineEvent::PreviewChanged { doc: self.slot.id, region });
    }

    fn commit_inner(mut self, mut out: CommandOutcome) -> Result<CommandOutcome> {
        let mut work = self.work.take().ok_or(EngineError::TransactionClosed)?;
        work.enforce_colormap();
        if self.ctl.cancel.load(Ordering::Relaxed) {
            return Err(EngineError::Cancelled);
        }
        out.revision = self.eng.commit(&self.slot, work, &self.label);
        Ok(out)
    }
}

impl Drop for MemTx {
    fn drop(&mut self) {
        // 未提交就丟棄 = 回復:工作副本直接丟掉,文件從未被碰過。
        // 先清掉預覽再放開寫入權;提交時預覽已被 `commit` 取走,這裡就是空的。
        let leftover = self.slot.preview.lock().unwrap().take();
        self.slot.busy.store(false, Ordering::Release);
        if let Some(Preview { touched: Some(region), .. }) = leftover {
            self.eng.emit(EngineEvent::PreviewChanged { doc: self.slot.id, region });
        }
    }
}

impl Transaction for MemTx {
    fn id(&self) -> TransactionId {
        self.id
    }

    fn doc(&self) -> DocId {
        self.slot.id
    }

    fn execute(&mut self, command: Command) -> Result<CommandOutcome> {
        self.execute_inner(command)
    }

    fn restart(&mut self) -> Result<()> {
        let old = self.work.as_ref().ok_or(EngineError::TransactionClosed)?;
        let base = self.slot.core.lock().unwrap().state().clone();
        let mut work = Work::new((*base).clone(), old.next_layer_id.clone());
        work.background = old.background;
        // 上一次預覽畫過的範圍,下一次發布時一起失效。
        work.delta = self.slot.preview.lock().unwrap().as_ref().and_then(|p| p.touched);
        self.work = Some(work);
        Ok(())
    }

    fn commit(self: Box<Self>) -> Result<CommandOutcome> {
        (*self).commit_inner(CommandOutcome::default())
    }

    fn rollback(self: Box<Self>) -> Result<()> {
        Ok(())
    }

    fn cancel_flag(&self) -> Option<Arc<AtomicBool>> {
        Some(self.ctl.cancel.clone())
    }
}

// ───────────────────────── 任務 ─────────────────────────

struct MemTask(Arc<TaskInner>);

impl TaskHandle for MemTask {
    fn id(&self) -> TaskId {
        self.0.id
    }

    fn state(&self) -> TaskState {
        *self.0.state.lock().unwrap()
    }

    fn cancel(&self) {
        let mut s = self.0.state.lock().unwrap();
        if matches!(*s, TaskState::Queued | TaskState::Running) {
            *s = TaskState::Cancelling;
            self.0.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn wait(self: Box<Self>) -> Result<CommandOutcome> {
        let mut r = self.0.result.lock().unwrap();
        while r.is_none() {
            r = self.0.done.wait(r).unwrap();
        }
        r.take().expect("result present")
    }
}

// ───────────────────────── Engine ─────────────────────────

impl Engine for MemEngine {
    fn register_brush(&self, gbr: &[u8]) -> Result<gimp_engine::model::BrushInfo> {
        // `.vbr`(生成式筆刷)是文字檔,以 `GIMP-VBR` 開頭;其餘當 `.gbr` / `.gpb`。
        let invalid = |reason| EngineError::InvalidArgument { name: "brush".into(), reason };
        let brush = if gbr.first().is_some_and(|&b| b != 0) && !gbr.starts_with(b"GIMP-VBR") {
            // `.gih`:以文字的名稱行開頭(`.gbr` 的第一個位元組是檔頭大小的高位元組,一定是 0)。
            brush::LibraryBrush::Pipe(std::sync::Arc::new(brush::BrushPipe::from_gih(gbr).map_err(invalid)?))
        } else if gbr.starts_with(b"GIMP-VBR") {
            let text = std::str::from_utf8(gbr).map_err(|e| invalid(e.to_string()))?;
            brush::LibraryBrush::Generated(std::sync::Arc::new(brush::GeneratedBrush::from_vbr(text).map_err(invalid)?))
        } else {
            brush::LibraryBrush::Bitmap(std::sync::Arc::new(brush::LoadedBrush::from_gbr(gbr).map_err(invalid)?))
        };
        Ok(brush_info(&self.inner.brushes.register(brush)))
    }

    fn remove_brush(&self, name: &str) -> bool {
        self.inner.brushes.remove(name)
    }

    fn brush_mask(&self, name: &str) -> Option<(usize, usize, Vec<u8>)> {
        self.inner.brushes.mask(name)
    }

    fn brushes(&self) -> Vec<gimp_engine::model::BrushInfo> {
        self.inner.brushes.all().iter().map(brush_info).collect()
    }

    fn execute(&self, command: Command) -> Result<CommandOutcome> {
        self.inner.run(command, Ctl { cancel: Arc::new(AtomicBool::new(false)), task: None })
    }

    fn submit(&self, command: Command) -> Result<Box<dyn TaskHandle>> {
        let id = TaskId(self.inner.next_task.fetch_add(1, Ordering::Relaxed));
        let task = Arc::new(TaskInner {
            id,
            state: Mutex::new(TaskState::Queued),
            cancel: Arc::new(AtomicBool::new(false)),
            done: Condvar::new(),
            result: Mutex::new(None),
        });
        self.inner.tasks.lock().unwrap().insert(id, task.clone());
        let doc = doc_of(&command);
        let (inner, t) = (self.inner.clone(), task.clone());
        std::thread::spawn(move || {
            let notify = |state: TaskState, fraction: f32| {
                inner.emit(EngineEvent::TaskChanged { task: id, doc, state, fraction, label: String::new() });
            };
            {
                let mut s = t.state.lock().unwrap();
                if *s == TaskState::Cancelling {
                    drop(s);
                    *t.result.lock().unwrap() = Some(Err(EngineError::Cancelled));
                    *t.state.lock().unwrap() = TaskState::Cancelled;
                    notify(TaskState::Cancelled, 0.0);
                    t.done.notify_all();
                    return;
                }
                *s = TaskState::Running;
            }
            notify(TaskState::Running, 0.0);
            let result = inner.run(command, Ctl { cancel: t.cancel.clone(), task: Some(id) });
            let final_state = match &result {
                Ok(_) => TaskState::Completed,
                Err(EngineError::Cancelled) => TaskState::Cancelled,
                Err(e) => {
                    inner.emit(EngineEvent::Message { level: MessageLevel::Error, text: format!("{e}") });
                    TaskState::Failed
                }
            };
            *t.state.lock().unwrap() = final_state;
            *t.result.lock().unwrap() = Some(result);
            notify(final_state, 1.0);
            t.done.notify_all();
            inner.tasks.lock().unwrap().remove(&id);
        });
        Ok(Box::new(MemTask(task)))
    }

    fn cancel(&self, task: TaskId) {
        if let Some(t) = self.inner.tasks.lock().unwrap().get(&task) {
            MemTask(t.clone()).cancel();
        }
    }

    fn transaction(&self, doc: DocId, label: &str) -> Result<Box<dyn Transaction>> {
        let tx = self.inner.begin(doc, label, Ctl { cancel: Arc::new(AtomicBool::new(false)), task: None })?;
        Ok(Box::new(tx))
    }

    fn undo(&self, doc: DocId) -> Result<()> {
        let cur = self.inner.slot(doc)?.core.lock().unwrap().current;
        if cur == 0 {
            return Ok(());
        }
        self.inner.move_in_history(doc, cur - 1)
    }

    fn redo(&self, doc: DocId) -> Result<()> {
        let cur = self.inner.slot(doc)?.core.lock().unwrap().current;
        self.inner.move_in_history(doc, cur + 1)
    }

    fn goto_history(&self, doc: DocId, state: HistoryId) -> Result<()> {
        let target = {
            let slot = self.inner.slot(doc)?;
            let core = slot.core.lock().unwrap();
            if state == core.initial_id { Some(0) } else { core.steps.iter().position(|s| s.id == state).map(|i| i + 1) }
        };
        match target {
            Some(t) => self.inner.move_in_history(doc, t),
            None => Err(EngineError::InvalidArgument { name: "state".into(), reason: "history state does not exist".into() }),
        }
    }

    fn undo_state(&self, doc: DocId) -> Result<UndoState> {
        let slot = self.inner.slot(doc)?;
        let core = slot.core.lock().unwrap();
        Ok(UndoState {
            steps: core.steps.iter().map(|s| HistoryStep { id: s.id, label: s.label.clone() }).collect(),
            current: core.current,
            current_id: core.history_id(),
            initial_id: core.initial_id,
        })
    }

    fn clear_history(&self, doc: DocId) -> Result<()> {
        let slot = self.inner.slot(doc)?;
        if slot.busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return Err(EngineError::DocumentBusy(doc));
        }
        let revision = {
            let mut core = slot.core.lock().unwrap();
            (core.initial, core.initial_id) = (core.state().clone(), core.history_id());
            core.steps.clear();
            core.current = 0;
            core.revision = Revision(core.revision.0 + 1);
            self.inner.refresh_snapshot(&slot, &core);
            core.revision
        };
        slot.busy.store(false, Ordering::Release);
        self.inner.emit(EngineEvent::StructureChanged { doc, revision });
        Ok(())
    }

    fn components(&self, doc: DocId) -> Result<gimp_engine::command::Components> {
        Ok(*self.inner.slot(doc)?.components.lock().unwrap())
    }

    fn export_paths(&self, doc: DocId, path: Option<gimp_engine::PathId>) -> Result<String> {
        let slot = self.inner.slot(doc)?;
        let core = slot.core.lock().unwrap();
        let st = core.state();
        let paths: Vec<_> = st.paths.iter().filter(|p| path.is_none_or(|id| p.id == id)).cloned().collect();
        Ok(crate::svg_paths::export(st.size, st.resolution, st.unit, &paths))
    }

    fn documents(&self) -> Vec<DocId> {
        let mut v: Vec<DocId> = self.inner.docs.lock().unwrap().keys().copied().collect();
        v.sort();
        v
    }

    fn document(&self, doc: DocId) -> Result<DocumentSnapshot> {
        Ok(self.inner.slot(doc)?.snapshot.read().unwrap().clone())
    }

    fn preview_transform(&self, doc: DocId, transform: Option<(LayerId, Projective, Interpolation)>) -> Result<()> {
        let slot = self.inner.slot(doc)?;
        // 預覽用縮小的 8 位元影子狀態(`preview.rs`),16 位元文件沒有即時的變形預覽(提交時才看到結果)。
        if transform.is_some() && slot.core.lock().unwrap().state().format.precision != gimp_engine::Precision::U8 {
            return Ok(()); // 靜默略過:工具每次移動都會呼叫,回錯誤會洗版
        }
        let size = {
            let mut guard = slot.transforming.lock().unwrap();
            match transform {
                Some((layer, matrix, interpolation)) => {
                    let preview = guard.get_or_insert_default();
                    preview.set_style(*slot.preview_style.lock().unwrap());
                    preview.set_transform((layer, transform::widen(matrix), interpolation));
                }
                None if guard.take().is_none() => return Ok(()),
                None => {}
            }
            slot.core.lock().unwrap().state().size
        };
        self.inner.emit(EngineEvent::PreviewChanged { doc, region: Rect::new(0, 0, size.w, size.h) });
        Ok(())
    }

    fn set_preview_style(&self, doc: DocId, on_top: bool, opacity: f32) -> Result<()> {
        *self.inner.slot(doc)?.preview_style.lock().unwrap() = on_top.then_some(opacity.clamp(0.0, 1.0));
        Ok(())
    }

    fn preview_warp(&self, doc: DocId, warp: Option<(LayerId, Arc<gimp_engine::warp::WarpMap>, Interpolation)>) -> Result<()> {
        let slot = self.inner.slot(doc)?;
        if warp.is_some() && slot.core.lock().unwrap().state().format.precision != gimp_engine::Precision::U8 {
            return Ok(()); // 同 `preview_transform`:16 位元與浮點文件沒有即時預覽
        }
        let size = {
            let mut guard = slot.transforming.lock().unwrap();
            match warp {
                Some(w) => {
                    guard.get_or_insert_default().set_warp(Some(w));
                }
                None => {
                    let Some(p) = guard.as_mut() else { return Ok(()) };
                    if !p.set_warp(None) {
                        return Ok(());
                    }
                    if p.is_idle() {
                        *guard = None;
                    }
                }
            }
            slot.core.lock().unwrap().state().size
        };
        self.inner.emit(EngineEvent::PreviewChanged { doc, region: Rect::new(0, 0, size.w, size.h) });
        Ok(())
    }

    fn selection_outline(&self, doc: DocId) -> Result<gimp_engine::SelectionOutline> {
        let slot = self.inner.slot(doc)?;
        let (sel, revision) = {
            let core = slot.core.lock().unwrap();
            (core.state().selection.clone(), core.revision)
        };
        Ok(gimp_engine::SelectionOutline { revision, loops: sel.map(|s| s.outline()).unwrap_or_default() })
    }

    fn floating_outline(&self, doc: DocId) -> Result<gimp_engine::SelectionOutline> {
        let slot = self.inner.slot(doc)?;
        let (state, revision) = {
            let core = slot.core.lock().unwrap();
            (core.state().clone(), core.revision)
        };
        Ok(gimp_engine::SelectionOutline { revision, loops: float::outline(&state) })
    }

    fn wand_outline(&self, doc: DocId, layer: LayerId, at: Point, options: &WandOptions, level: u8) -> Result<gimp_engine::SelectionOutline> {
        let slot = self.inner.slot(doc)?;
        let (state, revision) = {
            let core = slot.core.lock().unwrap();
            (core.state().clone(), core.revision)
        };
        let options = WandOptions { feather_radius: 0.0, ..*options };
        let step = 1i32 << level.min(6);
        let size = Size { w: state.size.w.div_ceil(step as u32), h: state.size.h.div_ceil(step as u32) };
        let flat;
        let (mut merged, mut single);
        let (src, origin): (&mut dyn selection::PixelSource, Point) = if options.sample_merged {
            flat = flatten8(&state);
            merged = selection::FlatPixels { w: flat.size.w as i32, h: flat.size.h as i32, data: &flat.data };
            (&mut merged, Point { x: 0, y: 0 })
        } else {
            let layer = state.layer(layer).ok_or(EngineError::LayerNotFound(doc, layer))?;
            single = selection::LayerPixels::new(layer);
            (&mut single, layer.offset)
        };
        let found = if step == 1 {
            selection::Selection::wand(state.size, src, origin, at, &options)
        } else {
            let seed = Point { x: at.x.div_euclid(step), y: at.y.div_euclid(step) };
            let mut sampled = selection::Sampled { inner: src, origin, at, seed, step, size };
            selection::Selection::wand(size, &mut sampled, Point { x: 0, y: 0 }, seed, &options)
        };
        let mut loops = found.map(|s| s.outline()).unwrap_or_default();
        for p in loops.iter_mut().flatten() {
            *p = Point { x: (p.x * step).min(state.size.w as i32), y: (p.y * step).min(state.size.h as i32) };
        }
        Ok(gimp_engine::SelectionOutline { revision, loops })
    }

    fn render_tiles(&self, request: &RenderRequest, known: &[TileVersion]) -> Result<RenderBatch> {
        let slot = self.inner.slot(request.doc)?;
        let mut batch = self.render_untransformed(&slot, request, known)?;
        display_color(&slot, &mut batch);
        Ok(batch)
    }

    fn subscribe(&self, options: SubscribeOptions) -> Receiver<EngineEvent> {
        let (tx, rx) = sync_channel(options.capacity.max(1));
        self.inner.subs.lock().unwrap().push(Subscriber { tx, lagged: AtomicBool::new(false) });
        rx
    }

    fn procedures(&self) -> Vec<ProcedureInfo> {
        self.inner.registry.list().cloned().collect()
    }

    fn formats(&self) -> Vec<FormatInfo> {
        self.inner
            .formats
            .iter()
            .map(|f| FormatInfo {
                name: f.name().into(),
                extensions: f.extensions().iter().map(|e| e.to_string()).collect(),
                can_read: f.can_read(),
                can_write: f.can_write(),
                is_native: f.is_native(),
                capabilities: f.capabilities(),
            })
            .collect()
    }

    fn check_export(&self, doc: DocId, format: &str) -> Result<Vec<LossWarning>> {
        let fmt = self
            .inner
            .formats
            .iter()
            .find(|f| f.name() == format)
            .ok_or_else(|| EngineError::UnsupportedFormat(format.into()))?;
        let caps = fmt.capabilities();
        let info = self.document(doc)?;
        let mut w = Vec::new();
        let mut warn = |kind, detail: &str| w.push(LossWarning { kind, detail: detail.into() });
        if count_layers(&info.layers) > 1 && !caps.layers {
            warn(LossKind::LayersFlattened, "multiple layers will be flattened into one image");
        }
        if info.layers.iter().any(|l| l.blend != BlendMode::Normal) && !caps.blend_modes {
            warn(LossKind::BlendModesLost, "blend modes will be baked into the composite");
        }
        if info.layers.iter().any(|l| !l.effects.is_empty()) && !caps.effects {
            warn(LossKind::EffectsMerged, "non-destructive filters will be merged into pixels");
        }
        Ok(w)
    }

    fn register_icc_profile(&self, _name: &str, data: &[u8]) -> Result<ProfileId> {
        // 以內容雜湊當 ID,同內容重複註冊得到同一個 ID。
        let mut h: u64 = 0xcbf29ce484222325;
        for b in data {
            h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
        }
        Ok(ProfileId(h))
    }

    fn recoverable_documents(&self) -> Vec<RecoverableDocument> {
        Vec::new()
    }

    fn recover(&self, _id: RecoveryId) -> Result<DocId> {
        Err(EngineError::NotAllowed("the in-memory engine has no crash recovery".into()))
    }

    fn discard_recovery(&self, _id: RecoveryId) -> Result<()> {
        Ok(())
    }
}

fn brush_info(b: &brush::BrushSource) -> gimp_engine::model::BrushInfo {
    let (width, height) = b.size();
    let (size, hardness, aspect_ratio, angle, spacing) = b.defaults();
    gimp_engine::model::BrushInfo {
        name: b.name().to_string(),
        width: width as u32,
        height: height as u32,
        spacing,
        color: b.is_color(),
        generated: matches!(b, brush::BrushSource::Generated(_)),
        size,
        hardness,
        aspect_ratio,
        angle,
    }
}
