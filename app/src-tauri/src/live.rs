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
/// New entries tracked one by one per big folder before it's just "changed".
pub const MAX_UNCOUNTED_PER_FOLDER: usize = 2_000;
/// Quiet this long before stale folders are recounted in the background.
pub const IDLE_REFRESH_AFTER: std::time::Duration = std::time::Duration::from_secs(20);
/// Background recounts only for folders up to this many files (one thread).
pub const IDLE_REFRESH_MAX_FILES: u32 = 300_000;

/// Storage attribution (apps, games, caches) walks the whole tree, which
/// takes seconds on a big drive. Background changes reuse the last one for
/// this long; anything the user does rebuilds it at once.
pub const STORAGE_REUSE: std::time::Duration = std::time::Duration::from_secs(120);

/// How often free space is read.
pub const USAGE_POLL: std::time::Duration = std::time::Duration::from_secs(10);
/// Small changes are told to the UI at most this often...
pub const UPDATE_TELL_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
pub const USAGE_TELL_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// ...big ones at once.
pub const TELL_AT_ONCE_BYTES: u64 = 64 * 1024 * 1024;
/// Below this the UI isn't told at all (until it adds up).
pub const TELL_MIN_BYTES: u64 = 1024 * 1024;

/// Should the UI hear about a change of `moved` bytes, `since` the last time
/// it was told? Keeps the web view idle while the disk churns.
pub fn worth_telling(moved: u64, since: std::time::Duration, every: std::time::Duration) -> bool {
    moved >= TELL_AT_ONCE_BYTES || (moved >= TELL_MIN_BYTES && since >= every)
}

/// When a change is worth showing.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Folders up to this many files are simply rescanned when something
    /// new appears in them.
    pub auto_rescan_files: u32,
    /// Anywhere: uncounted bytes over this are a meaningful change...
    pub meaningful_bytes: u64,
    /// ...as are this many bytes when they're also over 5% of the folder.
    pub meaningful_floor: u64,
    /// In the user's own places (Downloads, Documents, Desktop, projects,
    /// installed apps and games), this much is enough to show.
    pub visible_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            auto_rescan_files: AUTO_RESCAN_MAX_FILES,
            meaningful_bytes: 100 * 1024 * 1024,
            meaningful_floor: 10 * 1024 * 1024,
            visible_bytes: 1024 * 1024,
        }
    }
}

impl Limits {
    /// Would `delta` uncounted bytes in a folder of `size` change its
    /// numbers meaningfully?
    pub fn meaningful(&self, delta: u64, size: u64) -> bool {
        delta >= self.meaningful_bytes
            || (delta >= self.meaningful_floor && delta.saturating_mul(20) >= size)
    }

    /// Should a folder with `delta` uncounted bytes be shown as out of date?
    /// System areas never are: they're recounted quietly instead.
    pub fn show(&self, area: Area, delta: u64, size: u64) -> bool {
        match area {
            Area::System => false,
            Area::User => delta >= self.visible_bytes || self.meaningful(delta, size),
            Area::Other => self.meaningful(delta, size),
        }
    }
}

/// Who a folder belongs to, for deciding whether its changes are worth
/// showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    /// The system and apps' own data (Windows, ProgramData, AppData,
    /// Library): changes all the time on its own. Never shown.
    System,
    /// The user's own places: home folders (outside AppData/Library),
    /// installed apps and games. Changes there are things the user did.
    User,
    Other,
}

pub fn area(path: &Path) -> Area {
    let p = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let segs: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
    const SYSTEM: &[&str] = &[
        "windows",
        "programdata",
        "appdata",
        "$recycle.bin",
        "system volume information",
        "recovery",
        "$windows.~bt",
        "$windows.~ws",
        "library",
        "system",
        "private",
    ];
    if segs.iter().any(|s| SYSTEM.contains(s)) {
        return Area::System;
    }
    const USER: &[&str] = &[
        "users",
        "home",
        "program files",
        "program files (x86)",
        "applications",
        "steamapps",
        "epic games",
        "xboxgames",
        "gog games",
    ];
    if segs.iter().any(|s| USER.contains(s)) {
        Area::User
    } else {
        Area::Other
    }
}

/// Places the system rewrites all the time (search index, logs, prefetch,
/// temp, crash reports, update caches, browser/app caches, thumbnails).
/// Files Roomy already counts there are still kept exact, but changes there
/// never trigger rescans and never mark anything stale.
pub fn is_churn(path: &Path) -> bool {
    let p = path.to_string_lossy().replace('\\', "/").to_lowercase();
    const ANYWHERE: &[&str] = &[
        "/programdata/microsoft/search/",
        "/programdata/microsoft/windows/wer/",
        "/programdata/microsoft/windows defender/",
        "/programdata/microsoft/diagnosis/",
        "/windows/logs/",
        "/windows/prefetch/",
        "/windows/temp/",
        "/windows/softwaredistribution/",
        "/windows/system32/logfiles/",
        "/windows/system32/winevt/",
        "/windows/system32/config/",
        "/windows/system32/sru/",
        "/windows/servicestate/",
        "/windows/serviceprofiles/",
        "/windows/appcompat/",
        "/windows/inf/",
        "/appdata/local/temp/",
        "/appdata/local/microsoft/windows/explorer/",
        "/appdata/local/microsoft/windows/inetcache/",
        "/appdata/local/microsoft/windows/webcache/",
        "/appdata/local/microsoft/windows/notifications/",
        "/appdata/local/connecteddevicesplatform/",
        "/appdata/local/d3dscache/",
        "/appdata/local/nvidia/dxcache/",
        "/appdata/local/crashdumps/",
        "/library/caches/",
        "/library/logs/",
        "/private/var/",
        "/.spotlight-v100/",
        "/.fseventsd/",
    ];
    // Cache and log folders inside apps and browsers, wherever they are.
    const SEGMENTS: &[&str] = &[
        "cache",
        "cache2",
        "code cache",
        "gpucache",
        "grshadercache",
        "shadercache",
        "dawncache",
        "cachestorage",
        "logs",
    ];
    ANYWHERE.iter().any(|a| p.contains(a))
        || p.split('/').any(|seg| SEGMENTS.contains(&seg))
        || p.ends_with("/pagefile.sys")
        || p.ends_with("/swapfile.sys")
        || p.ends_with("/hiberfil.sys")
}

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
    fn churn_paths_are_recognised() {
        for p in [
            r"C:\ProgramData\Microsoft\Search\Data\Applications\Windows\x.edb",
            r"C:\Windows\Logs\CBS\CBS.log",
            r"C:\Windows\Prefetch\APP.pf",
            r"C:\Users\me\AppData\Local\Temp\a.tmp",
            r"C:\Users\me\AppData\Local\Google\Chrome\User Data\Default\Cache\Cache_Data\f_1",
            r"C:\Users\me\AppData\Roaming\Code\logs\x.log",
            "/Users/me/Library/Caches/com.apple.x/db",
        ] {
            assert!(is_churn(Path::new(p)), "{p}");
        }
        for p in [
            r"C:\Users\me\Downloads\movie.mkv",
            r"C:\Users\me\Documents\cache-notes.txt",
            r"C:\Games\Steam\steamapps\common\Game\data.pak",
        ] {
            assert!(!is_churn(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn areas_and_what_is_worth_showing() {
        use Area::*;
        for (p, a) in [
            (r"C:\ProgramData\NVIDIA Corporation\Downloader", System),
            (r"C:\Windows\System32", System),
            (r"C:\Users\me\AppData\Roaming\Discord", System),
            (r"C:\Users\me\Downloads", User),
            (r"C:\Users\me\Documents\code\app", User),
            (r"C:\Program Files\Some App", User),
            (r"D:\SteamLibrary\steamapps\common\Game", User),
            ("/Users/me/Library/Application Support/x", System),
            ("/Users/me/Desktop", User),
            (r"D:\Data", Other),
        ] {
            assert_eq!(area(Path::new(p)), a, "{p}");
        }
        let l = Limits::default();
        const MB: u64 = 1 << 20;
        const GB: u64 = 1 << 30;
        // System: never, however big.
        assert!(!l.show(System, 50 * GB, 100 * GB));
        // User: from 1 MB.
        assert!(!l.show(User, 500 << 10, 10 * GB));
        assert!(l.show(User, 2 * MB, 10 * GB));
        // Elsewhere: over 100 MB, or over 5% (and 10 MB).
        assert!(!l.show(Other, 50 * MB, 10 * GB));
        assert!(l.show(Other, 150 * MB, 10 * GB));
        assert!(l.show(Other, 20 * MB, 300 * MB));
        assert!(!l.show(Other, 5 * MB, 20 * MB));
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
