//! Keeping a scan current, cheaply. One recursive native watch on the scanned
//! root (ReadDirectoryChangesW on Windows, FSEvents on macOS): a single
//! handle, never one watch per folder. Linux has no cheap recursive watch, so
//! there only free space stays live and folders can be refreshed by hand.
//!
//! Changes are only collected here. The app debounces them, maps each to the
//! nearest scanned folder, rescans small folders off-lock and marks big ones
//! stale (see `lib.rs`).

use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Folders with more files than this aren't rescanned automatically: they're
/// marked stale and refreshed when the user asks.
pub const AUTO_RESCAN_MAX_FILES: u32 = 5_000;
/// At most this many folders are rescanned per debounce cycle; the rest wait.
pub const MAX_RESCANS_PER_CYCLE: usize = 64;

/// Changed paths waiting for the next cycle.
#[derive(Default)]
pub struct Pending {
    paths: Mutex<HashSet<PathBuf>>,
    /// The OS dropped events (buffer overflow): anything may have changed.
    overflow: AtomicBool,
}

impl Pending {
    pub fn add(&self, paths: impl IntoIterator<Item = PathBuf>) {
        self.paths.lock().extend(paths);
    }
    pub fn add_overflow(&self) {
        self.overflow.store(true, Ordering::Relaxed);
    }
    pub fn len(&self) -> usize {
        self.paths.lock().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0 && !self.overflow.load(Ordering::Relaxed)
    }
    /// Everything collected so far, and whether events were lost.
    pub fn take(&self) -> (Vec<PathBuf>, bool) {
        let paths = std::mem::take(&mut *self.paths.lock())
            .into_iter()
            .collect();
        (paths, self.overflow.swap(false, Ordering::Relaxed))
    }
}

/// Watching stops when this is dropped.
pub struct Watch {
    #[cfg(any(windows, target_os = "macos"))]
    _inner: notify::RecommendedWatcher,
}

/// True where a whole tree can be watched with one cheap native watch.
pub const fn can_watch() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

/// Watch `root` recursively, sending changed paths to `pending`, except those
/// under any of `ignore` (Roomy's own files, which change all the time).
pub fn watch(root: &Path, pending: Arc<Pending>, ignore: Vec<PathBuf>) -> Option<Watch> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        use notify::{RecursiveMode, Watcher};
        let ignored = move |p: &Path| ignore.iter().any(|i| p.starts_with(i));
        let mut w =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
                Ok(ev) => {
                    if ev.need_rescan() {
                        pending.add_overflow();
                    }
                    pending.add(ev.paths.into_iter().filter(|p| !ignored(p)));
                }
                Err(_) => pending.add_overflow(),
            })
            .ok()?;
        w.watch(root, RecursiveMode::Recursive).ok()?;
        Some(Watch { _inner: w })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (root, pending, ignore);
        None
    }
}

/// Of the folders to rescan, drop those inside another one in the list:
/// rescanning the outer folder covers them.
pub fn outermost(mut dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    dirs.sort();
    dirs.dedup();
    let mut out: Vec<PathBuf> = Vec::new();
    for d in dirs {
        if !out.iter().any(|o| d.starts_with(o)) {
            out.push(d);
        }
    }
    out
}

/// Stop flag for the live worker.
pub type Stop = Arc<AtomicBool>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outermost_keeps_only_top_folders() {
        let v = outermost(vec![
            PathBuf::from("/a/b/c"),
            PathBuf::from("/a/b"),
            PathBuf::from("/a/bb"),
            PathBuf::from("/x"),
            PathBuf::from("/a/b"),
        ]);
        assert_eq!(
            v,
            vec![
                PathBuf::from("/a/b"),
                PathBuf::from("/a/bb"),
                PathBuf::from("/x")
            ]
        );
    }

    #[test]
    fn pending_takes_everything_once() {
        let p = Pending::default();
        p.add([
            PathBuf::from("/a"),
            PathBuf::from("/a"),
            PathBuf::from("/b"),
        ]);
        p.add_overflow();
        assert!(!p.is_empty());
        let (paths, overflow) = p.take();
        assert_eq!(paths.len(), 2);
        assert!(overflow);
        assert!(p.is_empty());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn sees_changes_under_the_root_but_not_ignored_ones() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        let ignored = root.join("roomy-data");
        std::fs::create_dir_all(&ignored).unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let pending = Arc::new(Pending::default());
        let _w = watch(&root, pending.clone(), vec![ignored.clone()]).expect("watch");
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::fs::write(root.join("sub").join("new.bin"), [1u8; 10]).unwrap();
        std::fs::write(ignored.join("noise.log"), [1u8; 10]).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut seen = Vec::new();
        while std::time::Instant::now() < deadline {
            seen.extend(pending.take().0);
            if seen.iter().any(|p| p.ends_with("new.bin")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(seen.iter().any(|p| p.ends_with("new.bin")), "{seen:?}");
        assert!(!seen.iter().any(|p| p.starts_with(&ignored)), "{seen:?}");
    }
}
