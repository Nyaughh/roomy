//! `roomy-cli`: Roomy from the command line, on the same core as the app.
//! Every command prints readable text, or JSON with `--json`. `clean` is a
//! dry run unless `--yes` is given, and only ever acts on items Roomy itself
//! suggested.

use crate::clean::{self, CleanItem, CleanRecord, ItemAction, ItemStatus, Selection, Source};
use crate::suggest::{self, Category, Suggestion};
use crate::{catalog, fmt_bytes, scan, scan_core, storage, system, views, ScanData};
use clap::{Parser, Subcommand};
use serde::Serialize;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Exit codes.
const OK: i32 = 0;
const ERROR: i32 = 1;
const USAGE: i32 = 2;
const PARTIAL: i32 = 3;

#[derive(Parser)]
#[command(
    name = "roomy-cli",
    version,
    about = "Roomy from the command line: see what's using space and clean it safely.",
    after_help = "Every command takes --json for machine-readable output.\n\
                  `clean` is a dry run unless you pass --yes.\n\
                  Exit codes: 0 ok, 1 error, 2 bad usage, 3 clean finished with failures."
)]
struct Cli {
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Drives with total, used and free space.
    Drives,
    /// Scan a folder or drive: totals and the biggest items directly inside it.
    Scan {
        path: PathBuf,
        /// How many folders and files to list.
        #[arg(long, default_value_t = 15)]
        top: usize,
    },
    /// The biggest folders and files anywhere under a path.
    Biggest {
        path: PathBuf,
        /// Only files.
        #[arg(long, conflicts_with = "folders")]
        files: bool,
        /// Only folders.
        #[arg(long)]
        folders: bool,
        /// How many of each.
        #[arg(short = 'n', long = "limit", default_value_t = 20)]
        limit: usize,
        /// Deepest folder level to list (1 = directly inside the path).
        #[arg(long, default_value_t = 3)]
        depth: usize,
    },
    /// What Roomy suggests cleaning, and exactly what each suggestion removes.
    Suggest {
        /// Also find rebuildable project folders (node_modules, target, .venv, ...) under this path.
        #[arg(long)]
        projects: Option<PathBuf>,
    },
    /// Clean suggestions by id. A dry run unless --yes is given.
    Clean {
        /// Suggestion ids from `roomy-cli suggest` (e.g. user-temp npm-cache).
        #[arg(required = true)]
        ids: Vec<String>,
        /// Only these items (each must be a path `suggest` listed for one of the ids).
        #[arg(long = "path")]
        paths: Vec<String>,
        /// Where to look for project build folders (for the project-junk suggestion).
        #[arg(long)]
        projects: Option<PathBuf>,
        /// Really delete. Without it nothing is touched.
        #[arg(long)]
        yes: bool,
    },
    /// Past cleans, from the app and the CLI.
    History {
        #[command(subcommand)]
        what: Option<HistoryCmd>,
        /// How many to list.
        #[arg(short = 'n', long = "limit", default_value_t = 20)]
        limit: usize,
    },
    /// Print the prompt that teaches an AI agent to use roomy-cli safely.
    AgentPrompt,
    /// The agent skill (SKILL.md) built from the same prompt.
    Skill {
        #[command(subcommand)]
        what: SkillCmd,
    },
    /// Used by the Windows installer: add or remove a folder on the user PATH.
    #[command(hide = true)]
    InstallPath {
        #[arg(value_parser = ["add", "remove"])]
        action: String,
        dir: PathBuf,
    },
}

#[derive(Subcommand)]
enum HistoryCmd {
    /// One clean in full.
    Show { id: String },
    /// The folder the history is kept in.
    Path,
}

#[derive(Subcommand)]
enum SkillCmd {
    /// Write <dir>/roomy/SKILL.md (default dir: ~/.agents/skills).
    Install {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Print SKILL.md.
    Print,
}

/// Entry point for the `roomy-cli` binary; returns the exit code.
pub fn main() -> i32 {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            let code = if e.use_stderr() { USAGE } else { OK };
            let _ = e.print();
            return code;
        }
    };
    let json = cli.json;
    match run(cli) {
        Ok(code) => code,
        Err(Fail(code, msg)) => {
            if json {
                println!("{}", serde_json::json!({ "error": msg }));
            } else {
                eprintln!("roomy-cli: {msg}");
            }
            code
        }
    }
}

struct Fail(i32, String);

impl From<String> for Fail {
    fn from(s: String) -> Self {
        Fail(ERROR, s)
    }
}

fn print_json<T: Serialize>(v: &T) {
    println!(
        "{}",
        serde_json::to_string_pretty(v).unwrap_or_else(|_| "null".into())
    );
}

fn run(cli: Cli) -> Result<i32, Fail> {
    let json = cli.json;
    match cli.cmd {
        Cmd::Drives => drives(json),
        Cmd::Scan { path, top } => scan_cmd(&path, top, json),
        Cmd::Biggest {
            path,
            files,
            folders,
            limit,
            depth,
        } => biggest(&path, !folders, !files, limit, depth, json),
        Cmd::Suggest { projects } => suggest_cmd(projects.as_deref(), json),
        Cmd::Clean {
            ids,
            paths,
            projects,
            yes,
        } => clean_cmd(&ids, &paths, projects.as_deref(), yes, json),
        Cmd::History { what, limit } => history(what, limit, json),
        Cmd::AgentPrompt => {
            if json {
                print_json(&serde_json::json!({ "prompt": clean::AGENT_PROMPT }));
            } else {
                print!("{}", clean::AGENT_PROMPT);
            }
            Ok(OK)
        }
        Cmd::Skill { what } => skill(what, json),
        Cmd::InstallPath { action, dir } => {
            user_path::set(&dir, action == "add").map_err(|e| Fail(ERROR, e))?;
            Ok(OK)
        }
    }
}

fn drives(json: bool) -> Result<i32, Fail> {
    let vols = system::list_volumes();
    if json {
        print_json(&vols);
        return Ok(OK);
    }
    for v in &vols {
        let used = v.total.saturating_sub(v.free);
        println!(
            "{:<6} {:<24} {:>10} used of {:>10}  {:>10} free  {}{}",
            v.path,
            v.label,
            fmt_bytes(used),
            fmt_bytes(v.total),
            fmt_bytes(v.free),
            v.fs,
            if v.is_system { "  (system)" } else { "" }
        );
    }
    Ok(OK)
}

/// Scan with a quiet progress line on stderr when it's a terminal.
fn scan_path(path: &Path, json: bool) -> Result<ScanData, Fail> {
    let md = std::fs::metadata(path)
        .map_err(|e| Fail(ERROR, format!("Can't open {}: {e}", path.display())))?;
    if !md.is_dir() {
        return Err(Fail(
            USAGE,
            format!("{} isn't a folder or drive.", path.display()),
        ));
    }
    let root = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let progress = Arc::new(scan::Progress::default());
    let done = Arc::new(AtomicBool::new(false));
    let show = !json && std::io::stderr().is_terminal();
    let ticker = show.then(|| {
        let (p, d) = (progress.clone(), done.clone());
        std::thread::spawn(move || {
            while !d.load(Ordering::Relaxed) {
                eprint!(
                    "\rScanning… {} files, {}   ",
                    p.files.load(Ordering::Relaxed),
                    fmt_bytes(p.bytes.load(Ordering::Relaxed))
                );
                std::thread::sleep(Duration::from_millis(200));
            }
            eprint!("\r{:60}\r", "");
        })
    });
    let pool = scan::scan_pool();
    let data = scan_core(&pool, root, Arc::new(AtomicBool::new(false)), progress);
    done.store(true, Ordering::Relaxed);
    if let Some(t) = ticker {
        let _ = t.join();
    }
    data.ok_or_else(|| Fail(ERROR, "The scan didn't finish.".into()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    path: String,
    name: String,
    kind: &'static str,
    size: u64,
    files: u32,
}

fn entry(d: &ScanData, id: u32) -> Entry {
    let n = &d.tree.nodes[id as usize];
    Entry {
        path: if d.tree.is_pseudo(id) {
            String::new()
        } else {
            d.tree.path(id).to_string_lossy().into_owned()
        },
        name: d.tree.name(id).to_string(),
        kind: views::kind_name(n.kind),
        size: n.size,
        files: n.files,
    }
}

fn print_entries(title: &str, items: &[Entry]) {
    if items.is_empty() {
        return;
    }
    println!("\n{title}");
    for e in items {
        let what = if e.path.is_empty() { &e.name } else { &e.path };
        println!("  {:>10}  {what}", fmt_bytes(e.size));
    }
}

fn scan_cmd(path: &Path, top: usize, json: bool) -> Result<i32, Fail> {
    let d = scan_path(path, json)?;
    let kids = d.tree.sorted_children(0);
    let (mut folders, mut files) = (Vec::new(), Vec::new());
    for id in kids {
        let e = entry(&d, id);
        if e.kind == "file" {
            if files.len() < top {
                files.push(e);
            }
        } else if folders.len() < top {
            folders.push(e);
        }
    }
    if json {
        print_json(&serde_json::json!({
            "summary": d.summary, "folders": folders, "files": files,
        }));
        return Ok(OK);
    }
    let s = &d.summary;
    println!("{}", s.root_path);
    println!(
        "  {} in {} files and {} folders (scanned in {:.1} s)",
        fmt_bytes(s.scanned_bytes),
        s.files,
        s.dirs,
        s.elapsed_ms as f64 / 1000.0
    );
    if let (Some(total), Some(free)) = (s.volume_total, s.volume_free) {
        println!(
            "  Drive: {} used of {}, {} free",
            fmt_bytes(total - free),
            fmt_bytes(total),
            fmt_bytes(free)
        );
    }
    if s.denied_dirs > 0 {
        println!(
            "  {} folders couldn't be opened (no permission).",
            s.denied_dirs
        );
    }
    print_entries("Biggest folders", &folders);
    print_entries("Biggest files", &files);
    Ok(OK)
}

fn biggest(
    path: &Path,
    want_folders: bool,
    want_files: bool,
    limit: usize,
    depth: usize,
    json: bool,
) -> Result<i32, Fail> {
    let d = scan_path(path, json)?;
    let mut folders = Vec::new();
    if want_folders {
        // Breadth-first down to `depth`, real folders only.
        let mut ids = Vec::new();
        let mut level = vec![0u32];
        for _ in 0..depth.max(1) {
            let mut next = Vec::new();
            for id in level {
                for c in d.tree.children(id) {
                    let n = &d.tree.nodes[c as usize];
                    if n.kind == crate::tree::KIND_DIR && !d.tree.is_pseudo(c) {
                        ids.push(c);
                        next.push(c);
                    }
                }
            }
            level = next;
        }
        ids.sort_unstable_by_key(|&id| std::cmp::Reverse(d.tree.nodes[id as usize].size));
        folders = ids
            .into_iter()
            .take(limit)
            .map(|id| entry(&d, id))
            .collect();
    }
    let files: Vec<Entry> = if want_files {
        views::largest_files(&d.tree, limit)
            .into_iter()
            .map(|f| entry(&d, f.node.id))
            .collect()
    } else {
        Vec::new()
    };
    if json {
        print_json(
            &serde_json::json!({ "root": d.summary.root_path, "folders": folders, "files": files }),
        );
    } else {
        println!("{}", d.summary.root_path);
        print_entries("Biggest folders", &folders);
        print_entries("Biggest files", &files);
    }
    Ok(OK)
}

/// Everything Roomy suggests, plus project build folders under `projects`.
fn suggestions(projects: Option<&Path>, json: bool) -> Result<Vec<Suggestion>, Fail> {
    let mut list = suggest::compute(system::is_elevated());
    if let Some(p) = projects {
        let d = scan_path(p, json)?;
        let s = storage::attribute(
            &d.tree,
            &catalog::load(),
            &storage::Env::system(),
            d.summary.is_volume,
        );
        if let Some(j) = suggest::project_junk_from(&s.entities, &d.tree) {
            list.push(j);
        }
    }
    Ok(list)
}

fn action_text(a: ItemAction, min_age: Option<u64>) -> String {
    let base = match a {
        ItemAction::Contents => "empty the folder",
        ItemAction::Whole => "remove it",
        ItemAction::RecycleBin => "empty the Recycle Bin / Trash",
    };
    match min_age {
        Some(h) if a == ItemAction::Contents => {
            format!("{base}, keeping files from the last {h} h")
        }
        _ => base.to_string(),
    }
}

fn suggest_cmd(projects: Option<&Path>, json: bool) -> Result<i32, Fail> {
    let list = suggestions(projects, json)?;
    if json {
        print_json(&list);
        return Ok(OK);
    }
    if list.is_empty() {
        println!("Nothing obvious to clean right now.");
        return Ok(OK);
    }
    for s in &list {
        let cat = match s.category {
            Category::Recommended => "safe to clean",
            Category::Developer => "developer cache",
            Category::Review => "your files: review first",
        };
        println!("\n{}  [{}]  {}  ({cat})", s.id, s.title, fmt_bytes(s.size));
        println!("  {}", s.what);
        if s.action == suggest::Action::Guide {
            println!("  Done by the system's own cleanup tool; roomy-cli can't clean it.");
        }
        if s.needs_admin {
            println!("  Needs administrator rights.");
        }
        for i in &s.items {
            println!("  {:>10}  {}", fmt_bytes(i.size), i.path);
        }
    }
    println!(
        "\nPreview a clean with: roomy-cli clean <id>...   (nothing is deleted without --yes)"
    );
    Ok(OK)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DryRun<'a> {
    dry_run: bool,
    items: &'a [CleanItem],
    total_bytes: u64,
}

fn clean_cmd(
    ids: &[String],
    paths: &[String],
    projects: Option<&Path>,
    yes: bool,
    json: bool,
) -> Result<i32, Fail> {
    let known = suggestions(projects, json)?;
    for id in ids {
        if !known.iter().any(|s| &s.id == id) {
            let valid: Vec<&str> = known.iter().map(|s| s.id.as_str()).collect();
            let hint = if id == "project-junk" && projects.is_none() {
                " (project build folders need --projects <path>)"
            } else {
                ""
            };
            return Err(Fail(
                USAGE,
                format!(
                    "No suggestion \"{id}\" right now{hint}. Current ids: {}",
                    valid.join(", ")
                ),
            ));
        }
    }
    let chosen: Vec<&Suggestion> = known.iter().filter(|s| ids.contains(&s.id)).collect();
    let mut selections = Vec::new();
    for s in &chosen {
        for i in &s.items {
            if paths.is_empty() || paths.iter().any(|p| same_path(p, &i.path)) {
                selections.push(Selection {
                    suggestion_id: s.id.clone(),
                    path: i.path.clone(),
                });
            }
        }
    }
    for p in paths {
        if !chosen
            .iter()
            .any(|s| s.items.iter().any(|i| same_path(p, &i.path)))
        {
            return Err(Fail(
                USAGE,
                format!(
                    "{p} isn't one of the items of {}. See `roomy-cli suggest`.",
                    ids.join(", ")
                ),
            ));
        }
    }
    // The user's own files are only cleaned one named item at a time.
    if yes && paths.is_empty() {
        if let Some(s) = chosen.iter().find(|s| s.category == Category::Review) {
            return Err(Fail(
                USAGE,
                format!(
                    "\"{}\" holds your own files: name each item to remove with --path (see the dry run).",
                    s.id
                ),
            ));
        }
    }
    let items = clean::plan(&known, &selections);
    if items.is_empty() {
        return Err(Fail(ERROR, "Nothing to clean for those ids.".into()));
    }
    let total: u64 = items.iter().map(|i| i.size).sum();
    if !yes {
        if json {
            print_json(&DryRun {
                dry_run: true,
                items: &items,
                total_bytes: total,
            });
        } else {
            println!("Dry run: nothing has been deleted.");
            for i in &items {
                println!(
                    "{:>3}. {}  {}  {}  ({}){}",
                    i.index + 1,
                    i.title,
                    i.path,
                    fmt_bytes(i.size),
                    action_text(i.action, i.min_age_hours),
                    if i.needs_admin {
                        "  [needs administrator: will be skipped]"
                    } else {
                        ""
                    }
                );
            }
            println!(
                "Would free up to {}. Run again with --yes to clean.",
                fmt_bytes(total)
            );
        }
        return Ok(OK);
    }

    // Ctrl+C stops between items (never in the middle of one).
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let c = cancel.clone();
        let _ = ctrlc::set_handler(move || {
            if c.swap(true, Ordering::SeqCst) {
                std::process::exit(130);
            }
            eprintln!("\nStopping after the current item… (Ctrl+C again to quit now)");
        });
    }
    let rec = parking_lot::Mutex::new(CleanRecord::new(Source::Cli, items));
    let n = rec.lock().items.len();
    let guard = crate::safety::Guard::system();
    let show = !json;
    let names: Vec<(String, String)> = rec
        .lock()
        .items
        .iter()
        .map(|i| (i.title.clone(), i.path.clone()))
        .collect();
    clean::run(&rec, &guard, &clean::SystemBin, &cancel, &|e| {
        if !show {
            return;
        }
        match e {
            clean::Event::ItemStart { index, .. } => {
                eprintln!("[{}/{n}] {}  {}", index + 1, names[index].0, names[index].1);
            }
            clean::Event::ItemDone { outcome: o, .. } => {
                let what = match o.status {
                    ItemStatus::Removed => format!("removed, {} freed", fmt_bytes(o.freed)),
                    ItemStatus::Partial => format!("partly removed, {} freed", fmt_bytes(o.freed)),
                    ItemStatus::Skipped => "skipped".into(),
                    ItemStatus::Failed => "failed".into(),
                };
                let why = o
                    .reason
                    .as_deref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default();
                let kept = if o.kept_recent > 0 {
                    format!(" ({} recent files kept)", o.kept_recent)
                } else {
                    String::new()
                };
                eprintln!("      {what}{kept}{why}");
            }
            clean::Event::Progress { .. } => {}
        }
        let _ = std::io::stderr().flush();
    });
    let record = rec.into_inner();
    let saved = if system::is_elevated() {
        None
    } else {
        clean::save(&record).ok()
    };
    let t = &record.totals;
    if json {
        print_json(&record);
    } else {
        println!(
            "{} freed. {} removed, {} partly, {} skipped, {} failed{}.",
            fmt_bytes(t.freed),
            t.removed,
            t.partial,
            t.skipped,
            t.failed,
            if record.cancelled { " (cancelled)" } else { "" }
        );
        for (item, o) in record.items.iter().zip(&record.outcomes) {
            if let Some(o) = o {
                if o.status != ItemStatus::Removed {
                    for f in &o.failures {
                        let p = if f.path.is_empty() {
                            &item.path
                        } else {
                            &f.path
                        };
                        println!("  {p}: {}", f.message);
                    }
                }
            }
        }
        match saved {
            Some(_) => println!(
                "Saved to the history as {} (roomy-cli history show {}).",
                record.id, record.id
            ),
            None => println!("Not saved to the history (running as administrator)."),
        }
    }
    Ok(if t.failed > 0 || t.partial > 0 {
        PARTIAL
    } else {
        OK
    })
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let abs = std::path::absolute(s)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| s.to_string());
        let s = abs.trim_end_matches(['\\', '/']);
        if cfg!(windows) {
            s.replace('/', "\\").to_lowercase()
        } else {
            s.to_string()
        }
    };
    norm(a) == norm(b)
}

fn history(what: Option<HistoryCmd>, limit: usize, json: bool) -> Result<i32, Fail> {
    match what {
        Some(HistoryCmd::Path) => {
            let p = clean::history_dir();
            if json {
                print_json(&serde_json::json!({ "path": p }));
            } else {
                println!("{}", p.display());
            }
        }
        Some(HistoryCmd::Show { id }) => {
            let r = clean::load(&id).map_err(|e| Fail(USAGE, e))?;
            if json {
                print_json(&r);
            } else {
                println!(
                    "{}  {}  {} freed{}",
                    r.id,
                    if r.source == Source::Cli {
                        "cli"
                    } else {
                        "app"
                    },
                    fmt_bytes(r.totals.freed),
                    if r.cancelled { "  (cancelled)" } else { "" }
                );
                for (i, o) in r.items.iter().zip(&r.outcomes) {
                    let (status, freed, why) = match o {
                        Some(o) => (
                            format!("{:?}", o.status).to_lowercase(),
                            fmt_bytes(o.freed),
                            o.reason.clone().unwrap_or_default(),
                        ),
                        None => ("not reached".into(), String::new(), String::new()),
                    };
                    println!("  {status:<8} {freed:>10}  {}  {}  {why}", i.title, i.path);
                }
            }
        }
        None => {
            let list = clean::list(limit);
            if json {
                print_json(&list);
            } else if list.is_empty() {
                println!("No cleans yet.");
            } else {
                for e in &list {
                    println!(
                        "{}  {:<3}  {:>10} freed  {} items{}  {}",
                        e.id,
                        if e.source == Source::Cli {
                            "cli"
                        } else {
                            "app"
                        },
                        fmt_bytes(e.totals.freed),
                        e.totals.items,
                        if e.cancelled { " (cancelled)" } else { "" },
                        e.titles.join(", ")
                    );
                }
            }
        }
    }
    Ok(OK)
}

fn skill(what: SkillCmd, json: bool) -> Result<i32, Fail> {
    match what {
        SkillCmd::Print => print!("{}", clean::skill_markdown()),
        SkillCmd::Install { dir } => {
            let file = install_skill(dir).map_err(|e| Fail(ERROR, e))?;
            if json {
                print_json(&serde_json::json!({ "path": file }));
            } else {
                println!("Wrote {}", file.display());
            }
        }
    }
    Ok(OK)
}

/// Write `<dir>/roomy/SKILL.md` (default dir: ~/.agents/skills). Used by
/// `roomy-cli skill install` and the app's "Install skill".
pub fn install_skill(dir: Option<PathBuf>) -> Result<PathBuf, String> {
    let base = match dir {
        Some(d) => d,
        None => dirs::home_dir()
            .ok_or("Can't find your home folder.")?
            .join(".agents")
            .join("skills"),
    };
    let folder = base.join("roomy");
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("Can't create {}: {e}", folder.display()))?;
    let file = folder.join("SKILL.md");
    std::fs::write(&file, clean::skill_markdown())
        .map_err(|e| format!("Can't write {}: {e}", file.display()))?;
    Ok(file)
}

/// Where roomy-cli is for this install, and whether a new terminal finds it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliStatus {
    /// The CLI next to the running app.
    pub path: String,
    pub exists: bool,
    /// Its folder is on PATH (the user PATH in the registry on Windows,
    /// which a new terminal picks up; a link in /usr/local/bin or
    /// ~/.local/bin elsewhere).
    pub on_path: bool,
}

pub fn status() -> CliStatus {
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let path = dir.join(if cfg!(windows) {
        "roomy-cli.exe"
    } else {
        "roomy-cli"
    });
    let on_path = if cfg!(windows) {
        user_path::contains(&dir)
    } else {
        let mut links = vec![PathBuf::from("/usr/local/bin/roomy-cli")];
        if let Some(h) = dirs::home_dir() {
            links.push(h.join(".local/bin/roomy-cli"));
        }
        links.iter().any(|l| {
            std::fs::canonicalize(l).ok() == std::fs::canonicalize(&path).ok() && l.exists()
        })
    };
    CliStatus {
        exists: path.is_file(),
        path: path.to_string_lossy().into_owned(),
        on_path,
    }
}

mod user_path {
    use std::path::Path;

    /// `list` with `dir` added at the end or removed (case-insensitively,
    /// ignoring a trailing slash); None if nothing changes.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn edited(list: &str, dir: &str, add: bool) -> Option<String> {
        let norm = |s: &str| s.trim().trim_end_matches(['\\', '/']).to_lowercase();
        let want = norm(dir);
        let parts: Vec<&str> = list.split(';').filter(|p| !p.trim().is_empty()).collect();
        let present = parts.iter().any(|p| norm(p) == want);
        match (add, present) {
            (true, true) | (false, false) => None,
            (true, false) => {
                let mut v = parts.clone();
                v.push(dir.trim_end_matches(['\\', '/']));
                Some(v.join(";"))
            }
            (false, true) => Some(
                parts
                    .into_iter()
                    .filter(|p| norm(p) != want)
                    .collect::<Vec<_>>()
                    .join(";"),
            ),
        }
    }

    #[cfg(windows)]
    pub fn set(dir: &Path, add: bool) -> Result<(), String> {
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
        };
        let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let dir = dir.to_string_lossy().into_owned();
        unsafe {
            let mut key: HKEY = std::ptr::null_mut();
            let sub = w("Environment");
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                sub.as_ptr(),
                0,
                KEY_READ | KEY_WRITE,
                &mut key,
            ) != ERROR_SUCCESS
            {
                return Err("Can't open the user environment.".into());
            }
            let name = w("Path");
            let (mut ty, mut len) = (0u32, 0u32);
            let r = RegQueryValueExW(
                key,
                name.as_ptr(),
                std::ptr::null(),
                &mut ty,
                std::ptr::null_mut(),
                &mut len,
            );
            let current = if r == ERROR_FILE_NOT_FOUND {
                ty = REG_EXPAND_SZ;
                String::new()
            } else if r == ERROR_SUCCESS && (ty == REG_SZ || ty == REG_EXPAND_SZ) {
                let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
                let mut blen = (buf.len() * 2) as u32;
                if RegQueryValueExW(
                    key,
                    name.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    buf.as_mut_ptr().cast(),
                    &mut blen,
                ) != ERROR_SUCCESS
                {
                    RegCloseKey(key);
                    return Err("Can't read the user PATH.".into());
                }
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                String::from_utf16_lossy(&buf[..end])
            } else {
                RegCloseKey(key);
                return Err("The user PATH has an unexpected format; left it alone.".into());
            };
            let Some(next) = edited(&current, &dir, add) else {
                RegCloseKey(key);
                return Ok(());
            };
            let data = w(&next);
            let r = RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                ty,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            );
            RegCloseKey(key);
            if r != ERROR_SUCCESS {
                return Err("Can't update the user PATH.".into());
            }
            // Tell running programs (Explorer, new terminals) about it.
            let env = w("Environment");
            let mut res = 0usize;
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                env.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                2000,
                &mut res,
            );
        }
        Ok(())
    }

    /// Is `dir` on the user PATH a new terminal would get?
    #[cfg(windows)]
    pub fn contains(dir: &Path) -> bool {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::*;
        let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (sub, name) = (w("Environment"), w("Path"));
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        let mut len = 0u32;
        let value = unsafe {
            if RegGetValueW(
                HKEY_CURRENT_USER,
                sub.as_ptr(),
                name.as_ptr(),
                flags,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut len,
            ) != ERROR_SUCCESS
            {
                return false;
            }
            let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
            let mut blen = (buf.len() * 2) as u32;
            if RegGetValueW(
                HKEY_CURRENT_USER,
                sub.as_ptr(),
                name.as_ptr(),
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut blen,
            ) != ERROR_SUCCESS
            {
                return false;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        };
        edited(&value, &dir.to_string_lossy(), true).is_none()
    }

    #[cfg(not(windows))]
    pub fn contains(_dir: &Path) -> bool {
        false
    }

    #[cfg(not(windows))]
    pub fn set(_dir: &Path, _add: bool) -> Result<(), String> {
        Err("Only used by the Windows installer.".into())
    }

    #[cfg(test)]
    mod tests {
        use super::edited;

        #[test]
        fn adds_once_and_removes_cleanly() {
            let base = r"C:\Windows;C:\Tools\";
            let added = edited(base, r"C:\Users\me\AppData\Local\Roomy", true).unwrap();
            assert_eq!(
                added,
                r"C:\Windows;C:\Tools\;C:\Users\me\AppData\Local\Roomy"
            );
            assert_eq!(
                edited(&added, r"c:\users\ME\appdata\local\roomy\", true),
                None
            );
            assert_eq!(
                edited(&added, r"C:\Users\me\AppData\Local\Roomy", false).unwrap(),
                base
            );
            assert_eq!(edited(base, r"C:\Nope", false), None);
            assert_eq!(edited("", r"C:\R", true).unwrap(), r"C:\R");
            assert_eq!(edited(r"C:\A;;C:\R;", r"C:\R", false).unwrap(), r"C:\A");
        }
    }
}
