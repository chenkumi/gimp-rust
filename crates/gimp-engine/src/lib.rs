//! # gimp-engine:介面草案 v2
//!
//! 這個 crate 是「命令層」:UI、CLI、腳本、外掛全部只透過它操作影像。
//! 它**不依賴任何 UI 框架、GPU API(wgpu)或非同步執行環境**,也不規定像素如何儲存。
//!
//! ```text
//!   前端(gimp-ui / gimp-cli / 腳本 / 外掛)
//!        │  execute / submit / transaction          ▲ subscribe() → EngineEvent
//!        ▼                                          │
//!   ┌─────────────────────── Engine ───────────────────────────┐
//!   │ 命令分派 → 交易(單一寫入者)→ Undo(HistoryId)→ 事件     │
//!   │ ProcedureRegistry(內建 + 外掛)  FileFormat 們            │
//!   │ render_tiles(known) → RenderBatch{revision, tiles}        │
//!   └───────────────────────────────────────────────────────────┘
//! ```
//!
//! 設計規則(違反任何一條,Undo、一致性或外掛隔離就會壞掉):
//!
//! 1. **所有修改都經過引擎**(`execute` / `submit` / `Transaction::execute`)。前端與外掛不能直接改文件。
//! 2. **每份文件單一寫入者**:同時只能有一個交易;第二個得到 `DocumentBusy`,不阻塞。
//! 3. **外掛只透過 [`ImageAccess`] 讀寫像素**(以分塊為單位),寫入由引擎記入 Undo。
//! 4. **查詢回傳 O(1) 快照**([`DocumentInfo`]),不回傳可變參考。
//! 5. **所有「可能過期」的資料都帶 [`Revision`]**:事件、渲染批次、命令結果。
//! 6. **「有未存檔修改」看 [`HistoryId`],不看 `Revision`**。
//! 7. **API 不洩漏儲存細節**:沒有固定分塊尺寸、沒有像素容器型別是核心模型。
//!    Tile Store、Copy-on-Write、記憶體預算與換出都是內部實作,可以隨時重寫。

pub mod color;
pub mod command;
pub mod config;
pub mod engine;
pub mod error;
pub mod event;
pub mod extension;
pub mod geometry;
pub mod gradient;
pub mod ids;
pub mod model;
pub mod pattern;
pub mod render;
pub mod task;
pub mod transaction;
pub mod undo;
pub mod warp;

pub use color::{AlphaMode, BlendSpace, ColorModel, ColorSpace, PixelFormat, Precision, Primaries, TransferFunction};
pub use command::{TraceOptions, StrokeSource, StrokeCap, StrokeJoin, StrokeStyle, DistanceMetric, GradientBlendSpace, GradientOptions, GradientRepeat, GradientShape, Command, CommandOutcome, DisplayColor, Interpolation, ProcedureCall, RenderingIntent, SoftProof, Value};
pub use config::EngineConfig;
pub use engine::{Engine, FormatInfo};
pub use error::{EngineError, Result};
pub use event::{Delivery, EngineEvent, SubscribeOptions};
pub use extension::{
    FileFormat, FormatCapabilities, ImageAccess, LossWarning, PixelTile, Procedure, ProcedureInfo,
    ProcedureRegistry,
};
pub use pattern::Pattern;
pub use gradient::{EndColor, Gradient, Segment, SegmentColor, SegmentType};
pub use geometry::{projective, Affine, Projective, Point, Rect, Rgba, Size, TileCoord};
pub use ids::{SamplePointId, PathId, ChannelId, DocId, EffectId, GuideId, HistoryId, LayerId, Revision, TaskId, TransactionId};
pub use model::{BlendIf, MAX_CUSTOM_DASH, TextCap, TextDash, TextDirection, TextHinting, TextJoin, TextJustify, TextOutline, TextOutlineDirection, TextOutlineMode, TextParams, ColorPickMode, SamplePoint, PathInfo, PathLocks, PathNode, PathStroke, BlendMode, ChannelInfo, DocumentInfo, Simulation, EffectInfo, Grid, GridStyle, Resolution, Unit, Guide, GuideStyle, LayerFlags, LayerInfo, LinkInfo, Orientation, Rotation, LayerKind, SelectionOutline, VectorParams, VectorStroke};
pub use render::{DisplayFormat, RenderBatch, RenderRequest, RenderedTile, TilePixels};
pub use task::{TaskHandle, TaskState};
pub use transaction::Transaction;
pub use undo::UndoState;
