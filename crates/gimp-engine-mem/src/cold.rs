//! Disposable, compressed display tiles for inactive tabs. Source pixels stay in the document.
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex, OnceLock, atomic::{AtomicU64, Ordering}};

use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use gimp_engine::render::DisplayTileKey;

use crate::composite::CachedTile;

#[derive(Clone, Default)]
pub struct ColdTiles(Arc<OnceLock<Archive>>);

struct Archive {
    file: Mutex<File>,
    index: HashMap<DisplayTileKey, Entry>,
}

struct Entry {
    offset: u64,
    len: u64,
    width: u32,
    height: u32,
    version: u64,
}

fn scratch() -> std::io::Result<File> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!("gimp-rust-{}-{}.tiles", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let path = std::env::temp_dir().join(name);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0).custom_flags(0x04000000); // FILE_FLAG_DELETE_ON_CLOSE
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path)?;
    #[cfg(not(windows))]
    std::fs::remove_file(path)?;
    Ok(file)
}

impl ColdTiles {
    pub fn park(tiles: HashMap<DisplayTileKey, CachedTile>) -> Self {
        let cache = Self::default();
        let target = Arc::downgrade(&cache.0);
        // Bound outstanding work across rapid tab switches. A miss simply recomposes.
        static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if tiles.is_empty() || BUSY.swap(true, Ordering::Relaxed) {
            return cache;
        }
        let mut recent: Vec<_> = tiles.into_iter().collect();
        recent.sort_unstable_by_key(|(_, tile)| std::cmp::Reverse(tile.used));
        recent.truncate(128);
        let task = std::thread::Builder::new().name("cold-tiles".into()).spawn(move || {
            if let Ok(archive) = Archive::write(recent, || target.strong_count() == 0)
                && let Some(dest) = target.upgrade()
            {
                let _ = dest.set(archive);
            }
            BUSY.store(false, Ordering::Relaxed);
        });
        if task.is_err() {
            BUSY.store(false, Ordering::Relaxed);
        }
        cache
    }

    pub fn load(&self, key: DisplayTileKey) -> Option<CachedTile> {
        let archive = self.0.get()?;
        let entry = archive.index.get(&key)?;
        let mut file = archive.file.lock().ok()?;
        file.seek(SeekFrom::Start(entry.offset)).ok()?;
        let mut decoder = ZlibDecoder::new((&mut *file).take(entry.len));
        let mut data = vec![0; (entry.width * entry.height * 4) as usize];
        decoder.read_exact(&mut data).ok()?;
        if decoder.read(&mut [0]).ok()? != 0 {
            return None;
        }
        Some(CachedTile { version: entry.version, width: entry.width, height: entry.height, data: data.into(), used: 0 })
    }
}

impl Archive {
    fn write(tiles: Vec<(DisplayTileKey, CachedTile)>, cancelled: impl Fn() -> bool) -> std::io::Result<Self> {
        let mut file = scratch()?;
        let mut index = HashMap::new();
        for (key, tile) in tiles {
            if cancelled() {
                break;
            }
            let offset = file.stream_position()?;
            let mut encoder = ZlibEncoder::new(&mut file, Compression::fast());
            encoder.write_all(&tile.data)?;
            encoder.finish()?;
            let len = file.stream_position()? - offset;
            index.insert(key, Entry { offset, len, width: tile.width, height: tile.height, version: tile.version });
        }
        Ok(Self { file: Mutex::new(file), index })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_tiles_restore_on_demand_and_truncation_is_a_miss() {
        let key = DisplayTileKey { tx: 1, ty: 0, level: 0 };
        let tile = CachedTile { version: 13, width: 256, height: 256, data: vec![23; 256 * 256 * 4].into(), used: 0 };
        let cache = ColdTiles::default();
        let archive = Archive::write(vec![(key, tile.clone())], || false).unwrap();
        assert!(archive.index[&key].len < tile.data.len() as u64);
        assert!(cache.0.set(archive).is_ok());
        let restored = cache.load(key).unwrap();
        assert_eq!(restored.version, tile.version);
        assert_eq!(restored.data, tile.data);
        cache.0.get().unwrap().file.lock().unwrap().set_len(0).unwrap();
        assert!(cache.load(key).is_none());
    }
}
