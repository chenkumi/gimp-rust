//! 兩個畫布原型(GPUI / NSH)共用的、與 UI 框架無關的部分:
//! 視口數學、BGRA 影像金字塔(分塊)、模糊壓力負載、自動化基準與統計。

pub mod bench;
pub mod pyramid;
pub mod viewport;

pub use bench::{Bench, FrameStats, Phase};
pub use pyramid::{Pyramid, TILE, TileKey};
pub use viewport::Viewport;
