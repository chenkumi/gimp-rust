//! 文件集合:一個程序裡的多份文件(分頁)與目前的那一份。
//!
//! 對應 GIMP 的單視窗模式(`GimpImageWindow` 的 notebook,每份影像一頁)。每份文件是一個獨立的 `Session`
//! (自己的引擎、工具與模型);切換分頁只換「目前的 `Session`」,前端靠 `epoch` 得知要重設畫面狀態
//! (視口、分塊紋理與背景工作)。沒有目前以外的文件被泵送事件:引擎事件會排在佇列裡,切回來時一次處理。

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::Session;

#[derive(Clone)]
pub struct Workspace(Arc<Inner>);

struct Inner {
    docs: Mutex<Vec<Session>>,
    active: AtomicUsize,
    epoch: AtomicU64,
}

/// 分頁列的一個分頁。
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub name: String,
    pub dirty: bool,
}

impl Workspace {
    pub fn new(first: Session) -> Self {
        Self(Arc::new(Inner { docs: Mutex::new(vec![first]), active: AtomicUsize::new(0), epoch: AtomicU64::new(1) }))
    }

    /// 目前的文件(`Session` 只是共享指標,複製很便宜)。
    pub fn active(&self) -> Session {
        let docs = self.0.docs.lock().unwrap();
        docs[self.0.active.load(Ordering::Relaxed).min(docs.len() - 1)].clone()
    }

    /// 目前的文件與它對應的 `epoch`,在同一次鎖定內取得:渲染執行緒不會拿到舊文件卻記住新的 `epoch`。
    pub fn active_with_epoch(&self) -> (Session, u64) {
        let docs = self.0.docs.lock().unwrap();
        (docs[self.0.active.load(Ordering::Relaxed).min(docs.len() - 1)].clone(), self.0.epoch.load(Ordering::Relaxed))
    }

    pub fn active_index(&self) -> usize {
        self.0.active.load(Ordering::Relaxed)
    }

    pub fn len(&self) -> usize {
        self.0.docs.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// 目前文件換了(切換、新增、關閉)就加一:前端據此重設視口與分塊快取。
    pub fn epoch(&self) -> u64 {
        self.0.epoch.load(Ordering::Relaxed)
    }

    /// 新增分頁並切過去(GIMP:開啟的影像成為目前的分頁)。
    pub fn add(&self, session: Session) {
        let mut docs = self.0.docs.lock().unwrap();
        docs.push(session);
        self.0.active.store(docs.len() - 1, Ordering::Relaxed);
        self.0.epoch.fetch_add(1, Ordering::Relaxed);
    }

    pub fn activate(&self, index: usize) {
        let docs = self.0.docs.lock().unwrap();
        if index < docs.len() && index != self.0.active.load(Ordering::Relaxed) {
            self.0.active.store(index, Ordering::Relaxed);
            self.0.epoch.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// 關閉一個分頁;回傳是否還有文件(最後一份關掉時留著它,呼叫端應該結束程式)。
    /// 關掉目前的分頁後,目前的換成右邊的(沒有就是左邊的)。
    pub fn close(&self, index: usize) -> bool {
        let mut docs = self.0.docs.lock().unwrap();
        if docs.len() <= 1 || index >= docs.len() {
            return false;
        }
        docs.remove(index);
        let active = self.0.active.load(Ordering::Relaxed);
        let next = if index < active { active - 1 } else { active.min(docs.len() - 1) };
        self.0.active.store(next, Ordering::Relaxed);
        self.0.epoch.fetch_add(1, Ordering::Relaxed);
        true
    }

    pub fn tabs(&self) -> Vec<Tab> {
        self.0.docs.lock().unwrap().iter().map(|s| s.tab()).collect()
    }
}
