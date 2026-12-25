//! 復原歷史的上限(`app/core/gimpimage-undo.c` 的 `gimp_image_undo_free_space`):最多 [`MAX_STEPS`] 步,
//! 超過記憶體上限就丟最舊的,但至少留 [`MIN_STEPS`] 步。
//!
//! 未對齊:用量只算像素分塊(圖層、效果輸出、圖層遮罩、選取),不含文字、路徑等;上限不能在偏好設定改;
//! 非 Windows 平台不查實體記憶體,固定 1 GiB。

use std::sync::Arc;

use crate::state::{State, STORE_TILE};

/// `levels_of_undo` 的預設。
pub(crate) const MIN_STEPS: usize = 5;
pub(crate) const MAX_STEPS: usize = 1024;

/// `undo-size` 的預設:實體記憶體的 1/8(`gimpcoreconfig.c`)。
pub(crate) fn default_size() -> u64 {
    physical_memory().map_or(1 << 30, |m| m / 8)
}

#[cfg(windows)]
fn physical_memory() -> Option<u64> {
    #[repr(C)]
    struct Status {
        length: u32,
        load: u32,
        total_physical: u64,
        rest: [u64; 6],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
    }
    let mut status = Status { length: std::mem::size_of::<Status>() as u32, load: 0, total_physical: 0, rest: [0; 6] };
    // 結構與 `MEMORYSTATUSEX` 相同,長度欄位已填好。
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.total_physical)
}

#[cfg(not(windows))]
fn physical_memory() -> Option<u64> {
    None
}

/// 只為了能回到 `old` 而留著的位元組:`old` 裡沒有和 `new` 共享的分塊。
pub(crate) fn retained(old: &State, new: &State) -> u64 {
    let mut bytes = 0;
    for layer in &old.layers {
        let now = new.layers.iter().find(|l| l.id == layer.id);
        let mut add = |tiles: &std::collections::HashMap<_, Arc<[u8]>>, kept: Option<&std::collections::HashMap<_, Arc<[u8]>>>| {
            // A solid fill can share one allocation across many coordinates.
            let mut discarded = std::collections::HashMap::new();
            for (coord, tile) in tiles {
                if !kept.and_then(|k| k.get(coord)).is_some_and(|k| Arc::ptr_eq(k, tile)) {
                    discarded.insert(tile.as_ptr(), tile.len() as u64);
                }
            }
            if !discarded.is_empty() {
                if let Some(kept) = kept {
                    for tile in kept.values() {
                        discarded.remove(&tile.as_ptr());
                    }
                }
                bytes += discarded.values().sum::<u64>();
            }
        };
        add(&layer.tiles, now.map(|l| &l.tiles));
        if let Some(e) = &layer.effected {
            add(&e.tiles, now.and_then(|l| l.effected.as_ref()).map(|e| &e.tiles));
        }
        if let Some(m) = &layer.mask {
            add(&m.tiles, now.and_then(|l| l.mask.as_ref()).map(|m| &m.tiles));
        }
    }
    if let Some(s) = &old.selection
        && !new.selection.as_ref().is_some_and(|n| Arc::ptr_eq(n, s))
    {
        bytes += s.stored_tiles() as u64 * (STORE_TILE as u64).pow(2);
    }
    bytes
}
