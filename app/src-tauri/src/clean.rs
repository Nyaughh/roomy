//! Cleaning suggestions one item at a time: a plan made only of what Roomy
//! itself suggested, live progress, a cancel that stops between items (and
//! between the top-level entries of a folder being emptied, reported as
//! "partial"), and a history of every run. Shared by the app and the CLI.

use crate::delete::{self, Failure, Live, Mode, Reason, Stats};
use crate::safety::Guard;
use crate::suggest::{Action, Category, Suggestion};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The prompt for AI agents: the single source for the app's and the site's
/// "Copy for agents" and for the skill the CLI installs.
pub const AGENT_PROMPT: &str = include_str!("../../src/agent-prompt.md");

/// SKILL.md for agents: frontmatter plus exactly [`AGENT_PROMPT`].
pub fn skill_markdown() -> String {
    format!(
        "---
name: roomy
description: Find what is using disk space and clean caches, temporary files and build folders safely with the Roomy CLI (roomy-cli). Always dry-run first, show the user the exact list, and delete only with their approval.
---

{AGENT_PROMPT}"
    )
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub suggestion_id: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemAction {
    /// Empty the folder (it stays).
    Contents,
    /// Remove the item itself.
    Whole,
    /// Empty the Recycle Bin / Trash.
    RecycleBin,
}

/// One thing a clean will act on, fixed before it starts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanItem {
    pub index: usize,
    pub suggestion_id: String,
    pub title: String,
    pub category: Category,
    pub label: String,
    pub path: String,
    pub size: u64,
    pub files: u64,
    pub action: ItemAction,
    pub mode: Mode,
    pub min_age_hours: Option<u64>,
    pub needs_admin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemStatus {
    /// Everything removed (files kept for being recent aren't failures).
    Removed,
    /// Some removed, some not, or stopped partway by a cancel.
    Partial,
    /// Nothing attempted: cancelled before it started, needs admin, already gone.
    Skipped,
    /// Attempted, nothing removed.
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemOutcome {
    pub index: usize,
    pub status: ItemStatus,
    pub freed: u64,
    pub shared: u64,
    pub removed_files: u64,
    pub failed_files: u64,
    pub kept_recent: u64,
    pub code: Option<Reason>,
    pub reason: Option<String>,
    pub failures: Vec<Failure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    App,
    Cli,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub items: usize,
    pub removed: usize,
    pub partial: usize,
    pub skipped: usize,
    pub failed: usize,
    pub freed: u64,
    pub shared: u64,
    pub removed_files: u64,
}

/// One run, as shown while it happens and as kept in the history.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanRecord {
    pub id: String,
    pub source: Source,
    pub version: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub cancelled: bool,
    pub items: Vec<CleanItem>,
    pub outcomes: Vec<Option<ItemOutcome>>,
    pub totals: Totals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub source: Source,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub cancelled: bool,
    pub totals: Totals,
    pub titles: Vec<String>,
}

/// What a run reports while it works.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Event {
    #[serde(rename_all = "camelCase")]
    ItemStart { run_id: String, index: usize },
    /// Totals for the whole run so far.
    #[serde(rename_all = "camelCase")]
    Progress {
        run_id: String,
        index: usize,
        freed: u64,
        removed_files: u64,
        current_file: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    ItemDone {
        run_id: String,
        outcome: ItemOutcome,
    },
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `20261201-104512-ab12` (UTC), sortable by time.
fn new_id(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tag = (nanos ^ std::process::id().rotate_left(16)) & 0xffff;
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}-{tag:04x}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// The items to clean for `selections`, taken only from what Roomy suggested
/// (never a path from outside), in the order given, without duplicates.
/// Selections that don't match a suggested item, or that point at something
/// Roomy only guides to (a system tool), are dropped.
pub fn plan(known: &[Suggestion], selections: &[Selection]) -> Vec<CleanItem> {
    let mut out: Vec<CleanItem> = Vec::new();
    for sel in selections {
        let Some(s) = known.iter().find(|s| s.id == sel.suggestion_id) else {
            continue;
        };
        if s.action == Action::Guide {
            continue;
        }
        let Some(item) = s.items.iter().find(|i| i.path == sel.path) else {
            continue;
        };
        if out
            .iter()
            .any(|o| o.suggestion_id == s.id && o.path == item.path)
        {
            continue;
        }
        out.push(CleanItem {
            index: out.len(),
            suggestion_id: s.id.clone(),
            title: s.title.clone(),
            category: s.category,
            label: item.label.clone(),
            path: item.path.clone(),
            size: item.size,
            files: item.files,
            action: match s.action {
                Action::Contents => ItemAction::Contents,
                Action::RecycleBin => ItemAction::RecycleBin,
                _ => ItemAction::Whole,
            },
            mode: s.delete_mode,
            min_age_hours: s.min_age_hours,
            needs_admin: s.needs_admin,
        });
    }
    out
}

impl CleanRecord {
    pub fn new(source: Source, items: Vec<CleanItem>) -> Self {
        let started_at = now_ms();
        let n = items.len();
        CleanRecord {
            id: new_id(started_at),
            source,
            version: env!("CARGO_PKG_VERSION").to_string(),
            started_at,
            finished_at: None,
            cancelled: false,
            items,
            outcomes: vec![None; n],
            totals: Totals {
                items: n,
                ..Default::default()
            },
        }
    }

    fn add(&mut self, o: ItemOutcome) {
        let t = &mut self.totals;
        match o.status {
            ItemStatus::Removed => t.removed += 1,
            ItemStatus::Partial => t.partial += 1,
            ItemStatus::Skipped => t.skipped += 1,
            ItemStatus::Failed => t.failed += 1,
        }
        t.freed += o.freed;
        t.shared += o.shared;
        t.removed_files += o.removed_files;
        let i = o.index;
        self.outcomes[i] = Some(o);
    }

    pub fn entry(&self) -> HistoryEntry {
        let mut titles: Vec<String> = Vec::new();
        for i in &self.items {
            if !titles.contains(&i.title) {
                titles.push(i.title.clone());
            }
        }
        HistoryEntry {
            id: self.id.clone(),
            source: self.source,
            started_at: self.started_at,
            finished_at: self.finished_at,
            cancelled: self.cancelled,
            totals: self.totals.clone(),
            titles,
        }
    }
}

fn skipped(index: usize, code: Reason, reason: &str) -> ItemOutcome {
    ItemOutcome {
        index,
        status: ItemStatus::Skipped,
        freed: 0,
        shared: 0,
        removed_files: 0,
        failed_files: 0,
        kept_recent: 0,
        code: Some(code),
        reason: Some(reason.to_string()),
        failures: Vec::new(),
    }
}

/// Best guess at why a whole item was refused, from the refusal message.
fn refusal_code(msg: &str) -> Reason {
    let m = msg.to_lowercase();
    if m.contains("link") || m.contains("junction") {
        Reason::Link
    } else if m.contains("in use") || m.contains("open in another app") {
        Reason::InUse
    } else if m.contains("administrator") || m.contains("permission") || m.contains("access") {
        Reason::Permission
    } else if m.contains("mounted")
        || m.contains("system file")
        || m.contains("won't")
        || m.contains("protected")
        || m.contains("left it alone")
    {
        Reason::Protected
    } else {
        Reason::Error
    }
}

fn outcome_of(index: usize, res: Result<Stats, String>) -> ItemOutcome {
    let st = match res {
        Err(msg) => {
            let code = refusal_code(&msg);
            return ItemOutcome {
                index,
                status: ItemStatus::Failed,
                freed: 0,
                shared: 0,
                removed_files: 0,
                failed_files: 0,
                kept_recent: 0,
                code: Some(code),
                reason: Some(msg.clone()),
                failures: vec![Failure {
                    path: String::new(),
                    code,
                    message: msg,
                }],
            };
        }
        Ok(st) => st,
    };
    let did_something = st.removed > 0 || st.freed_bytes > 0 || st.shared_bytes > 0;
    let (status, code, reason) = if st.cancelled {
        let why = format!(
            "Stopped partway because you cancelled: {} removed, the rest left as it was.",
            st.removed
        );
        if did_something {
            (ItemStatus::Partial, Some(Reason::Cancelled), Some(why))
        } else {
            (
                ItemStatus::Skipped,
                Some(Reason::Cancelled),
                Some("Cancelled before anything was removed.".into()),
            )
        }
    } else if st.failed == 0 {
        (ItemStatus::Removed, None, None)
    } else {
        let first = st.first_error.clone().unwrap_or_default();
        let why = if st.failed > 1 {
            format!("{first} ({} items couldn't be removed.)", st.failed)
        } else {
            first
        };
        let status = if did_something {
            ItemStatus::Partial
        } else {
            ItemStatus::Failed
        };
        (status, st.first_code, Some(why))
    };
    ItemOutcome {
        index,
        status,
        freed: st.freed_bytes,
        shared: st.shared_bytes,
        removed_files: st.removed,
        failed_files: st.failed,
        kept_recent: st.kept_recent,
        code,
        reason,
        failures: st.failures,
    }
}

/// How a run empties the Recycle Bin / Trash and measures it. Injected so
/// tests never touch the real bin.
pub trait Bin: Sync {
    fn size(&self) -> Option<u64>;
    fn empty(&self) -> Result<(), String>;
}

pub struct SystemBin;
impl Bin for SystemBin {
    fn size(&self) -> Option<u64> {
        crate::system::recycle_bin_size().map(|(b, _)| b)
    }
    fn empty(&self) -> Result<(), String> {
        crate::system::empty_recycle_bin()
    }
}

/// Run `rec` item by item. `rec` is shared so others can read a snapshot at
/// any time; `emit` gets every event (from this thread and a progress ticker).
/// Returns the paths that were touched (to refresh a scan afterwards).
pub fn run(
    rec: &parking_lot::Mutex<CleanRecord>,
    guard: &Guard,
    bin: &dyn Bin,
    cancel: &Arc<AtomicBool>,
    emit: &(dyn Fn(Event) + Sync),
) -> Vec<PathBuf> {
    let (run_id, items) = {
        let r = rec.lock();
        (r.id.clone(), r.items.clone())
    };
    let mut touched = Vec::new();
    // Totals before the current item, for the progress ticker.
    let mut base_freed = 0u64;
    let mut base_removed = 0u64;
    for item in &items {
        let i = item.index;
        let outcome = if cancel.load(Ordering::Relaxed) {
            rec.lock().cancelled = true;
            skipped(
                i,
                Reason::Cancelled,
                "Not started: the clean was cancelled.",
            )
        } else if item.needs_admin {
            skipped(
                i,
                Reason::NeedsAdmin,
                "Only an administrator can clean this. Run Roomy as administrator to include it.",
            )
        } else {
            emit(Event::ItemStart {
                run_id: run_id.clone(),
                index: i,
            });
            let live = Arc::new(Live::default());
            let done = AtomicBool::new(false);
            let outcome = std::thread::scope(|scope| {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(150));
                        if done.load(Ordering::Relaxed) {
                            break;
                        }
                        emit(Event::Progress {
                            run_id: run_id.clone(),
                            index: i,
                            freed: base_freed + live.freed.load(Ordering::Relaxed),
                            removed_files: base_removed + live.removed.load(Ordering::Relaxed),
                            current_file: live.current.lock().clone(),
                        });
                    }
                });
                let o = run_item(item, guard, bin, cancel, &live);
                done.store(true, Ordering::Relaxed);
                o
            });
            if item.action != ItemAction::RecycleBin {
                touched.push(PathBuf::from(&item.path));
            }
            outcome
        };
        if outcome.code == Some(Reason::Cancelled) {
            rec.lock().cancelled = true;
        }
        base_freed += outcome.freed;
        base_removed += outcome.removed_files;
        rec.lock().add(outcome.clone());
        emit(Event::ItemDone {
            run_id: run_id.clone(),
            outcome,
        });
    }
    rec.lock().finished_at = Some(now_ms());
    touched
}

fn run_item(
    item: &CleanItem,
    guard: &Guard,
    bin: &dyn Bin,
    cancel: &Arc<AtomicBool>,
    live: &Arc<Live>,
) -> ItemOutcome {
    let i = item.index;
    if item.action == ItemAction::RecycleBin {
        let before = bin.size().unwrap_or(0);
        return match bin.empty() {
            Ok(()) => {
                let freed = before.saturating_sub(bin.size().unwrap_or(0));
                live.freed
                    .fetch_add(freed, std::sync::atomic::Ordering::Relaxed);
                ItemOutcome {
                    freed,
                    ..outcome_of(i, Ok(Stats::default()))
                }
            }
            Err(e) => outcome_of(i, Err(e)),
        };
    }
    let path = Path::new(&item.path);
    if std::fs::symlink_metadata(path).is_err() {
        return skipped(i, Reason::NotFound, "Already gone: nothing to remove.");
    }
    let seed = Stats {
        cancel: Some(cancel.clone()),
        live: Some(live.clone()),
        ..Default::default()
    };
    let res = match item.action {
        ItemAction::Contents => {
            let min_age = item.min_age_hours.map(|h| Duration::from_secs(h * 3600));
            delete::delete_contents_with(guard, path, min_age, seed)
        }
        _ => delete::delete_path_with(guard, path, item.mode, seed),
    };
    outcome_of(i, res)
}

// ---------------------------------------------------------------- history

/// Where Roomy keeps its own files (history). `ROOMY_DATA_DIR` overrides it.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ROOMY_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("dev.lh3k.roomy")
}

pub fn history_dir() -> PathBuf {
    data_dir().join("history")
}

/// Runs kept in the history; older ones are removed.
const KEEP: usize = 500;

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn save(rec: &CleanRecord) -> Result<PathBuf, String> {
    save_in(&history_dir(), rec)
}

pub fn save_in(dir: &Path, rec: &CleanRecord) -> Result<PathBuf, String> {
    if !valid_id(&rec.id) {
        return Err("Bad history id.".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    let path = dir.join(format!("{}.json", rec.id));
    let tmp = dir.join(format!("{}.json.tmp", rec.id));
    let json = serde_json::to_vec_pretty(rec).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).map_err(|e| format!("Can't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("Can't write {}: {e}", path.display()))?;
    // Keep the newest runs only.
    let ids = ids_in(dir);
    for old in ids.iter().skip(KEEP) {
        let _ = std::fs::remove_file(dir.join(format!("{old}.json")));
    }
    Ok(path)
}

/// History ids, newest first.
fn ids_in(dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_suffix(".json")?.to_string();
            valid_id(&id).then_some(id)
        })
        .collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids
}

pub fn list(limit: usize) -> Vec<HistoryEntry> {
    list_in(&history_dir(), limit)
}

pub fn list_in(dir: &Path, limit: usize) -> Vec<HistoryEntry> {
    ids_in(dir)
        .into_iter()
        .filter_map(|id| load_in(dir, &id).ok())
        .take(limit)
        .map(|r| r.entry())
        .collect()
}

pub fn load(id: &str) -> Result<CleanRecord, String> {
    load_in(&history_dir(), id)
}

pub fn load_in(dir: &Path, id: &str) -> Result<CleanRecord, String> {
    if !valid_id(id) {
        return Err("No such clean in the history.".into());
    }
    let path = dir.join(format!("{id}.json"));
    let bytes = std::fs::read(&path).map_err(|_| "No such clean in the history.".to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{} is damaged: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suggest::{Item, Suggestion};
    use std::fs;

    struct FakeBin(parking_lot::Mutex<u64>);
    impl Bin for FakeBin {
        fn size(&self) -> Option<u64> {
            Some(*self.0.lock())
        }
        fn empty(&self) -> Result<(), String> {
            *self.0.lock() = 0;
            Ok(())
        }
    }

    fn sugg(id: &str, action: Action, paths: &[&Path]) -> Suggestion {
        Suggestion {
            id: id.into(),
            title: format!("Title {id}"),
            category: Category::Recommended,
            what: String::new(),
            why_safe: String::new(),
            effect: String::new(),
            note: None,
            action,
            delete_mode: Mode::Permanent,
            needs_admin: false,
            size: 0,
            files: 0,
            items: paths
                .iter()
                .map(|p| Item {
                    path: p.display().to_string(),
                    label: p.file_name().unwrap().to_string_lossy().into(),
                    size: 10,
                    files: 1,
                    mtime: 0,
                    default_selected: true,
                })
                .collect(),
            min_age_hours: None,
            settings_uri: None,
        }
    }

    fn sel(id: &str, p: &Path) -> Selection {
        Selection {
            suggestion_id: id.into(),
            path: p.display().to_string(),
        }
    }

    fn fill(dir: &Path, n: usize) {
        fs::create_dir_all(dir).unwrap();
        for i in 0..n {
            fs::write(dir.join(format!("f{i}.bin")), vec![7u8; 4096]).unwrap();
        }
    }

    fn run_all(items: Vec<CleanItem>, cancel_after: Option<usize>) -> (CleanRecord, Vec<Event>) {
        let rec = parking_lot::Mutex::new(CleanRecord::new(Source::Cli, items));
        let cancel = Arc::new(AtomicBool::new(false));
        let events = parking_lot::Mutex::new(Vec::new());
        let c2 = cancel.clone();
        run(
            &rec,
            &Guard::default(),
            &FakeBin(parking_lot::Mutex::new(500)),
            &cancel,
            &|e| {
                if let (Event::ItemDone { outcome, .. }, Some(n)) = (&e, cancel_after) {
                    if outcome.index + 1 == n {
                        c2.store(true, Ordering::Relaxed);
                    }
                }
                events.lock().push(e);
            },
        );
        (rec.into_inner(), events.into_inner())
    }

    #[test]
    fn plan_only_takes_suggested_items() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        let known = vec![
            sugg("temp", Action::Contents, &[&a]),
            sugg("guide", Action::Guide, &[&a]),
        ];
        let items = plan(
            &known,
            &[
                sel("temp", &a),
                sel("temp", &a),                  // duplicate
                sel("temp", &t.path().join("b")), // not suggested
                sel("nope", &a),                  // unknown suggestion
                sel("guide", &a),                 // only guided
            ],
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].index, 0);
        assert_eq!(items[0].action, ItemAction::Contents);
    }

    #[test]
    fn runs_items_in_order_with_events_and_totals() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        fill(&a, 3);
        fill(&b, 2);
        let known = vec![
            sugg("cache", Action::Contents, &[&a]),
            sugg("junk", Action::Whole, &[&b]),
            sugg(
                "recycle-bin",
                Action::RecycleBin,
                &[Path::new("recycle-bin")],
            ),
        ];
        let items = plan(
            &known,
            &[
                sel("cache", &a),
                sel("junk", &b),
                Selection {
                    suggestion_id: "recycle-bin".into(),
                    path: "recycle-bin".into(),
                },
            ],
        );
        let (rec, events) = run_all(items, None);
        assert!(a.exists() && fs::read_dir(&a).unwrap().next().is_none());
        assert!(!b.exists());
        let o: Vec<_> = rec.outcomes.iter().map(|o| o.clone().unwrap()).collect();
        assert!(o.iter().all(|o| o.status == ItemStatus::Removed));
        assert_eq!(o[0].removed_files, 3);
        assert_eq!(o[2].freed, 500);
        assert_eq!(rec.totals.removed, 3);
        assert!(rec.totals.freed >= 500);
        assert!(rec.finished_at.is_some() && !rec.cancelled);
        let kinds: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::ItemStart { .. } => Some("start"),
                Event::ItemDone { .. } => Some("done"),
                Event::Progress { .. } => None,
            })
            .collect();
        assert_eq!(kinds, ["start", "done", "start", "done", "start", "done"]);
    }

    #[test]
    fn cancel_stops_between_items_and_says_so() {
        let t = tempfile::tempdir().unwrap();
        let dirs: Vec<PathBuf> = (0..3).map(|i| t.path().join(format!("d{i}"))).collect();
        for d in &dirs {
            fill(d, 2);
        }
        let refs: Vec<&Path> = dirs.iter().map(|d| d.as_path()).collect();
        let known = vec![sugg("junk", Action::Whole, &refs)];
        let items = plan(
            &known,
            &dirs.iter().map(|d| sel("junk", d)).collect::<Vec<_>>(),
        );
        let (rec, _) = run_all(items, Some(1));
        let o: Vec<_> = rec.outcomes.iter().map(|o| o.clone().unwrap()).collect();
        assert_eq!(o[0].status, ItemStatus::Removed);
        for later in &o[1..] {
            assert_eq!(later.status, ItemStatus::Skipped);
            assert_eq!(later.code, Some(Reason::Cancelled));
        }
        assert!(!dirs[0].exists());
        // Untouched: nothing half-deleted.
        assert_eq!(fs::read_dir(&dirs[1]).unwrap().count(), 2);
        assert_eq!(fs::read_dir(&dirs[2]).unwrap().count(), 2);
        assert!(rec.cancelled);
        assert_eq!(rec.totals.skipped, 2);
    }

    #[test]
    fn cancel_inside_a_folder_reports_partial() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        fill(&a, 5);
        let mut st = Stats {
            cancel: Some(Arc::new(AtomicBool::new(true))),
            ..Default::default()
        };
        // Pre-cancelled: nothing at all is removed, and that's reported.
        st = delete::delete_contents_with(&Guard::default(), &a, None, st).unwrap();
        assert!(st.cancelled);
        assert_eq!(fs::read_dir(&a).unwrap().count(), 5);
        let o = outcome_of(0, Ok(st));
        assert_eq!(o.status, ItemStatus::Skipped);
        assert_eq!(o.code, Some(Reason::Cancelled));
        // Removed some before stopping: partial, never "removed".
        let o = outcome_of(
            0,
            Ok(Stats {
                removed: 2,
                cancelled: true,
                ..Default::default()
            }),
        );
        assert_eq!(o.status, ItemStatus::Partial);
        assert_eq!(o.code, Some(Reason::Cancelled));
    }

    #[test]
    fn gone_and_admin_items_are_skipped_with_reasons() {
        let t = tempfile::tempdir().unwrap();
        let gone = t.path().join("gone");
        let mut admin = sugg("admin", Action::Contents, &[t.path()]);
        admin.needs_admin = true;
        let known = vec![sugg("junk", Action::Whole, &[&gone]), admin];
        let items = plan(&known, &[sel("junk", &gone), sel("admin", t.path())]);
        let (rec, _) = run_all(items, None);
        let o: Vec<_> = rec.outcomes.iter().map(|o| o.clone().unwrap()).collect();
        assert_eq!(
            (o[0].status, o[0].code),
            (ItemStatus::Skipped, Some(Reason::NotFound))
        );
        assert_eq!(
            (o[1].status, o[1].code),
            (ItemStatus::Skipped, Some(Reason::NeedsAdmin))
        );
        assert!(t.path().exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_file_in_use_is_reported_as_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        fill(&a, 2);
        // Held open without delete sharing, like an app using it.
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(a.join("f0.bin"))
            .unwrap();
        let known = vec![sugg("cache", Action::Contents, &[&a])];
        let (rec, _) = run_all(plan(&known, &[sel("cache", &a)]), None);
        let o = rec.outcomes[0].clone().unwrap();
        assert_eq!(o.status, ItemStatus::Partial);
        assert_eq!(o.removed_files, 1);
        assert_eq!(o.failed_files, 1);
        assert_eq!(o.code, Some(Reason::InUse));
        assert_eq!(o.failures[0].code, Reason::InUse);
        assert!(o.failures[0].path.ends_with("f0.bin"));
    }

    #[test]
    fn recent_files_are_kept_and_counted_not_failed() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("a");
        fill(&a, 3);
        let mut s = sugg("temp", Action::Contents, &[&a]);
        s.min_age_hours = Some(24);
        let (rec, _) = run_all(plan(&[s], &[sel("temp", &a)]), None);
        let o = rec.outcomes[0].clone().unwrap();
        assert_eq!(o.status, ItemStatus::Removed);
        assert_eq!((o.removed_files, o.kept_recent, o.failed_files), (0, 3, 0));
        assert_eq!(fs::read_dir(&a).unwrap().count(), 3);
    }

    #[test]
    fn history_round_trip_newest_first_and_ids_are_safe() {
        let t = tempfile::tempdir().unwrap();
        let mut first = CleanRecord::new(Source::App, vec![]);
        first.id = "20261201-100000-0001".into();
        let mut second = CleanRecord::new(Source::Cli, vec![]);
        second.id = "20261201-110000-0002".into();
        save_in(t.path(), &first).unwrap();
        save_in(t.path(), &second).unwrap();
        let l = list_in(t.path(), 10);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].id, second.id);
        assert_eq!(l[0].source, Source::Cli);
        assert_eq!(load_in(t.path(), &first.id).unwrap().source, Source::App);
        assert!(load_in(t.path(), "..\\..\\secrets").is_err());
        assert!(load_in(t.path(), "../x").is_err());
    }

    #[test]
    fn skill_body_is_exactly_the_agent_prompt() {
        let md = skill_markdown();
        let (front, body) = md
            .strip_prefix(
                "---
",
            )
            .unwrap()
            .split_once(
                "
---

",
            )
            .unwrap();
        assert!(front.lines().any(|l| l == "name: roomy"));
        assert!(front.lines().any(|l| l.starts_with("description: ")));
        assert_eq!(body, AGENT_PROMPT);
        assert!(AGENT_PROMPT.contains("roomy-cli clean"));
    }

    #[test]
    fn ids_sort_by_time() {
        let a = new_id(1_796_000_000_000);
        let b = new_id(1_796_000_001_000);
        assert!(a < b, "{a} {b}");
        assert!(a.starts_with("2026"), "{a}");
        assert!(valid_id(&a));
    }
}
