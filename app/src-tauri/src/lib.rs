//! Roomy: Tauri commands and app state.

pub mod catalog;
pub mod clean;
pub mod cli;
pub mod delete;
pub mod dupes;
pub mod icons;
pub mod live;
pub mod safety;
pub mod scan;
pub mod snap;
pub mod storage;
pub mod suggest;
pub mod system;
pub mod tree;
pub mod views;

use delete::Mode;
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tree::*;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GapPart {
    pub label: String,
    pub bytes: Option<u64>,
    pub explain: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub root_path: String,
    pub is_volume: bool,
    pub volume_total: Option<u64>,
    pub volume_free: Option<u64>,
    pub used: Option<u64>,
    /// Bytes attributed to real files (excludes the gap).
    pub scanned_bytes: u64,
    pub scanned_logical: u64,
    pub files: u64,
    pub dirs: u64,
    pub denied_dirs: u64,
    pub denied_samples: Vec<String>,
    /// used - scanned. Negative when compression/dedup make files look bigger.
    pub gap: i64,
    pub gap_parts: Vec<GapPart>,
    pub hardlink_bytes: u64,
    pub links_skipped: u64,
    pub elapsed_ms: u64,
    pub elevated: bool,
    pub generation: u64,
    /// When the numbers were last brought up to date (epoch ms).
    pub last_updated: u64,
    /// Changes on disk are being followed (false: only free space is live).
    pub watching: bool,
    /// Folders with changes that haven't been rescanned yet.
    pub stale_count: usize,
}

struct ScanData {
    tree: Tree,
    summary: Summary,
    catalog: Arc<catalog::Catalog>,
    /// Storage attribution, cached for the tree generation it was built from.
    storage: Option<Arc<storage::Storage>>,
    /// When `storage` was built. Background (live) changes may reuse it for a
    /// while instead of re-attributing millions of nodes every few seconds.
    storage_at: Option<std::time::Instant>,
    /// Tree generation after the last change the user made (delete, clean,
    /// refresh). Attribution older than this is never reused.
    user_generation: u64,
    /// NTFS master file table size, when Windows reports it.
    mft: Option<u64>,
    /// New things found inside big folders that aren't counted yet:
    /// folder -> (entry -> bytes). Shown as stale once they add up.
    pending: HashMap<PathBuf, HashMap<PathBuf, u64>>,
    /// Folders with too many uncounted changes to track one by one.
    overfull: std::collections::HashSet<PathBuf>,
    live_limits: live::Limits,
    /// Rescans add nodes (replaced ones are only marked deleted, since the UI
    /// holds node ids), so automatic rescans stop once the tree reaches this
    /// size; later changes are marked stale instead. Bounds memory.
    node_budget: usize,
}

struct AppState {
    data: RwLock<Option<ScanData>>,
    scanning: AtomicBool,
    cancel: Mutex<Arc<AtomicBool>>,
    suggestions: Mutex<Vec<suggest::Suggestion>>,
    dupes_cancel: Mutex<Arc<AtomicBool>>,
    live: Mutex<Option<LiveRun>>,
    cleaning: AtomicBool,
    clean: Mutex<Option<Arc<Mutex<clean::CleanRecord>>>>,
    clean_cancel: Mutex<Arc<AtomicBool>>,
    guard: safety::Guard,
    pool: Arc<rayon::ThreadPool>,
}

type St<'a> = State<'a, AppState>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanProgress {
    files: u64,
    dirs: u64,
    bytes: u64,
    denied: u64,
    current: String,
    elapsed_ms: u64,
    /// Expected total (used space) for whole-drive scans.
    target: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanDone {
    ok: bool,
    cancelled: bool,
    error: Option<String>,
    summary: Option<Summary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    elevated: bool,
    platform: &'static str,
    version: &'static str,
    home: Option<String>,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        elevated: system::is_elevated(),
        platform: if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        },
        version: env!("CARGO_PKG_VERSION"),
        home: dirs::home_dir().map(|p| p.to_string_lossy().into_owned()),
    }
}

#[tauri::command]
async fn list_volumes() -> Vec<system::Volume> {
    tauri::async_runtime::spawn_blocking(system::list_volumes)
        .await
        .unwrap_or_default()
}

#[tauri::command]
fn relaunch_elevated(app: AppHandle) -> Result<(), String> {
    system::relaunch_elevated()?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
fn open_storage_settings() -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg("ms-settings:storagesense")
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        Err("Only available on Windows.".into())
    }
}

pub const GAP_MFT: &str = "NTFS file table ($MFT)";
pub const GAP_BIN: &str = "Recycle Bin (not listable)";
pub const GAP_REST: &str = "Restore points, reserved & unreadable";

/// The pseudo folder that holds used space no folder listing shows. It's
/// created for every drive scan (even when empty) so later changes can
/// re-balance it against the drive's real used space.
fn gap_dir(has_mft: bool) -> RawDir {
    let mut dir = RawDir::new("System & unreadable space".into(), 0);
    dir.kind = KIND_GAP;
    let mut names = Vec::new();
    if has_mft {
        names.push(GAP_MFT);
    }
    if cfg!(windows) {
        names.push(GAP_BIN);
    }
    names.push(GAP_REST);
    for name in names {
        dir.files.push(RawEntry {
            name: name.into(),
            kind: KIND_GAP_PART,
            ..Default::default()
        });
    }
    dir.finish();
    dir.total_files = 0;
    dir
}

/// Split the gap into its parts: the MFT and the unlistable part of the
/// Recycle Bin when known, the rest unexplained.
pub fn split_gap(gap: u64, mft: Option<u64>, bin_unlisted: u64) -> (u64, u64, u64) {
    let mft = mft.unwrap_or(0).min(gap);
    let bin = bin_unlisted.min(gap - mft);
    (mft, bin, gap - mft - bin)
}

fn gap_explain(name: &str, denied: u64, elevated: bool) -> String {
    match name {
        GAP_MFT => "The index of every file on the drive. It grows with the number of files and Windows manages it.".into(),
        GAP_BIN => "Files in the Recycle Bin that Windows doesn't let Roomy list one by one. Empty the bin to free this.".into(),
        _ if cfg!(windows) => {
            let mut s = String::from(
                "Space Windows reports as used that no folder listing shows: System Restore points and shadow copies (in System Volume Information), file system metadata and reserved storage for updates",
            );
            if denied > 0 && !elevated {
                s.push_str(&format!(", plus {denied} folders Roomy wasn't allowed to open"));
            }
            s.push_str(". Run Roomy as administrator to look inside more of it.");
            s
        }
        _ => format!(
            "Space the system reports as used that Roomy couldn't attribute to a file: snapshots, file system metadata, purgeable space{}.",
            if denied > 0 {
                format!(" and {denied} folders Roomy wasn't allowed to open")
            } else {
                String::new()
            }
        ),
    }
}

/// Re-read the drive's used space and re-balance the gap node so the tree
/// total always equals what the OS reports as used. Call after any change.
fn reconcile_gap(d: &mut ScanData) {
    if !d.summary.is_volume {
        return;
    }
    let root = PathBuf::from(&d.summary.root_path);
    let Some(u) = system::disk_usage(&root) else {
        return;
    };
    let used = u.total.saturating_sub(u.free);
    let Some(gap_node) = d
        .tree
        .children(0)
        .find(|&c| d.tree.nodes[c as usize].kind == KIND_GAP)
    else {
        return;
    };
    let scanned = d.tree.nodes[0]
        .size
        .saturating_sub(d.tree.nodes[gap_node as usize].size);
    let gap = used as i64 - scanned as i64;
    // Recycle Bin bytes Windows reports but the scan couldn't list.
    let bin_listed = d
        .tree
        .children(0)
        .find(|&c| d.tree.name(c).eq_ignore_ascii_case("$Recycle.Bin"))
        .map(|c| d.tree.nodes[c as usize].size)
        .unwrap_or(0);
    let bin_total = system::recycle_bin_size_on(&root)
        .map(|(b, _)| b)
        .unwrap_or(0);
    let (mft, bin, rest) = split_gap(
        gap.max(0) as u64,
        d.mft,
        bin_total.saturating_sub(bin_listed),
    );
    let parts: Vec<u32> = d.tree.children(gap_node).collect();
    let mut gap_parts = Vec::new();
    for p in parts {
        let name = d.tree.name(p).to_string();
        let bytes = match name.as_str() {
            GAP_MFT => mft,
            GAP_BIN => bin,
            _ => rest,
        };
        d.tree.set_leaf_size(p, bytes, bytes);
        if bytes > 0 {
            gap_parts.push(GapPart {
                explain: gap_explain(&name, d.summary.denied_dirs, d.summary.elevated),
                label: name,
                bytes: Some(bytes),
            });
        }
    }
    d.summary.used = Some(used);
    d.summary.volume_free = Some(u.free);
    d.summary.volume_total = Some(u.total);
    d.summary.gap = gap;
    d.summary.gap_parts = gap_parts;
}

#[tauri::command]
fn start_scan(app: AppHandle, state: St, path: String) -> Result<(), String> {
    let raw = path.trim();
    let raw = if cfg!(windows) {
        raw.replace('/', "\\")
    } else {
        raw.to_string()
    };
    let root = PathBuf::from(raw);
    let md = std::fs::metadata(&root).map_err(|e| format!("Can't open {}: {e}", root.display()))?;
    if !md.is_dir() {
        return Err("Pick a folder or a drive to scan.".into());
    }
    if state.scanning.swap(true, Ordering::SeqCst) {
        return Err("A scan is already running.".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *state.cancel.lock() = cancel.clone();
    *state.suggestions.lock() = Vec::new();
    *state.live.lock() = None;
    let pool = state.pool.clone();
    let app2 = app.clone();
    std::thread::Builder::new()
        .name("roomy-scan".into())
        .stack_size(64 * 1024 * 1024)
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_scan(&app2, &pool, root, cancel.clone())
            }));
            let st = app2.state::<AppState>();
            let done = match result {
                Ok(Some(data)) => {
                    let (live_root, is_volume) = (
                        PathBuf::from(&data.summary.root_path),
                        data.summary.is_volume,
                    );
                    *st.data.write() = Some(data);
                    start_live(&app2, &live_root, is_volume);
                    let summary = st
                        .data
                        .read()
                        .as_ref()
                        .map(|d| d.summary.clone())
                        .unwrap_or_default();
                    ScanDone {
                        ok: true,
                        cancelled: false,
                        error: None,
                        summary: Some(summary),
                    }
                }
                Ok(None) => ScanDone {
                    ok: false,
                    cancelled: true,
                    error: None,
                    summary: None,
                },
                Err(_) => ScanDone {
                    ok: false,
                    cancelled: false,
                    error: Some("The scan stopped unexpectedly. Please try again.".into()),
                    summary: None,
                },
            };
            st.scanning.store(false, Ordering::SeqCst);
            let _ = app2.emit("scan-done", done);
        })
        .map_err(|e| {
            state.scanning.store(false, Ordering::SeqCst);
            e.to_string()
        })?;
    Ok(())
}

fn run_scan(
    app: &AppHandle,
    pool: &rayon::ThreadPool,
    root: PathBuf,
    cancel: Arc<AtomicBool>,
) -> Option<ScanData> {
    let progress = Arc::new(scan::Progress::default());
    let started = Instant::now();
    let used = if system::is_volume_root(&root) {
        system::disk_usage(&root).map(|u| u.total.saturating_sub(u.free))
    } else {
        None
    };
    // Stream progress to the UI while the pool works.
    let finished = Arc::new(AtomicBool::new(false));
    let emitter = {
        let app = app.clone();
        let progress = progress.clone();
        let finished = finished.clone();
        std::thread::spawn(move || {
            while !finished.load(Ordering::Relaxed) {
                let p = ScanProgress {
                    files: progress.files.load(Ordering::Relaxed),
                    dirs: progress.dirs.load(Ordering::Relaxed),
                    bytes: progress.bytes.load(Ordering::Relaxed),
                    denied: progress.denied.load(Ordering::Relaxed),
                    current: progress.current.lock().clone(),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    target: used,
                };
                let _ = app.emit("scan-progress", p);
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    let data = scan_core(pool, root, cancel, progress);
    finished.store(true, Ordering::Relaxed);
    let _ = emitter.join();
    data
}

/// Scan `root` into a tree with its summary (no UI): used by the app and the CLI.
fn scan_core(
    pool: &rayon::ThreadPool,
    root: PathBuf,
    cancel: Arc<AtomicBool>,
    progress: Arc<scan::Progress>,
) -> Option<ScanData> {
    let elevated = system::is_elevated();
    if elevated {
        system::enable_backup_privilege();
    }
    let is_volume = system::is_volume_root(&root);
    let usage = if is_volume {
        system::disk_usage(&root)
    } else {
        None
    };
    let used = usage.map(|u| u.total.saturating_sub(u.free));
    let ctx = scan::ScanCtx::new(&root, cancel.clone(), progress.clone());
    let started = Instant::now();
    let mut raw = pool.install(|| scan::scan_dir(&ctx, &root));
    if cancel.load(Ordering::Relaxed) {
        return None;
    }

    let root_name = root.to_string_lossy().into_owned();
    let scanned = raw.total_size;
    let scanned_logical = raw.total_logical;
    let files = raw.total_files;
    let denied = progress.denied.load(Ordering::Relaxed);
    let mft = if is_volume {
        system::ntfs_mft_bytes(&root)
    } else {
        None
    };
    if is_volume {
        raw.dirs.push(gap_dir(mft.is_some()));
        raw.finish();
    }
    let dup_keys = std::mem::take(&mut *ctx.dup_keys.lock());
    let tree = Tree::from_raw_with_links(raw, root_name.clone(), dup_keys);
    let denied_paths = ctx.denied_paths.lock().clone();
    let summary = Summary {
        root_path: root_name,
        is_volume,
        volume_total: usage.map(|u| u.total),
        volume_free: usage.map(|u| u.free),
        used,
        scanned_bytes: scanned,
        scanned_logical,
        files,
        dirs: progress.dirs.load(Ordering::Relaxed),
        denied_dirs: denied,
        denied_samples: denied_paths.into_iter().take(50).collect(),
        gap: 0,
        gap_parts: Vec::new(),
        hardlink_bytes: ctx.hardlink_bytes.load(Ordering::Relaxed),
        links_skipped: ctx.links_skipped.load(Ordering::Relaxed),
        elapsed_ms: started.elapsed().as_millis() as u64,
        elevated,
        generation: tree.generation,
        last_updated: clean::now_ms(),
        watching: live::can_watch(),
        stale_count: 0,
    };
    // What's installed (registry, launchers). Cheap: no disk walk.
    let catalog = Arc::new(catalog::load());
    let mut data = ScanData {
        tree,
        summary,
        catalog,
        storage: None,
        storage_at: None,
        user_generation: 0,
        mft,
        pending: HashMap::new(),
        overfull: Default::default(),
        live_limits: live::Limits::default(),
        node_budget: 0,
    };
    data.node_budget = data.tree.nodes.len() * 2 + 100_000;
    reconcile_gap(&mut data);
    data.summary.generation = data.tree.generation;
    Some(data)
}

#[tauri::command]
fn cancel_scan(state: St) {
    state.cancel.lock().store(true, Ordering::SeqCst);
}

#[tauri::command]
fn close_scan(state: St) {
    *state.live.lock() = None;
    *state.data.write() = None;
    *state.suggestions.lock() = Vec::new();
}

fn with_data<T>(state: &St, f: impl FnOnce(&ScanData) -> Result<T, String>) -> Result<T, String> {
    let g = state.data.read();
    let d = g.as_ref().ok_or("No scan yet.")?;
    f(d)
}

fn live(tree: &Tree, id: u32) -> Result<(), String> {
    tree.get(id)
        .map(|_| ())
        .ok_or_else(|| "That item is no longer there.".into())
}

#[tauri::command]
fn get_summary(state: St) -> Option<Summary> {
    state.data.read().as_ref().map(|d| d.summary.clone())
}

#[tauri::command]
fn get_children(state: St, id: u32, limit: Option<usize>) -> Result<views::Children, String> {
    with_data(&state, |d| {
        live(&d.tree, id)?;
        let mut c = views::children(&d.tree, id, limit.unwrap_or(5000));
        if !d.pending.is_empty() || !d.overfull.is_empty() {
            let marks = stale_marks(d);
            c.parent.stale = marks.contains(&c.parent.id);
            for n in &mut c.items {
                n.stale = marks.contains(&n.id);
            }
        }
        Ok(c)
    })
}

#[tauri::command]
fn get_treemap(state: St, id: u32, depth: Option<u32>) -> Result<views::TreemapNode, String> {
    with_data(&state, |d| {
        live(&d.tree, id)?;
        Ok(views::treemap(
            &d.tree,
            id,
            depth.unwrap_or(3).min(5),
            0.0004,
        ))
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NodeDetails {
    node: views::NodeInfo,
    path: String,
    crumbs: Vec<views::Crumb>,
    pseudo: bool,
    blocked: Option<String>,
}

#[tauri::command]
fn get_node(state: St, id: u32) -> Result<NodeDetails, String> {
    with_data(&state, |d| {
        live(&d.tree, id)?;
        let pseudo = d.tree.is_pseudo(id);
        let path = d.tree.path(id);
        let blocked = if pseudo {
            Some(
                "This is space Windows reserves or Roomy couldn't read, not a file you can delete."
                    .into(),
            )
        } else if id == 0 {
            Some("This is the folder you scanned. Delete items inside it instead.".into())
        } else {
            state.guard.check(&path).err()
        };
        let mut node = views::info(&d.tree, id);
        node.stale =
            (!d.pending.is_empty() || !d.overfull.is_empty()) && stale_marks(d).contains(&id);
        Ok(NodeDetails {
            node,
            path: if pseudo {
                String::new()
            } else {
                path.to_string_lossy().into_owned()
            },
            crumbs: views::crumbs(&d.tree, id),
            pseudo,
            blocked,
        })
    })
}

#[tauri::command]
fn largest_files(state: St, limit: Option<usize>) -> Result<Vec<views::LargeFile>, String> {
    with_data(&state, |d| {
        Ok(views::largest_files(
            &d.tree,
            limit.unwrap_or(1000).min(20_000),
        ))
    })
}

#[tauri::command]
fn file_types(state: St) -> Result<Vec<views::TypeStat>, String> {
    with_data(&state, |d| Ok(views::file_types(&d.tree)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ItemResult {
    id: u32,
    name: String,
    ok: bool,
    error: Option<String>,
    bytes: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeleteReport {
    mode: Mode,
    results: Vec<ItemResult>,
    /// Bytes that left the scanned files: freed (permanent) or moved to the
    /// Recycle Bin/Trash. Hard-link aware.
    bytes: u64,
    /// Bytes of removed names whose data is still used by another hard link.
    shared: u64,
    summary: Option<Summary>,
}

/// Bytes in the scan that belong to real files (the gap excluded).
fn scanned_total(d: &ScanData) -> u64 {
    let gap: u64 = d
        .tree
        .children(0)
        .filter(|&c| d.tree.nodes[c as usize].kind == KIND_GAP)
        .map(|c| d.tree.nodes[c as usize].size)
        .sum();
    d.tree.nodes[0].size.saturating_sub(gap)
}

/// Bring the tree in line with the disk for each changed item and return,
/// per item, the bytes that really left the scanned files. Hard links are
/// accounted for: removing one name of a file whose data is still reachable
/// through another name frees nothing.
fn settle(d: &mut ScanData, items: &[(u32, PathBuf)]) -> Vec<u64> {
    let freed = items
        .iter()
        .map(|(id, p)| {
            let before = scanned_total(d);
            sync_path(d, *id, p);
            before.saturating_sub(scanned_total(d))
        })
        .collect();
    d.user_generation = d.tree.generation;
    freed
}

fn refresh_summary(d: &mut ScanData) {
    // Things moved to (or emptied from) the Recycle Bin change what's listable there.
    let bin = d
        .tree
        .children(0)
        .find(|&c| d.tree.name(c).eq_ignore_ascii_case("$Recycle.Bin"));
    if let Some(bin) = bin {
        let p = d.tree.path(bin);
        sync_path(d, bin, &p);
    }
    reconcile_gap(d);
    let gap_now: u64 = d
        .tree
        .children(0)
        .filter(|&c| d.tree.nodes[c as usize].kind == KIND_GAP)
        .map(|c| d.tree.nodes[c as usize].size)
        .sum();
    d.summary.scanned_bytes = d.tree.nodes[0].size.saturating_sub(gap_now);
    d.summary.scanned_logical = d.tree.nodes[0].logical.saturating_sub(gap_now);
    d.summary.files = d.tree.nodes[0].files as u64;
    d.summary.generation = d.tree.generation;
}

/// After files under `path` changed on disk, bring the tree in line without
/// a full rescan: drop the node if it's gone, otherwise rescan just it.
fn sync_path(d: &mut ScanData, id: u32, path: &Path) {
    // Never rescan a whole drive root (or a pseudo node) from here: that would
    // drop the drive-level accounting. A scanned folder's root is fine.
    if (id == 0 && d.summary.is_volume) || d.tree.get(id).is_none() || d.tree.is_pseudo(id) {
        return;
    }
    match std::fs::symlink_metadata(path) {
        Err(_) => d.tree.remove(id),
        Ok(md) if md.is_dir() && d.tree.nodes[id as usize].kind == KIND_DIR => {
            let name = d.tree.name(id).to_string();
            let (raw, dups) = scan::rescan_dir(path, name, Arc::new(AtomicBool::new(false)));
            d.tree.replace_subtree_with_links(id, raw, dups);
        }
        Ok(_) => {}
    }
}

#[tauri::command]
async fn delete_nodes(app: AppHandle, ids: Vec<u32>, mode: Mode) -> Result<DeleteReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        // Resolve targets under a read lock; never trust paths from the UI.
        let targets: Vec<(u32, String, PathBuf, u64, Option<String>)> = {
            let g = state.data.read();
            let d = g.as_ref().ok_or("No scan yet.")?;
            ids.iter()
                .filter_map(|&id| d.tree.get(id).map(|_| id))
                .map(|id| {
                    let path = d.tree.path(id);
                    let blocked = if id == 0 {
                        Some("Roomy won't delete the folder you scanned.".to_string())
                    } else if d.tree.nodes[id as usize].flags & FLAG_MOUNT != 0 {
                        Some(
                            "Another drive is mounted here. Roomy never removes a mounted drive."
                                .to_string(),
                        )
                    } else if d.tree.is_pseudo(id) {
                        Some("That's reserved system space, not a file.".to_string())
                    } else {
                        None
                    };
                    (
                        id,
                        d.tree.name(id).to_string(),
                        path,
                        d.tree.nodes[id as usize].size,
                        blocked,
                    )
                })
                .collect()
        };
        let mut results = Vec::new();
        for (id, name, path, size, blocked) in &targets {
            let r = match blocked {
                Some(b) => Err(b.clone()),
                None => delete::delete_path(&state.guard, path, mode),
            };
            results.push((*id, name.clone(), path.clone(), *size, r));
        }
        let mut g = state.data.write();
        let d = g.as_mut().ok_or("No scan yet.")?;
        let mut out = Vec::new();
        let mut total = 0u64;
        let mut shared = 0u64;
        let freed = settle(
            d,
            &results
                .iter()
                .map(|(id, _, p, _, _)| (*id, p.clone()))
                .collect::<Vec<_>>(),
        );
        for ((id, name, _path, _listed, r), moved) in results.into_iter().zip(freed) {
            // Permanent: what the remover really gave back (files with no other
            // hard link at the moment they were removed). Trash: what left the
            // scanned files and went to the bin.
            let bytes = match (&r, mode) {
                (Ok(st), Mode::Permanent) => {
                    shared += st.shared_bytes;
                    st.freed_bytes
                }
                _ => moved,
            };
            total += bytes;
            match r {
                Ok(stats) => out.push(ItemResult {
                    id,
                    name,
                    ok: stats.failed == 0,
                    error: stats.first_error.map(|e| {
                        if stats.failed > 1 {
                            format!("{e} ({} items couldn't be removed.)", stats.failed)
                        } else {
                            e
                        }
                    }),
                    bytes,
                }),
                Err(e) => out.push(ItemResult {
                    id,
                    name,
                    ok: false,
                    error: Some(e),
                    bytes,
                }),
            }
        }
        refresh_summary(d);
        Ok(DeleteReport {
            mode,
            results: out,
            bytes: total,
            shared,
            summary: Some(d.summary.clone()),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_suggestions(app: AppHandle) -> Result<Vec<suggest::Suggestion>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let elevated = system::is_elevated();
        let mut list = state.pool.install(|| suggest::compute(elevated));
        if let Some(d) = state.data.write().as_mut() {
            let s = storage_for(d);
            if let Some(p) = suggest::project_junk_from(&s.entities, &d.tree) {
                list.push(p);
            }
        }
        *state.suggestions.lock() = list.clone();
        Ok(list)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The last event of a clean: the finished run and the refreshed scan.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct CleanDone {
    r#type: &'static str,
    run_id: String,
    record: clean::CleanRecord,
    summary: Option<Summary>,
}

/// Start cleaning the selected suggestion items in the background. Progress
/// arrives as `clean-event`s; the returned run lists every item up front.
#[tauri::command]
fn start_clean(
    app: AppHandle,
    state: St,
    selections: Vec<clean::Selection>,
) -> Result<clean::CleanRecord, String> {
    let items = clean::plan(&state.suggestions.lock(), &selections);
    if items.is_empty() {
        return Err("Nothing to clean: pick something Roomy suggested first.".into());
    }
    if state.cleaning.swap(true, Ordering::SeqCst) {
        return Err("A clean is already running.".into());
    }
    let rec = Arc::new(Mutex::new(clean::CleanRecord::new(
        clean::Source::App,
        items,
    )));
    let cancel = Arc::new(AtomicBool::new(false));
    *state.clean_cancel.lock() = cancel.clone();
    *state.clean.lock() = Some(rec.clone());
    let snapshot = rec.lock().clone();
    let app2 = app.clone();
    std::thread::Builder::new()
        .name("roomy-clean".into())
        .spawn(move || {
            let st = app2.state::<AppState>();
            let emit_app = app2.clone();
            let touched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                clean::run(&rec, &st.guard, &clean::SystemBin, &cancel, &|e| {
                    let _ = emit_app.emit("clean-event", e);
                })
            }))
            .unwrap_or_default();
            {
                let mut r = rec.lock();
                if r.finished_at.is_none() {
                    r.finished_at = Some(clean::now_ms());
                }
            }
            // Bring the scanned tree in line for everything touched.
            let summary = {
                let mut g = st.data.write();
                g.as_mut().map(|d| {
                    let items: Vec<(u32, PathBuf)> = touched
                        .iter()
                        .filter_map(|p| views::find_by_path(&d.tree, p).map(|id| (id, p.clone())))
                        .collect();
                    settle(d, &items);
                    refresh_summary(d);
                    d.summary.clone()
                })
            };
            let record = rec.lock().clone();
            // Never write into the user's folders while elevated (they could be
            // redirected); the run is still shown, just not kept.
            if !system::is_elevated() {
                let _ = clean::save(&record);
            }
            st.cleaning.store(false, Ordering::SeqCst);
            let _ = app2.emit(
                "clean-event",
                CleanDone {
                    r#type: "done",
                    run_id: record.id.clone(),
                    record,
                    summary,
                },
            );
        })
        .map_err(|e| {
            state.cleaning.store(false, Ordering::SeqCst);
            e.to_string()
        })?;
    Ok(snapshot)
}

/// Stop the running clean after the current item (or the current top-level
/// entry of a folder being emptied).
#[tauri::command]
fn cancel_clean(state: St) {
    state.clean_cancel.lock().store(true, Ordering::SeqCst);
    // Shown at once ("Stopping…"), also to a view restored from clean_status.
    if state.cleaning.load(Ordering::SeqCst) {
        if let Some(r) = state.clean.lock().as_ref() {
            r.lock().cancelled = true;
        }
    }
}

/// The running clean, or the last one of this session.
#[tauri::command]
fn clean_status(state: St) -> Option<clean::CleanRecord> {
    state.clean.lock().as_ref().map(|r| r.lock().clone())
}

#[tauri::command]
async fn clean_history(limit: Option<usize>) -> Vec<clean::HistoryEntry> {
    tauri::async_runtime::spawn_blocking(move || clean::list(limit.unwrap_or(100)))
        .await
        .unwrap_or_default()
}

#[tauri::command]
async fn clean_history_entry(id: String) -> Result<clean::CleanRecord, String> {
    tauri::async_runtime::spawn_blocking(move || clean::load(&id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_history_folder(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = clean::history_dir();
    if !system::is_elevated() {
        let _ = std::fs::create_dir_all(&dir);
    }
    if !dir.is_dir() {
        return Err("No clean history yet.".into());
    }
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Where roomy-cli is and whether a new terminal finds it.
#[tauri::command]
fn cli_status() -> cli::CliStatus {
    cli::status()
}

/// Write ~/.agents/skills/roomy/SKILL.md (same text as `roomy-cli skill install`).
#[tauri::command]
fn install_skill() -> Result<String, String> {
    // Never write into the user's folders while elevated (see history).
    if system::is_elevated() {
        return Err("Roomy is running as administrator; install the skill from a normal Roomy or with `roomy-cli skill install`.".into());
    }
    cli::install_skill(None).map(|p| p.to_string_lossy().into_owned())
}

/// The agent prompt (also used for the skill and the site): one source.
#[tauri::command]
fn agent_prompt() -> &'static str {
    clean::AGENT_PROMPT
}

// ------------------------------------------------------------ live updates

struct LiveRun {
    stop: live::Stop,
    pending: Arc<live::Pending>,
    _watch: Option<live::Watch>,
}

impl Drop for LiveRun {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StalePath {
    id: u32,
    path: String,
    /// Bytes not yet counted (new files and folders found inside).
    delta: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveStatus {
    watching: bool,
    last_updated: u64,
    stale: Vec<StalePath>,
    pending: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum LiveEvent {
    #[serde(rename_all = "camelCase")]
    Usage { total: u64, free: u64, at: u64 },
    #[serde(rename_all = "camelCase")]
    Updated {
        summary: Box<Summary>,
        paths: Vec<String>,
        at: u64,
    },
    #[serde(rename_all = "camelCase")]
    Stale { status: LiveStatus },
    /// A folder refresh in progress (files and bytes counted so far).
    #[serde(rename_all = "camelCase")]
    Refresh {
        id: u32,
        files: u64,
        bytes: u64,
        done: bool,
    },
}

/// Totals after the tree changed, without touching the disk again.
fn refresh_totals(d: &mut ScanData) {
    reconcile_gap(d);
    let gap_now: u64 = d
        .tree
        .children(0)
        .filter(|&c| d.tree.nodes[c as usize].kind == KIND_GAP)
        .map(|c| d.tree.nodes[c as usize].size)
        .sum();
    d.summary.scanned_bytes = d.tree.nodes[0].size.saturating_sub(gap_now);
    d.summary.scanned_logical = d.tree.nodes[0].logical.saturating_sub(gap_now);
    d.summary.files = d.tree.nodes[0].files as u64;
    d.summary.generation = d.tree.generation;
    d.summary.stale_count = stale_folders(d).len();
}

/// Folders worth showing as out of date, with their uncounted bytes.
/// Never because something merely changed: only a meaningful size change, or
/// a change in the user's own places (see `live::Limits::show`). System areas
/// (Windows, ProgramData, AppData) are never shown; they're recounted quietly.
/// Changes too small on their own are rolled up to the scanned root's
/// top-level folders, so many small ones in the user's places still add up.
fn stale_folders(d: &ScanData) -> Vec<(PathBuf, u64)> {
    let root = PathBuf::from(&d.summary.root_path);
    let limits = d.live_limits;
    let mut out: Vec<(PathBuf, u64)> = Vec::new();
    let mut rolled: HashMap<PathBuf, u64> = HashMap::new();
    let folders = d
        .pending
        .keys()
        .chain(d.overfull.iter().filter(|f| !d.pending.contains_key(*f)));
    for folder in folders {
        let Some(id) = views::find_by_path(&d.tree, folder) else {
            continue;
        };
        let area = live::area(folder);
        if area == live::Area::System {
            continue;
        }
        let delta: u64 = d.pending.get(folder).map(|e| e.values().sum()).unwrap_or(0);
        let size = d.tree.nodes[id as usize].size;
        let overfull = d.overfull.contains(folder)
            && limits.meaningful(delta.max(limits.meaningful_floor), size);
        if overfull || limits.show(area, delta, size) {
            out.push((folder.clone(), delta));
        } else if delta > 0 {
            let top = folder
                .strip_prefix(&root)
                .ok()
                .and_then(|rest| rest.components().next())
                .map(|c| root.join(c))
                .unwrap_or_else(|| root.clone());
            *rolled.entry(top).or_default() += delta;
        }
    }
    for (top, delta) in rolled {
        if out.iter().any(|(f, _)| f.starts_with(&top)) {
            continue;
        }
        if let Some(id) = views::find_by_path(&d.tree, &top) {
            let area = live::area(&top);
            if limits.show(area, delta, d.tree.nodes[id as usize].size) {
                out.push((top, delta));
            }
        }
    }
    // A folder inside another listed one adds nothing new.
    let keep = live::outermost(out.iter().map(|(f, _)| f.clone()).collect());
    out.retain(|(f, _)| keep.contains(f));
    out.sort_by_key(|f| std::cmp::Reverse(f.1));
    out
}

/// System-area folders whose uncounted bytes are meaningful: never shown,
/// but recounted in the background when things are quiet.
fn quiet_folders(d: &ScanData) -> Vec<PathBuf> {
    d.pending
        .iter()
        .filter(|(f, _)| live::area(f) == live::Area::System)
        .filter_map(|(f, entries)| {
            let id = views::find_by_path(&d.tree, f)?;
            let delta: u64 = entries.values().sum();
            (d.live_limits
                .meaningful(delta, d.tree.nodes[id as usize].size)
                || d.overfull.contains(f))
            .then(|| f.clone())
        })
        .collect()
}

fn status_of(d: &ScanData, pending: usize) -> LiveStatus {
    LiveStatus {
        watching: d.summary.watching,
        last_updated: d.summary.last_updated,
        stale: stale_folders(d)
            .into_iter()
            .take(50)
            .filter_map(|(p, delta)| {
                views::find_by_path(&d.tree, &p).map(|id| StalePath {
                    id,
                    path: p.to_string_lossy().into_owned(),
                    delta,
                })
            })
            .collect(),
        pending,
    }
}

/// Node ids that are stale or contain something stale.
fn stale_marks(d: &ScanData) -> std::collections::HashSet<u32> {
    let mut marks = std::collections::HashSet::new();
    for (p, _) in stale_folders(d) {
        if let Some(id) = views::find_by_path(&d.tree, &p) {
            marks.extend(d.tree.ancestry(id));
        }
    }
    marks
}

/// Forget uncounted changes at or under `path` (it was just counted again).
fn clear_pending_under(d: &mut ScanData, path: &Path) {
    d.pending.retain(|f, _| !f.starts_with(path));
    d.overfull.retain(|f| !f.starts_with(path));
    for entries in d.pending.values_mut() {
        entries.retain(|e, _| !e.starts_with(path));
    }
}

/// What to do about one changed path, decided under a read lock.
enum Plan {
    /// A file Roomy already counts: update its size, or drop it if gone.
    Leaf { path: PathBuf },
    /// A small folder: rescan it (off-lock).
    Rescan { folder: PathBuf },
    /// Something new inside a big folder: measure it and keep it as uncounted.
    Note { folder: PathBuf, entry: PathBuf },
    /// A folder Roomy counts is gone.
    Gone { path: PathBuf },
}

fn plan_for(d: &ScanData, root: &Path, changed: &Path) -> Option<Plan> {
    if !changed.starts_with(root) {
        return None;
    }
    let churn = live::is_churn(changed);
    if let Some(id) = views::find_by_path(&d.tree, changed) {
        let n = &d.tree.nodes[id as usize];
        if d.tree.is_pseudo(id) {
            return None;
        }
        let exists = std::fs::symlink_metadata(changed).is_ok();
        return match n.kind {
            KIND_FILE if n.flags & FLAG_HARDLINK == 0 => Some(Plan::Leaf {
                path: changed.to_path_buf(),
            }),
            // Hard-linked files are shared: recount their folder if it's small.
            KIND_FILE => changed.parent().and_then(|p| {
                let pid = views::find_by_path(&d.tree, p)?;
                (!churn && d.tree.nodes[pid as usize].files <= d.live_limits.auto_rescan_files)
                    .then(|| Plan::Rescan {
                        folder: p.to_path_buf(),
                    })
            }),
            KIND_DIR if !exists && id != 0 => Some(Plan::Gone {
                path: changed.to_path_buf(),
            }),
            // A folder's own entry changed (renamed, attributes): its contents
            // report their own changes.
            _ => None,
        };
    }
    if churn {
        // Constant system churn: only exact updates of files already counted.
        return None;
    }
    // Something Roomy doesn't count yet: find the nearest counted folder.
    let mut cur = changed.parent()?;
    let (folder_id, folder) = loop {
        if !cur.starts_with(root) {
            return None;
        }
        if let Some(id) = views::find_by_path(&d.tree, cur) {
            break (id, cur.to_path_buf());
        }
        cur = cur.parent()?;
    };
    let n = &d.tree.nodes[folder_id as usize];
    if n.kind != KIND_DIR || d.tree.is_pseudo(folder_id) {
        return None;
    }
    let entry = changed
        .strip_prefix(&folder)
        .ok()?
        .components()
        .next()
        .map(|c| folder.join(c))?;
    let small = n.files <= d.live_limits.auto_rescan_files
        && !(folder_id == 0 && d.summary.is_volume)
        && d.tree.nodes.len() <= d.node_budget;
    Some(if small {
        Plan::Rescan { folder }
    } else {
        Plan::Note { folder, entry }
    })
}

/// A folder and its fresh listing (None: it's gone).
type Rescanned = (PathBuf, Option<(RawDir, std::collections::HashSet<u64>)>);

/// Bring the tree in line with the changed paths. Files Roomy counts are
/// updated exactly, small folders are rescanned (off-lock), and new things
/// in big folders are measured and kept as "uncounted" until they add up to
/// something noticeable. Returns the folders whose numbers changed and
/// whether the stale list changed, or None if nothing happened.
fn apply_changes(
    data: &RwLock<Option<ScanData>>,
    pending: &live::Pending,
    changed: Vec<PathBuf>,
    _overflow: bool,
) -> Option<(Vec<PathBuf>, bool)> {
    let (plans, stale_before) = {
        let g = data.read();
        let d = g.as_ref()?;
        let root = PathBuf::from(&d.summary.root_path);
        let plans: Vec<Plan> = changed
            .iter()
            .filter_map(|p| plan_for(d, &root, p))
            .collect();
        (plans, stale_folders(d))
    };
    if plans.is_empty() {
        return None;
    }
    let mut rescan: Vec<PathBuf> = Vec::new();
    let mut leaves: Vec<(PathBuf, Option<(u64, u64)>)> = Vec::new();
    let mut gone: Vec<PathBuf> = Vec::new();
    let mut notes: Vec<(PathBuf, PathBuf, Option<u64>)> = Vec::new();
    for plan in plans {
        match plan {
            Plan::Rescan { folder } => rescan.push(folder),
            Plan::Gone { path } => gone.push(path),
            // Measured off-lock below.
            Plan::Leaf { path } => leaves.push((path, None)),
            Plan::Note { folder, entry } => notes.push((folder, entry, None)),
        }
    }
    let mut rescan = live::outermost(rescan);
    if rescan.len() > live::MAX_RESCANS_PER_CYCLE {
        for f in rescan.split_off(live::MAX_RESCANS_PER_CYCLE) {
            pending.add([f.join(".")]);
        }
    }
    // Everything below touches the disk without holding the lock.
    for (path, size) in &mut leaves {
        if let Ok(md) = std::fs::symlink_metadata(&*path) {
            if md.is_file() {
                *size = Some((scan::platform::file_alloc_size(path, &md), md.len()));
            }
        }
    }
    notes.sort_by(|a, b| a.1.cmp(&b.1));
    notes.dedup_by(|a, b| a.1 == b.1);
    for (_, entry, size) in &mut notes {
        if std::fs::symlink_metadata(&*entry).is_ok() {
            *size = Some(scan::measure(entry, Arc::new(AtomicBool::new(false))).0);
        }
    }
    let fresh: Vec<Rescanned> = rescan
        .into_iter()
        .map(|f| {
            let scanned = std::fs::symlink_metadata(&f)
                .ok()
                .filter(|m| m.is_dir())
                .map(|_| {
                    let name = f
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    scan::rescan_dir(&f, name, Arc::new(AtomicBool::new(false)))
                });
            (f, scanned)
        })
        .collect();

    let mut g = data.write();
    let d = g.as_mut()?;
    let mut done: Vec<PathBuf> = Vec::new();
    for (f, scanned) in fresh {
        let Some(id) = views::find_by_path(&d.tree, &f) else {
            continue;
        };
        match scanned {
            Some((raw, dups)) => d.tree.replace_subtree_with_links(id, raw, dups),
            None if id != 0 => d.tree.remove(id),
            None => continue,
        }
        clear_pending_under(d, &f);
        done.push(f);
    }
    for (path, size) in leaves {
        let Some(id) = views::find_by_path(&d.tree, &path) else {
            continue;
        };
        if d.tree.nodes[id as usize].kind != KIND_FILE {
            continue;
        }
        let before = d.tree.generation;
        match size {
            Some((alloc, logical)) => d.tree.set_leaf_size(id, alloc, logical),
            None => d.tree.remove(id),
        }
        if d.tree.generation != before {
            if let Some(p) = path.parent() {
                done.push(p.to_path_buf());
            }
        }
    }
    for path in gone {
        if let Some(id) = views::find_by_path(&d.tree, &path) {
            if id != 0 {
                d.tree.remove(id);
                clear_pending_under(d, &path);
                if let Some(p) = path.parent() {
                    done.push(p.to_path_buf());
                }
            }
        }
    }
    for (folder, entry, size) in notes {
        let entries = d.pending.entry(folder.clone()).or_default();
        match size {
            Some(s) => {
                if entries.len() >= live::MAX_UNCOUNTED_PER_FOLDER && !entries.contains_key(&entry)
                {
                    // Too much going on to keep track of: just say it changed.
                    d.overfull.insert(folder.clone());
                } else {
                    entries.insert(entry, s);
                }
            }
            None => {
                entries.remove(&entry);
            }
        }
        if entries.is_empty() {
            d.pending.remove(&folder);
        }
    }
    done.sort();
    done.dedup();
    if !done.is_empty() {
        d.summary.last_updated = clean::now_ms();
    }
    refresh_totals(d);
    let stale_changed = stale_folders(d) != stale_before;
    (!done.is_empty() || stale_changed).then_some((done, stale_changed))
}

/// Count `path` (a folder) again, reporting progress, then put the result
/// into the tree and forget its uncounted changes. `threads` limits the work
/// (1 for quiet background refreshes).
fn recount(
    data: &RwLock<Option<ScanData>>,
    path: &Path,
    threads: usize,
    on_progress: &(dyn Fn(u64, u64) + Sync),
) -> Result<(), String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let fresh = if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        let progress = Arc::new(scan::Progress::default());
        let ctx = scan::ScanCtx::new(path, Arc::new(AtomicBool::new(false)), progress.clone());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads.max(1))
            .build()
            .map_err(|e| e.to_string())?;
        let done = AtomicBool::new(false);
        let mut raw = std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    on_progress(
                        progress.files.load(Ordering::Relaxed),
                        progress.bytes.load(Ordering::Relaxed),
                    );
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
            let raw = pool.install(|| scan::scan_dir(&ctx, path));
            done.store(true, Ordering::Relaxed);
            raw
        });
        raw.name = name;
        let dups = std::mem::take(&mut *ctx.dup_keys.lock());
        Some((raw, dups))
    } else {
        None
    };
    let mut g = data.write();
    let d = g.as_mut().ok_or("No scan yet.")?;
    if let Some(id) = views::find_by_path(&d.tree, path) {
        match fresh {
            Some((raw, dups)) => d.tree.replace_subtree_with_links(id, raw, dups),
            None if id != 0 => d.tree.remove(id),
            None => {}
        }
    }
    clear_pending_under(d, path);
    d.summary.last_updated = clean::now_ms();
    refresh_totals(d);
    Ok(())
}

/// Follow changes for the current scan until stopped: debounced updates
/// every 2 s, free space every 5 s, and when things are quiet, one stale
/// folder at a time is counted again in the background on a single thread.
fn start_live(app: &AppHandle, root: &Path, is_volume: bool) {
    let st = app.state::<AppState>();
    let stop: live::Stop = Arc::new(AtomicBool::new(false));
    let pending = Arc::new(live::Pending::default());
    // Roomy's own files (history, web view profile, icon cache) change constantly.
    let watch = live::watch(root, pending.clone(), vec![clean::data_dir()]);
    if let Some(d) = st.data.write().as_mut() {
        d.summary.watching = watch.is_some();
    }
    *st.live.lock() = Some(LiveRun {
        stop: stop.clone(),
        pending: pending.clone(),
        _watch: watch,
    });
    let app = app.clone();
    let root = root.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("roomy-live".into())
        .spawn(move || {
            let mut last_usage = Instant::now();
            let mut last_change = Instant::now();
            // What the UI was last told, so tiny changes don't wake it up.
            let mut told_free: Option<u64> = None;
            let mut told_free_at = Instant::now();
            let mut told_bytes: Option<u64> = None;
            let mut told_at = Instant::now();
            let mut untold: Vec<PathBuf> = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                for _ in 0..8 {
                    std::thread::sleep(Duration::from_millis(250));
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                }
                let st = app.state::<AppState>();
                if is_volume && last_usage.elapsed() >= live::USAGE_POLL {
                    last_usage = Instant::now();
                    if let Some(u) = system::disk_usage(&root) {
                        let moved = told_free.map(|f| f.abs_diff(u.free)).unwrap_or(u64::MAX);
                        let worth = live::worth_telling(
                            moved,
                            told_free_at.elapsed(),
                            live::USAGE_TELL_EVERY,
                        );
                        let changed = worth && {
                            let mut g = st.data.write();
                            match g.as_mut() {
                                Some(d) if d.summary.volume_free != Some(u.free) => {
                                    d.summary.volume_free = Some(u.free);
                                    d.summary.volume_total = Some(u.total);
                                    d.summary.used = Some(u.total.saturating_sub(u.free));
                                    refresh_totals(d);
                                    true
                                }
                                _ => false,
                            }
                        };
                        if changed {
                            told_free = Some(u.free);
                            told_free_at = Instant::now();
                            let _ = app.emit(
                                "live-event",
                                LiveEvent::Usage {
                                    total: u.total,
                                    free: u.free,
                                    at: clean::now_ms(),
                                },
                            );
                        }
                    }
                }
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let mut result = None;
                if !pending.is_empty() {
                    let (paths, overflow) = pending.take();
                    result = apply_changes(&st.data, &pending, paths, overflow);
                    if result.as_ref().is_some_and(|(done, _)| !done.is_empty()) {
                        last_change = Instant::now();
                    }
                } else if last_change.elapsed() >= live::IDLE_REFRESH_AFTER
                    && !st.cleaning.load(Ordering::Relaxed)
                {
                    // Quiet: recount the smallest stale folder, gently.
                    let target = {
                        let g = st.data.read();
                        g.as_ref().and_then(|d| {
                            stale_folders(d)
                                .into_iter()
                                .map(|(p, _)| p)
                                .chain(quiet_folders(d))
                                .filter_map(|p| {
                                    let id = views::find_by_path(&d.tree, &p)?;
                                    let files = d.tree.nodes[id as usize].files;
                                    (files <= live::IDLE_REFRESH_MAX_FILES).then_some((files, p))
                                })
                                .min()
                                .map(|(_, p)| p)
                        })
                    };
                    last_change = Instant::now();
                    if let Some(p) = target {
                        if recount(&st.data, &p, 1, &|_, _| {}).is_ok() {
                            result = Some((vec![p], true));
                        }
                    }
                }
                let stale_changed = match result {
                    Some((done, stale_changed)) => {
                        for p in done {
                            if untold.len() < 50 && !untold.contains(&p) {
                                untold.push(p);
                            }
                        }
                        stale_changed
                    }
                    None => false,
                };
                // Tell the UI only when the numbers it shows really moved:
                // at once for big changes, otherwise at most every 30 s.
                if !untold.is_empty() || stale_changed {
                    let (summary, status) = {
                        let g = st.data.read();
                        let Some(d) = g.as_ref() else { continue };
                        (d.summary.clone(), status_of(d, pending.len()))
                    };
                    let moved = told_bytes
                        .map(|b| b.abs_diff(summary.scanned_bytes))
                        .unwrap_or(u64::MAX);
                    if !untold.is_empty()
                        && live::worth_telling(moved, told_at.elapsed(), live::UPDATE_TELL_EVERY)
                    {
                        told_bytes = Some(summary.scanned_bytes);
                        told_at = Instant::now();
                        let _ = app.emit(
                            "live-event",
                            LiveEvent::Updated {
                                summary: Box::new(summary),
                                paths: std::mem::take(&mut untold)
                                    .iter()
                                    .map(|p| p.to_string_lossy().into_owned())
                                    .collect(),
                                at: clean::now_ms(),
                            },
                        );
                    }
                    if stale_changed {
                        let _ = app.emit("live-event", LiveEvent::Stale { status });
                    }
                }
            }
        });
}

/// Count one folder again now (whatever its size), with progress as
/// `live-event` "refresh" events, and clear its uncounted changes.
#[tauri::command]
async fn refresh_node(app: AppHandle, id: u32) -> Result<Summary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let path = {
            let g = st.data.read();
            let d = g.as_ref().ok_or("No scan yet.")?;
            live(&d.tree, id)?;
            if d.tree.is_pseudo(id) || d.tree.nodes[id as usize].kind != KIND_DIR {
                return Err("Only folders can be refreshed.".to_string());
            }
            d.tree.path(id)
        };
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8);
        let emit_app = app.clone();
        recount(&st.data, &path, threads, &|files, bytes| {
            let _ = emit_app.emit(
                "live-event",
                LiveEvent::Refresh {
                    id,
                    files,
                    bytes,
                    done: false,
                },
            );
        })?;
        let _ = app.emit(
            "live-event",
            LiveEvent::Refresh {
                id,
                files: 0,
                bytes: 0,
                done: true,
            },
        );
        let (summary, status) = {
            let mut g = st.data.write();
            let d = g.as_mut().ok_or("No scan yet.")?;
            // The user asked for this: the Storage view shows it at once.
            d.user_generation = d.tree.generation;
            let pending = st
                .live
                .lock()
                .as_ref()
                .map(|l| l.pending.len())
                .unwrap_or(0);
            (d.summary.clone(), status_of(d, pending))
        };
        let _ = app.emit("live-event", LiveEvent::Stale { status });
        Ok(summary)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn live_status(state: St) -> Option<LiveStatus> {
    let pending = state
        .live
        .lock()
        .as_ref()
        .map(|l| l.pending.len())
        .unwrap_or(0);
    state.data.read().as_ref().map(|d| status_of(d, pending))
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct DupeProgressEvent {
    done: u64,
    total: u64,
}

#[tauri::command]
async fn find_duplicates(app: AppHandle) -> Result<Vec<dupes::DupeGroup>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let cancel = Arc::new(AtomicBool::new(false));
        *state.dupes_cancel.lock() = cancel.clone();
        let (cands, mtimes) = {
            let g = state.data.read();
            let d = g.as_ref().ok_or("Scan a drive or folder first.")?;
            let c = dupes::candidates(&d.tree, &state.guard);
            let m: HashMap<u32, i64> = c
                .iter()
                .map(|(id, _, _)| (*id, d.tree.nodes[*id as usize].mtime))
                .collect();
            (c, m)
        };
        let progress = Arc::new(dupes::DupeProgress {
            total_bytes: Default::default(),
            done_bytes: Default::default(),
        });
        let finished = Arc::new(AtomicBool::new(false));
        let emitter = {
            let app = app.clone();
            let progress = progress.clone();
            let finished = finished.clone();
            std::thread::spawn(move || {
                while !finished.load(Ordering::Relaxed) {
                    let _ = app.emit(
                        "dupes-progress",
                        DupeProgressEvent {
                            done: progress.done_bytes.load(Ordering::Relaxed),
                            total: progress.total_bytes.load(Ordering::Relaxed),
                        },
                    );
                    std::thread::sleep(Duration::from_millis(150));
                }
            })
        };
        let groups = state
            .pool
            .install(|| dupes::find(cands, &mtimes, &progress, &cancel));
        finished.store(true, Ordering::Relaxed);
        let _ = emitter.join();
        Ok(groups)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_duplicates(state: St) {
    state.dupes_cancel.lock().store(true, Ordering::SeqCst);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EntitySummary {
    id: u32,
    category: storage::Category,
    kind: storage::EntityKind,
    name: String,
    detail: Option<String>,
    size: u64,
    buckets: [u64; 4],
    files: u64,
    reclaimable: u64,
    /// What "Clear cache" would really free.
    clearable: u64,
    /// What "Clean build & deps" would really free.
    cleanable: u64,
    can_uninstall: bool,
    can_clear_cache: bool,
    can_clean_build: bool,
    locations: usize,
    mtime: i64,
    /// Key for `get_icons` when Roomy knows where this app's icon lives.
    icon: Option<String>,
}

fn entity_summary(e: &storage::Entity, icons: &icons::IconStore) -> EntitySummary {
    let icon = icons::key(&e.icons);
    if let Some(k) = &icon {
        icons.register(k, &e.icons);
    }
    EntitySummary {
        id: e.id,
        category: e.category,
        kind: e.kind,
        name: e.name.clone(),
        detail: e.detail.clone(),
        size: e.size,
        buckets: e.buckets,
        files: e.files,
        reclaimable: e.reclaimable(),
        clearable: e.reclaim_cache,
        cleanable: e.reclaim_build,
        can_uninstall: e.uninstall.is_some(),
        can_clear_cache: !e.cache_dirs.is_empty() && e.buckets[storage::B_CACHE as usize] > 0,
        can_clean_build: !e.junk_dirs.is_empty() && e.buckets[storage::B_BUILD as usize] > 0,
        locations: e.locations.len(),
        mtime: e.mtime,
        icon,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageView {
    total: u64,
    used: Option<u64>,
    free: Option<u64>,
    capacity: Option<u64>,
    is_volume: bool,
    generation: u64,
    categories: Vec<storage::CategoryTotal>,
    entities: Vec<EntitySummary>,
}

/// Build (or reuse) the storage attribution for the current tree.
fn storage_for(d: &mut ScanData) -> Arc<storage::Storage> {
    if let (Some(s), Some(at)) = (&d.storage, d.storage_at) {
        let only_live_since = s.generation >= d.user_generation;
        if s.generation == d.tree.generation
            || (only_live_since && at.elapsed() < live::STORAGE_REUSE)
        {
            return s.clone();
        }
    }
    let s = Arc::new(storage::attribute(
        &d.tree,
        &d.catalog,
        &storage::Env::system(),
        d.summary.is_volume,
    ));
    d.storage = Some(s.clone());
    d.storage_at = Some(std::time::Instant::now());
    s
}

#[tauri::command]
async fn get_storage(app: AppHandle) -> Result<StorageView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let icons = app.state::<icons::IconStore>();
        let mut g = state.data.write();
        let d = g.as_mut().ok_or("No scan yet.")?;
        let s = storage_for(d);
        let mut entities: Vec<EntitySummary> = s
            .entities
            .iter()
            .filter(|e| e.size > 0)
            .map(|e| entity_summary(e, &icons))
            .collect();
        entities.sort_by_key(|e| std::cmp::Reverse(e.size));
        Ok(StorageView {
            total: s.total,
            used: d.summary.used,
            free: d.summary.volume_free,
            capacity: d.summary.volume_total,
            is_volume: d.summary.is_volume,
            generation: s.generation,
            categories: s.categories.clone(),
            entities,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LocationView {
    node: u32,
    path: String,
    bucket: u8,
    bytes: u64,
    is_dir: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EntityDetails {
    entity: EntitySummary,
    locations: Vec<LocationView>,
    cache_paths: Vec<(String, u64)>,
    build_paths: Vec<(String, u64)>,
    uninstall: Option<catalog::Uninstall>,
}

/// Icons for entity rows, as data URLs (None: show the letter tile).
/// Resolved off the UI thread on a small low-priority pool and cached.
#[tauri::command]
async fn get_icons(
    app: AppHandle,
    keys: Vec<String>,
) -> Result<HashMap<String, Option<String>>, String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<icons::IconStore>().get_many(&keys))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_entity(
    state: St,
    icons: State<'_, icons::IconStore>,
    id: u32,
) -> Result<EntityDetails, String> {
    let mut g = state.data.write();
    let d = g.as_mut().ok_or("No scan yet.")?;
    let s = storage_for(d);
    let e = s
        .entities
        .get(id as usize)
        .ok_or("That item is no longer there.")?;
    let tree = &d.tree;
    let path_of = |n: u32| -> Option<String> {
        tree.get(n)?;
        (!tree.is_pseudo(n)).then(|| tree.path(n).to_string_lossy().into_owned())
    };
    Ok(EntityDetails {
        entity: entity_summary(e, &icons),
        locations: e
            .locations
            .iter()
            .filter(|l| tree.get(l.node).is_some())
            .map(|l| LocationView {
                node: l.node,
                path: path_of(l.node).unwrap_or_else(|| tree.name(l.node).to_string()),
                bucket: l.bucket,
                bytes: l.bytes,
                is_dir: tree.nodes[l.node as usize].kind != KIND_FILE,
            })
            .collect(),
        cache_paths: e
            .cache_dirs
            .iter()
            .filter_map(|&n| Some((path_of(n)?, tree.nodes[n as usize].size)))
            .collect(),
        build_paths: e
            .junk_dirs
            .iter()
            .filter_map(|&n| Some((path_of(n)?, tree.nodes[n as usize].size)))
            .collect(),
        uninstall: e.uninstall.clone(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionReport {
    message: String,
    freed: u64,
    failed: u64,
    summary: Option<Summary>,
}

type Targets = Vec<(u32, PathBuf)>;

#[tauri::command]
async fn entity_action(app: AppHandle, id: u32, action: String) -> Result<ActionReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        // Resolve targets from Roomy's own attribution, never from the UI.
        let (targets, uninstall, locations): (Targets, Option<catalog::Uninstall>, Targets) = {
            let mut g = state.data.write();
            let d = g.as_mut().ok_or("No scan yet.")?;
            let s = storage_for(d);
            let e = s
                .entities
                .get(id as usize)
                .ok_or("That item is no longer there.")?;
            let list = match action.as_str() {
                "clearCache" => e.cache_dirs.clone(),
                "cleanBuild" => e.junk_dirs.clone(),
                _ => Vec::new(),
            };
            let live = |n: &u32| d.tree.get(*n).is_some() && !d.tree.is_pseudo(*n);
            (
                list.iter()
                    .filter(|n| live(n))
                    .map(|&n| (n, d.tree.path(n)))
                    .collect(),
                e.uninstall.clone(),
                e.locations
                    .iter()
                    .map(|l| l.node)
                    .filter(|n| *n != 0 || !d.summary.is_volume)
                    .filter(live)
                    .map(|n| (n, d.tree.path(n)))
                    .collect(),
            )
        };
        match action.as_str() {
            "uninstall" => {
                let u = uninstall.ok_or("Roomy doesn't know how to uninstall this one.")?;
                let message = system::run_uninstall(&u)?;
                Ok(ActionReport {
                    message,
                    freed: 0,
                    failed: 0,
                    summary: None,
                })
            }
            "refresh" => {
                let mut g = state.data.write();
                let d = g.as_mut().ok_or("No scan yet.")?;
                let freed: u64 = settle(d, &locations).iter().sum();
                refresh_summary(d);
                Ok(ActionReport {
                    message: "Updated.".into(),
                    freed,
                    failed: 0,
                    summary: Some(d.summary.clone()),
                })
            }
            "clearCache" | "cleanBuild" => {
                let mut failed = 0;
                let mut errors = Vec::new();
                let mut freed = 0u64;
                let mut shared = 0u64;
                for (_, p) in &targets {
                    let r = if action == "clearCache" {
                        delete::delete_contents(&state.guard, p, None)
                    } else {
                        delete::delete_path(&state.guard, p, Mode::Permanent)
                    };
                    match r {
                        Ok(st) => {
                            failed += st.failed;
                            freed += st.freed_bytes;
                            shared += st.shared_bytes;
                            if let Some(e) = st.first_error {
                                errors.push(e);
                            }
                        }
                        Err(e) => {
                            failed += 1;
                            errors.push(e);
                        }
                    }
                }
                let mut g = state.data.write();
                let d = g.as_mut().ok_or("No scan yet.")?;
                settle(d, &targets);
                refresh_summary(d);
                let shared_note = if shared > 0 {
                    format!(
                        " {} more is still used by other hard links.",
                        fmt_bytes(shared)
                    )
                } else {
                    String::new()
                };
                Ok(ActionReport {
                    message: match errors.first() {
                        Some(e) if failed > 0 => {
                            format!("Freed {}.{shared_note} {e}", fmt_bytes(freed))
                        }
                        _ => format!("Freed {}.{shared_note}", fmt_bytes(freed)),
                    },
                    freed,
                    failed,
                    summary: Some(d.summary.clone()),
                })
            }
            _ => Err("Unknown action.".into()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn fmt_bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// Where the title bar's maximize button is, so Windows 11 can offer snap
/// layouts on it. CSS pixels plus the page's device pixel ratio.
#[tauri::command]
fn set_maximize_button_rect(
    window: tauri::WebviewWindow,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale: f64,
) {
    snap::set_rect(
        &window,
        snap::ButtonRect {
            x,
            y,
            width,
            height,
            scale,
        },
    );
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = AppState {
        data: RwLock::new(None),
        scanning: AtomicBool::new(false),
        cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
        suggestions: Mutex::new(Vec::new()),
        dupes_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
        live: Mutex::new(None),
        cleaning: AtomicBool::new(false),
        clean: Mutex::new(None),
        clean_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
        guard: safety::Guard::system(),
        pool: Arc::new(scan::scan_pool()),
    };
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(state)
        .setup(|app| {
            // Extracted app icons are cached in Roomy's own data folder. When
            // elevated, Roomy keeps them in memory only: it never writes to or
            // cleans a folder the normal user could redirect.
            let dir = if system::is_elevated() {
                None
            } else {
                app.path()
                    .app_local_data_dir()
                    .ok()
                    .map(|d| d.join("icons"))
            };
            app.manage(icons::IconStore::new(dir));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            list_volumes,
            relaunch_elevated,
            open_storage_settings,
            start_scan,
            cancel_scan,
            close_scan,
            get_summary,
            get_children,
            get_treemap,
            get_node,
            largest_files,
            file_types,
            delete_nodes,
            get_suggestions,
            start_clean,
            cancel_clean,
            clean_status,
            clean_history,
            clean_history_entry,
            open_history_folder,
            agent_prompt,
            cli_status,
            install_skill,
            refresh_node,
            live_status,
            find_duplicates,
            cancel_duplicates,
            get_storage,
            get_entity,
            get_icons,
            entity_action,
            set_maximize_button_rect,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Roomy");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_data(root: &Path) -> ScanData {
        let ctx = scan::ScanCtx::new(
            root,
            Arc::new(AtomicBool::new(false)),
            Arc::new(scan::Progress::default()),
        );
        let raw = scan::scan_dir(&ctx, root);
        let dups = std::mem::take(&mut *ctx.dup_keys.lock());
        ScanData {
            tree: Tree::from_raw_with_links(raw, root.to_string_lossy().into_owned(), dups),
            summary: Summary::default(),
            catalog: Arc::new(catalog::Catalog::default()),
            storage: None,
            storage_at: None,
            user_generation: 0,
            mft: None,
            pending: HashMap::new(),
            overfull: Default::default(),
            live_limits: live::Limits::default(),
            node_budget: usize::MAX,
        }
    }

    #[test]
    fn deleting_one_name_of_a_hard_linked_file_reports_nothing_freed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::write(root.join("a/data.bin"), vec![1u8; 80_000]).unwrap();
        std::fs::hard_link(root.join("a/data.bin"), root.join("b/same.bin")).unwrap();
        std::fs::write(root.join("a/solo.bin"), vec![2u8; 40_000]).unwrap();
        let mut d = scan_data(&root);
        if d.tree.dup_keys.is_empty() {
            return; // filesystem without hard-link identity
        }
        let guard = safety::Guard::default();
        let a = d.tree.child_by_name(0, "a").unwrap();
        let linked = d.tree.child_by_name(a, "data.bin").unwrap();
        let solo = d.tree.child_by_name(a, "solo.bin").unwrap();
        let solo_size = d.tree.nodes[solo as usize].size;
        for (id, name) in [(linked, "data.bin"), (solo, "solo.bin")] {
            delete::delete_path(&guard, &root.join("a").join(name), Mode::Permanent).unwrap();
            let _ = id;
        }
        let freed = settle(
            &mut d,
            &[
                (linked, root.join("a/data.bin")),
                (solo, root.join("a/solo.bin")),
            ],
        );
        assert_eq!(freed[0], 0, "the data is still on disk as b/same.bin");
        assert_eq!(freed[1], solo_size, "a file with one name is really freed");
    }

    #[test]
    fn drive_roots_are_never_resynced_but_folder_roots_are() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::write(root.join("x.bin"), vec![1u8; 1000]).unwrap();
        // As a drive scan: the root is never rescanned from here.
        let mut d = scan_data(&root);
        d.summary.is_volume = true;
        std::fs::remove_file(root.join("x.bin")).unwrap();
        sync_path(&mut d, 0, &root);
        assert_eq!(d.tree.nodes[0].logical, 1000, "drive root untouched");
        // As a folder scan (e.g. the folder is itself a cache that was
        // emptied): the root is brought up to date.
        std::fs::write(root.join("x.bin"), vec![1u8; 1000]).unwrap();
        let mut d = scan_data(&root);
        std::fs::remove_file(root.join("x.bin")).unwrap();
        let freed = settle(&mut d, &[(0, root.clone())]);
        assert_eq!(d.tree.nodes[0].logical, 0);
        assert!(freed[0] > 0);
    }

    #[test]
    fn storage_is_reused_after_background_changes_but_not_after_the_users() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("a")).unwrap();
        std::fs::write(root.join("a/x.bin"), vec![1u8; 1000]).unwrap();
        let mut d = scan_data(&root);
        let first = storage_for(&mut d);
        // A live update changes the tree: the attribution is reused for now.
        let a = d.tree.child_by_name(0, "a").unwrap();
        std::fs::write(root.join("a/y.bin"), vec![1u8; 1000]).unwrap();
        sync_path(&mut d, a, &root.join("a"));
        assert_ne!(d.tree.generation, first.generation);
        assert!(Arc::ptr_eq(&first, &storage_for(&mut d)));
        // A delete or clean by the user rebuilds it straight away.
        let a = d.tree.child_by_name(0, "a").unwrap();
        settle(&mut d, &[(a, root.join("a"))]);
        let after = storage_for(&mut d);
        assert!(!Arc::ptr_eq(&first, &after));
        assert_eq!(after.generation, d.tree.generation);
    }

    #[test]
    fn delete_reports_physical_space_even_when_the_other_link_is_outside_the_scan() {
        // Scan only `proj`; its node_modules file is hard-linked to a store
        // outside the scan (like pnpm). Removing it frees nothing.
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let proj = base.join("proj");
        std::fs::create_dir_all(proj.join("node_modules")).unwrap();
        std::fs::create_dir_all(base.join("store")).unwrap();
        std::fs::write(base.join("store/dep.js"), vec![7u8; 64 * 1024]).unwrap();
        std::fs::hard_link(base.join("store/dep.js"), proj.join("node_modules/dep.js")).unwrap();
        std::fs::write(proj.join("node_modules/own.js"), vec![8u8; 64 * 1024]).unwrap();
        let stats = delete::delete_path(
            &safety::Guard::default(),
            &proj.join("node_modules"),
            Mode::Permanent,
        )
        .unwrap();
        assert!(stats.shared_bytes >= 64 * 1024 - 1, "{stats:?}");
        assert!(
            stats.freed_bytes >= 64 * 1024 - 1 && stats.freed_bytes < 2 * 64 * 1024,
            "{stats:?}"
        );
        assert!(base.join("store/dep.js").exists());
    }

    #[test]
    fn gap_parts_always_add_up() {
        assert_eq!(split_gap(1000, Some(300), 200), (300, 200, 500));
        assert_eq!(split_gap(100, Some(300), 200), (100, 0, 0));
        assert_eq!(split_gap(250, None, 400), (0, 250, 0));
        assert_eq!(split_gap(0, Some(10), 10), (0, 0, 0));
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// Not under %TEMP%: that's a churn path, ignored on purpose.
    fn sandbox() -> tempfile::TempDir {
        std::fs::create_dir_all("target/live-tests").unwrap();
        tempfile::tempdir_in("target/live-tests").unwrap()
    }

    fn scan_tmp(root: &Path, limits: live::Limits) -> RwLock<Option<ScanData>> {
        let pool = scan::scan_pool();
        let mut d = scan_core(
            &pool,
            root.to_path_buf(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(scan::Progress::default()),
        )
        .expect("scan");
        d.live_limits = limits;
        RwLock::new(Some(d))
    }

    /// Folders with more than 2 files count as "big". The sandbox is under
    /// the user's home, so 1 MiB is worth showing; 4 MiB is meaningful anywhere.
    fn small_limits() -> live::Limits {
        live::Limits {
            auto_rescan_files: 2,
            meaningful_bytes: 4 << 20,
            meaningful_floor: 2 << 20,
            visible_bytes: 1 << 20,
        }
    }

    fn size_of(data: &RwLock<Option<ScanData>>, p: &Path) -> Option<u64> {
        let g = data.read();
        let d = g.as_ref().unwrap();
        views::find_by_path(&d.tree, p).map(|id| d.tree.nodes[id as usize].size)
    }

    fn stale(data: &RwLock<Option<ScanData>>) -> Vec<(PathBuf, u64)> {
        stale_folders(data.read().as_ref().unwrap())
    }

    fn write(p: &Path, n: usize) {
        std::fs::write(p, vec![1u8; n]).unwrap();
    }

    fn big_folder(root: &Path) -> PathBuf {
        big_folder_at(&root.join("big"))
    }

    fn big_folder_at(big: &Path) -> PathBuf {
        let big = big.to_path_buf();
        std::fs::create_dir_all(&big).unwrap();
        for i in 0..4 {
            write(&big.join(format!("f{i}.bin")), 4096);
        }
        big
    }

    #[test]
    fn small_folders_are_rescanned() {
        let t = sandbox();
        let root = t.path().canonicalize().unwrap();
        let (a, b) = (root.join("a"), root.join("b"));
        let gone = b.join("inner");
        std::fs::create_dir_all(a.join("deep")).unwrap();
        std::fs::create_dir_all(&gone).unwrap();
        write(&gone.join("y.bin"), 4096);
        let data = scan_tmp(&root, live::Limits::default());
        let before_a = size_of(&data, &a).unwrap();
        let new_file = a.join("deep").join("new.bin");
        write(&new_file, 1 << 20);
        std::fs::remove_dir_all(&gone).unwrap();
        let pending = live::Pending::default();
        let (mut done, _) =
            apply_changes(&data, &pending, vec![new_file, gone.clone()], false).unwrap();
        done.sort();
        assert!(
            done.contains(&a.join("deep")) && done.contains(&b),
            "{done:?}"
        );
        assert!(size_of(&data, &a).unwrap() >= before_a + (1 << 20));
        assert!(size_of(&data, &gone).is_none());
        assert!(stale(&data).is_empty());
    }

    #[test]
    fn a_counted_file_in_a_big_folder_is_updated_exactly() {
        let t = sandbox();
        let root = t.path().canonicalize().unwrap();
        let big = big_folder(&root);
        let data = scan_tmp(&root, small_limits());
        let before = size_of(&data, &big).unwrap();
        // Grows by 8 MiB, then another file is deleted: no rescan, no stale.
        write(&big.join("f0.bin"), 8 << 20);
        std::fs::remove_file(big.join("f1.bin")).unwrap();
        let pending = live::Pending::default();
        apply_changes(
            &data,
            &pending,
            vec![big.join("f0.bin"), big.join("f1.bin")],
            false,
        )
        .unwrap();
        let after = size_of(&data, &big).unwrap();
        assert!(after >= before + (8 << 20) - 8192, "{before} -> {after}");
        assert!(size_of(&data, &big.join("f1.bin")).is_none());
        assert!(stale(&data).is_empty());
    }

    #[test]
    fn new_things_in_a_big_folder_go_stale_only_when_worth_showing() {
        let t = sandbox();
        let root = t.path().canonicalize().unwrap();
        let big = big_folder(&root);
        let data = scan_tmp(&root, small_limits());
        let pending = live::Pending::default();
        // A small new file: tracked, not shown.
        let small = big.join("note.txt");
        write(&small, 10_000);
        apply_changes(&data, &pending, vec![small.clone()], false);
        assert!(stale(&data).is_empty());
        // A new folder with 6 MiB in it: noticeable.
        let dir = big.join("download");
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir.join("part1.bin"), 3 << 20);
        write(&dir.join("part2.bin"), 3 << 20);
        let (_, changed) = apply_changes(
            &data,
            &pending,
            vec![dir.join("part1.bin"), dir.join("part2.bin"), dir.clone()],
            false,
        )
        .unwrap();
        assert!(changed);
        let s = stale(&data);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].0, big);
        assert!(s[0].1 >= 6 << 20, "{s:?}");
        assert_eq!(data.read().as_ref().unwrap().summary.stale_count, 1);
        // It's deleted again: nothing left to count, no longer stale.
        std::fs::remove_dir_all(&dir).unwrap();
        apply_changes(&data, &pending, vec![dir.join("part1.bin")], false);
        assert!(stale(&data).is_empty());
    }

    #[test]
    fn small_changes_add_up_in_the_top_level_folder() {
        let t = sandbox();
        let root = t.path().canonicalize().unwrap();
        let top = root.join("top");
        let mut changed = Vec::new();
        for i in 0..3 {
            let b = big_folder(&top.join(format!("b{i}")));
            let f = b.join("new.bin");
            changed.push(f);
        }
        std::fs::write(top.join("pad.bin"), vec![1u8; 4096]).unwrap();
        let data = scan_tmp(&root, small_limits());
        // Each 800 KiB: under 1 MiB on its own, 2.4 MiB together.
        for f in &changed {
            write(f, 800 << 10);
        }
        let pending = live::Pending::default();
        apply_changes(&data, &pending, changed, false);
        let s = stale(&data);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].0, top);
    }

    #[test]
    fn churn_is_ignored_and_refresh_keeps_a_folder_fresh() {
        let t = sandbox();
        let root = t.path().canonicalize().unwrap();
        let big = big_folder(&root);
        let cache = big.join("Cache");
        std::fs::create_dir_all(&cache).unwrap();
        let data = scan_tmp(&root, small_limits());
        let pending = live::Pending::default();
        // 5 MiB appearing in a cache folder: never stale.
        let junk = cache.join("blob");
        write(&junk, 5 << 20);
        assert!(apply_changes(&data, &pending, vec![junk], false).is_none());
        assert!(stale(&data).is_empty());
        // A real 5 MiB file: stale until refreshed.
        let real = big.join("video.mp4");
        write(&real, 5 << 20);
        apply_changes(&data, &pending, vec![real.clone()], false);
        assert_eq!(stale(&data).len(), 1);
        recount(&data, &big, 2, &|_, _| {}).unwrap();
        assert!(stale(&data).is_empty());
        assert!(size_of(&data, &real).is_some());
        // Afterwards a tiny change doesn't bring it back.
        let tiny = big.join("tiny.txt");
        write(&tiny, 100);
        apply_changes(&data, &pending, vec![tiny], false);
        assert!(stale(&data).is_empty());
    }

    #[test]
    fn a_burst_of_writes_across_programdata_flags_nothing() {
        let t = sandbox();
        let root = t.path().canonicalize().unwrap();
        let vendors: Vec<PathBuf> = (0..30)
            .map(|i| {
                big_folder_at(
                    &root
                        .join("ProgramData")
                        .join(format!("Vendor{i}"))
                        .join("Data"),
                )
            })
            .collect();
        let data = scan_tmp(&root, small_limits());
        let pending = live::Pending::default();
        // Every vendor writes a few new small files and rewrites one it had;
        // one of them adds 8 MiB (meaningful anywhere else).
        let mut changed = Vec::new();
        for (i, v) in vendors.iter().enumerate() {
            for j in 0..3 {
                let f = v.join(format!("log{j}.etl"));
                write(&f, 100 << 10);
                changed.push(f);
            }
            write(&v.join("f0.bin"), 64 << 10);
            changed.push(v.join("f0.bin"));
            if i == 7 {
                let big = v.join("update.cab");
                write(&big, 8 << 20);
                changed.push(big);
            }
        }
        apply_changes(&data, &pending, changed, false);
        assert!(stale(&data).is_empty(), "{:?}", stale(&data));
        let g = data.read();
        let d = g.as_ref().unwrap();
        assert_eq!(d.summary.stale_count, 0);
        assert!(stale_marks(d).is_empty());
        assert_eq!(status_of(d, 0).stale.len(), 0);
        // The big one is recounted quietly in the background instead.
        assert_eq!(quiet_folders(d), vec![vendors[7].clone()]);
    }

    #[test]
    fn lost_events_are_not_shown_as_stale() {
        let t = sandbox();
        let root = t.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("a")).unwrap();
        let data = scan_tmp(&root, live::Limits::default());
        let pending = live::Pending::default();
        assert!(apply_changes(&data, &pending, vec![], true).is_none());
        assert!(stale(&data).is_empty());
    }

    #[test]
    fn changes_outside_the_scan_are_ignored() {
        let t = sandbox();
        let root = t.path().canonicalize().unwrap();
        let inside = root.join("in");
        std::fs::create_dir_all(&inside).unwrap();
        let data = scan_tmp(&inside, live::Limits::default());
        let pending = live::Pending::default();
        assert!(apply_changes(&data, &pending, vec![root.join("other.txt")], false).is_none());
    }
}
