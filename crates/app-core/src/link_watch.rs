//! 連結圖層的來源檔變動時自動重新載入(`gimplink.c` 的檔案監看)。
//!
//! 用定時查修改時間代替系統的檔案通知:時間變了、而且連續兩次查到的一樣(寫完了,GIMP 等的是
//! `CHANGES_DONE_HINT`)才重新載入。手繪改過的圖層不動。未對齊:GIMP 的自動更新不進復原記錄,這裡是一般的
//! 「Reload Linked Layer」步驟;剛開啟文件時以當時的來源檔為準,不立刻重算。

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use gimp_engine::{LayerId, LayerInfo};

const EVERY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct LinkWatch {
    checked: Option<Instant>,
    /// 每個連結圖層:(反映在像素裡的修改時間, 上一次看到的修改時間)。
    seen: HashMap<LayerId, (SystemTime, SystemTime)>,
}

impl LinkWatch {
    pub(crate) fn due(&mut self) -> bool {
        let due = self.checked.is_none_or(|t| t.elapsed() >= EVERY);
        if due {
            self.checked = Some(Instant::now());
        }
        due
    }

    /// 要重新載入的一個圖層;`busy` 時只記錄、不回報。
    pub(crate) fn changed(&mut self, layers: &[LayerInfo], busy: bool) -> Option<LayerId> {
        for l in layers {
            if let Some(found) = self.changed(&l.children, busy) {
                return Some(found);
            }
            let Some(link) = l.link.as_ref().filter(|k| !k.modified && !k.embedded) else { continue };
            let Some(now) = modified(&link.path) else { continue };
            let (applied, last) = self.seen.entry(l.id).or_insert((now, now));
            let settled = *last == now;
            *last = now;
            if now != *applied && settled && !busy {
                *applied = now;
                return Some(l.id);
            }
        }
        None
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}
