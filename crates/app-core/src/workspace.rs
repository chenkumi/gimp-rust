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
    /// 沒有任何文件時的「目前文件」:一份看不見的 1×1 空白,讓 `active()` 永遠有東西可回(前端不顯示它,也不該存它)。
    placeholder: Option<Session>,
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
        // 關掉最後一份文件後,沒有文件可當 `active()`:備一個不顯示的空白文件頂著(同 `empty`)。
        let placeholder = Session::new_blank((1, 1), Default::default(), Default::default(), None, gimp_engine::PixelFormat::RGBA8, gimp_engine::ColorSpace::SRGB, None);
        Self(Arc::new(Inner { docs: Mutex::new(vec![first]), placeholder: Some(placeholder), active: AtomicUsize::new(0), epoch: AtomicU64::new(1) }))
    }

    /// 不開任何文件的集合;`placeholder` 只在沒有文件時充當 `active()`。第一次 `add` 之後它就不再出現。
    pub fn empty(placeholder: Session) -> Self {
        Self(Arc::new(Inner { docs: Mutex::new(Vec::new()), placeholder: Some(placeholder), active: AtomicUsize::new(0), epoch: AtomicU64::new(1) }))
    }

    fn current(&self, docs: &[Session]) -> Session {
        match docs.get(self.0.active.load(Ordering::Relaxed).min(docs.len().saturating_sub(1))) {
            Some(s) => s.clone(),
            None => self.0.placeholder.clone().expect("a workspace without documents has a placeholder"),
        }
    }

    /// 目前的文件(`Session` 只是共享指標,複製很便宜)。
    pub fn active(&self) -> Session {
        self.current(&self.0.docs.lock().unwrap())
    }

    /// 目前的文件與它對應的 `epoch`,在同一次鎖定內取得:渲染執行緒不會拿到舊文件卻記住新的 `epoch`。
    pub fn active_with_epoch(&self) -> (Session, u64) {
        let docs = self.0.docs.lock().unwrap();
        (self.current(&docs), self.0.epoch.load(Ordering::Relaxed))
    }

    /// 所有文件(分頁順序)。
    pub fn sessions(&self) -> Vec<Session> {
        self.0.docs.lock().unwrap().clone()
    }

    pub fn active_index(&self) -> usize {
        self.0.active.load(Ordering::Relaxed)
    }

    pub fn len(&self) -> usize {
        self.0.docs.lock().unwrap().len()
    }

    /// 沒有任何文件(只有 `empty` 建出來、還沒 `add` 的集合會是這樣)。
    pub fn is_empty(&self) -> bool {
        self.0.docs.lock().unwrap().is_empty()
    }

    /// 目前文件換了(切換、新增、關閉)就加一:前端據此重設視口與分塊快取。
    pub fn epoch(&self) -> u64 {
        self.0.epoch.load(Ordering::Relaxed)
    }

    // Hand the resident display budget to the new foreground tab. Never wait on a render on the UI thread.
    fn park(&self, session: Session) {
        let ws = self.clone();
        let _ = std::thread::Builder::new().name("park-display".into()).spawn(move || {
            if !Arc::ptr_eq(&ws.active().0, &session.0) {
                let _ = session.0.engine.park_display_cache(session.0.doc);
            }
        });
    }

    /// 新增分頁並切過去(GIMP:開啟的影像成為目前的分頁)。
    pub fn add(&self, session: Session) {
        let mut docs = self.0.docs.lock().unwrap();
        if !docs.is_empty() {
            let previous = self.current(&docs);
            session.adopt_clone_sources(&previous);
            self.park(previous);
        }
        docs.push(session);
        self.0.active.store(docs.len() - 1, Ordering::Relaxed);
        self.0.epoch.fetch_add(1, Ordering::Relaxed);
    }

    pub fn activate(&self, index: usize) {
        let docs = self.0.docs.lock().unwrap();
        if index < docs.len() && index != self.0.active.load(Ordering::Relaxed) {
            let previous = self.current(&docs);
            docs[index].adopt_clone_sources(&previous);
            self.park(previous);
            self.0.active.store(index, Ordering::Relaxed);
            self.0.epoch.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// 關閉一個分頁;`index` 不存在時回傳 `false`。關掉最後一份後集合是空的(程式照常開著,同 GIMP)。
    /// 關掉目前的分頁後,目前的換成右邊的(沒有就是左邊的)。
    pub fn close(&self, index: usize) -> bool {
        let mut docs = self.0.docs.lock().unwrap();
        if index >= docs.len() {
            return false;
        }
        let current = self.current(&docs);
        let closed = docs.remove(index);
        let active = self.0.active.load(Ordering::Relaxed);
        let next = if index < active { active - 1 } else { active.min(docs.len().saturating_sub(1)) };
        if let Some(session) = docs.get(next) {
            session.adopt_clone_sources(&current);
            session.forget_clone_source(&closed);
        }
        self.0.active.store(next, Ordering::Relaxed);
        self.0.epoch.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// 用 `session` 取代第 `index` 個分頁(File > Revert);`index` 不存在時回傳 `false`。
    pub fn replace(&self, index: usize, session: Session) -> bool {
        let mut docs = self.0.docs.lock().unwrap();
        let Some(slot) = docs.get_mut(index) else { return false };
        session.adopt_clone_sources(slot);
        let old = std::mem::replace(slot, session);
        docs[index].forget_clone_source(&old);
        if index != self.0.active.load(Ordering::Relaxed) {
            self.park(docs[index].clone());
        }
        self.0.epoch.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// 拖曳分頁排序:`from` 移到 `to` 的位置;目前的文件不變。
    pub fn move_tab(&self, from: usize, to: usize) {
        let mut docs = self.0.docs.lock().unwrap();
        if from == to || from >= docs.len() || to >= docs.len() {
            return;
        }
        let active = self.0.active.load(Ordering::Relaxed);
        let session = docs.remove(from);
        docs.insert(to, session);
        let next = if active == from {
            to
        } else {
            // 先扣掉移走的,再加上插進來的。
            let without = if active > from { active - 1 } else { active };
            if without >= to { without + 1 } else { without }
        };
        self.0.active.store(next, Ordering::Relaxed);
    }

    pub fn tabs(&self) -> Vec<Tab> {
        self.0.docs.lock().unwrap().iter().map(|s| s.tab()).collect()
    }
}
