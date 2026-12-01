# Roomy

Make room on your disk. Roomy is a fast, friendly desktop storage analyzer and cleaner:
see every byte on your drive, nothing hidden, and clear space with safe, suggested cleanups.

- `app/` — the desktop app (Tauri 2, Rust scanner, React UI)
- `web/` — the landing and download site (roomy.lh3k.dev)

## Website

The site in `web/` is a static Astro build. Run `pnpm install && pnpm dev` inside `web/`. To deploy on Vercel,
set the project's Root Directory to `web`. See [`web/README.md`](web/README.md).

## Desktop app (`app/`)

Roomy is a [Tauri 2](https://tauri.app) app: a Rust backend (parallel scanner, cleanup engine) and a React + TypeScript UI built with Vite.

### What it does

- **Scan** a whole drive or any folder with a parallel Rust walker, with live progress. On Windows it lists each directory with one `GetFileInformationByHandleEx` call per batch, so it never opens individual files.
- **Storage, like your phone's:** the home view after a scan lists the actual things on the drive with their sizes: Apps, Games, Projects, Media, Documents, Downloads, System, Caches & temp and Other. Every byte is counted once and the categories add up to the drive's used space.
  - Apps come from the Windows uninstall registry, Microsoft Store packages and Unreal Engine installs, and each app includes its AppData/ProgramData folders, split into app, data and cache.
  - Games come from Steam, Epic, GOG, Ubisoft, Xbox and known publishers.
  - Projects are detected by `.git`/`package.json`/`Cargo.toml`/…, each with its reclaimable build and dependency size.
  - Everything comes from the same single scan: the catalog of installed apps is read from the registry and launcher manifests, never from a second walk.
  - Apps and games show their real icons: on Windows from the uninstall entry's `DisplayIcon`, the app's main `.exe`, its Microsoft Store package logo or an Xbox game's `MicrosoftGame.config` logo; GOG and Epic games from their launcher `.ico` files; Steam games from Steam's local library art; on macOS the `.app` bundle's icon as Finder draws it. Icons are read lazily for the rows on screen, off the UI thread, only from local paths, and cached in memory and on disk (in Roomy's local app-data folder, `icons/`; memory only when Roomy runs as administrator). The scan itself never touches them. Icons show on their own at text size, with no tile behind them; without one, the row shows the app's initial or a generic glyph, also without a box.
  - Actions: open a location in Explorer or in the map, clear an app's cache, clean a project's build/deps, and uninstall through the app's own uninstaller (on macOS Roomy shows the app in the Finder; it never deletes an installed app's files itself).
- **Nothing hidden:** for drives, Roomy compares what it found with the space Windows/macOS reports as used. It shows the difference as its own "System & unreadable space" block (NTFS file table, restore points, reserved storage, folders it couldn't open) instead of leaving it out.
- **Correct counting:** hard links are counted once. Junctions, symlinks and mount points are shown but never followed, so nothing is counted twice and loops are impossible.
- **Explore** with a treemap you can click into, breadcrumbs and a sorted, virtualized list. It also has a file-type breakdown and the largest files.
- **Suggestions:** temp files, the Recycle Bin, browser and app caches, crash dumps, thumbnail and shader caches, Windows Update downloads and package-manager caches. Project `node_modules`/`target` folders and duplicate large files are opt-in and never pre-selected. Every suggestion says what it is, why it's safe and what happens if you remove it. A review screen lists everything before any cleanup.
- **Cleaning you can follow:**
  - Before: the review lists exactly what will be removed, with each item's path, size, file count and what happens to it.
  - During: the current item, a count like "12 of 30", the space freed so far, and a running list of what was removed, skipped or failed, each with its reason (in use, no permission, recent files kept, …). Cancel stops after the current item, and an item is never reported as finished when it was only half done.
  - After: a summary to review. Every clean, from the app or `roomy-cli`, is kept in a clean history you can reopen later, with a button that opens its folder.
- **Numbers that stay current:** free and used space update live. Roomy follows changes on disk (one native watch on Windows and macOS) and rescans only the affected folders. Files Roomy already counts are updated exactly; something new in a big folder is measured and kept until it adds up. A folder is only marked "out of date" when the numbers would really move (about 100 MB or 5%, or any real addition in your own folders such as Downloads, Documents, Desktop, projects and installed apps); system churn in Windows, ProgramData and AppData is never flagged and is recounted quietly in the background. **Refresh this folder** counts one again (with progress), and the header shows when the data was last updated. On Linux only free space is live; refresh folders by hand.
- **Clean anything:** delete from any view. Items go to the Recycle Bin/Trash by default; permanent delete is a separate, confirmed action. After a cleanup the tree updates in place, with no full rescan.
- **Updates:** Roomy checks GitHub Releases quietly once per launch (and whenever you press the update button next to the theme toggle). When there's a new version it shows one small "Update available" card with the version; nothing is downloaded until you choose *Update and restart*. *Not now* hides that version until you check by hand. Updates are signed and verified before they're installed.
- **Safety rails:** system folders are hard-blocked (Windows, Program Files roots, your profile root, registry hives, drive roots, …). Deletes never follow junctions or symlinks.
- **Command line and agents:** `roomy-cli` does the same scans, suggestions and cleanups from a terminal, with `--json` on every command, and **Copy for agents** hands Claude, ChatGPT, Codex or any other agent a prompt that teaches it to use the CLI safely. Both live under **CLI & agents** at the bottom of the app's sidebar (also on the start screen). See [Command line](#command-line-roomy-cli) and [For AI agents](#for-ai-agents).

### Command line (`roomy-cli`)

`roomy-cli` is Roomy's command-line tool. It runs the same Rust core as the app (scanner, suggestions, cleanup engine and safety rails), so a clean from the terminal behaves exactly like one from the app and shows up in the same history.

#### Where it lives

In the app, **CLI & agents** (bottom of the sidebar) shows where `roomy-cli` is and whether a new terminal finds it, with the key commands ready to copy.

- **Windows:** `roomy-cli.exe` sits next to the app in its install folder (`%LOCALAPPDATA%\Roomy` with `Roomy-setup-x64.exe`), and the installer adds that folder to your user `PATH`. Open a new terminal after installing.
- **macOS:** `/Applications/Roomy.app/Contents/MacOS/roomy-cli`. The one-line installer (`curl -fsSL https://roomy.lh3k.dev/install.sh | bash`) links it as `/usr/local/bin/roomy-cli`, asking for your password if that folder needs it. Without a terminal to ask in or without admin rights, it links `~/.local/bin/roomy-cli` instead and prints the command to finish by hand. If you installed from the `.dmg`, link it yourself:

  ```sh
  sudo mkdir -p /usr/local/bin && sudo ln -sfn /Applications/Roomy.app/Contents/MacOS/roomy-cli /usr/local/bin/roomy-cli
  ```

#### Commands

| Command | What it does |
|---|---|
| `roomy-cli drives` | Drives with total, used and free space. |
| `roomy-cli scan <path> [--top N]` | Scans a folder or drive: totals and the biggest items directly inside it (`--top`: how many folders and files to list, default 15). |
| `roomy-cli biggest <path> [--files] [--folders] [-n N] [--depth D]` | The biggest folders and files anywhere under a path. `--files` or `--folders` lists only that kind; `-n`/`--limit` is how many of each (default 20); `--depth` is the deepest folder level to list (1 = directly inside the path, default 3). |
| `roomy-cli suggest [--projects <path>]` | What Roomy suggests cleaning, and exactly what each suggestion removes. `--projects` also finds rebuildable project folders (`node_modules`, `target`, `.venv`, …) under that path. |
| `roomy-cli clean <id>... [--path <p>]... [--projects <path>] [--yes]` | Cleans suggestions by id. **A dry run unless you add `--yes`.** `--path` limits it to specific items (each must be a path `suggest` listed for one of the ids); `--projects` says where to look for the `project-junk` suggestion. |
| `roomy-cli history [-n N]` | Past cleans, from the app and the CLI (`-n`/`--limit`, default 20). |
| `roomy-cli history show <id>` | One clean in full: every item, what was freed and every failure with its reason. |
| `roomy-cli history path` | The folder the history is kept in. |
| `roomy-cli agent-prompt` | Prints the prompt that teaches an AI agent to use `roomy-cli` safely (see [For AI agents](#for-ai-agents)). |
| `roomy-cli skill install [--dir <dir>]` | Writes `<dir>/roomy/SKILL.md` (default dir: `~/.agents/skills`). |
| `roomy-cli skill print` | Prints that `SKILL.md`. |

Every command takes `--json`. `roomy-cli --help` and `roomy-cli <command> --help` list all options; `roomy-cli --version` prints the version.

Suggestion ids come from `roomy-cli suggest` and depend on what's on the machine, for example `user-temp`, `npm-cache`, `cargo-cache`, `crash-dumps`, `recycle-bin` and `project-junk` (the last one needs `--projects <path>`).

```sh
roomy-cli drives                                  # how full is each drive?
roomy-cli scan ~/Downloads --top 10               # the 10 biggest things in Downloads
roomy-cli biggest ~ --files -n 20                 # the 20 biggest files in your home folder
roomy-cli suggest --projects ~/code               # what could go, including build folders under ~/code
roomy-cli clean user-temp npm-cache               # dry run: lists every item and its size, deletes nothing
roomy-cli clean user-temp npm-cache --yes         # the same clean, for real
roomy-cli clean project-junk --projects ~/code --path ~/code/demo-app/node_modules --yes
roomy-cli history -n 5                            # the last five cleans
roomy-cli history show 20261201-104512-ab12       # one of them in full
```

#### JSON output

With `--json`, a command prints JSON instead of text, in the same camelCase shapes the app uses. A dry run, `roomy-cli clean project-junk --projects ~/code --json` (one item shown):

```json
{
  "dryRun": true,
  "items": [
    {
      "index": 0,
      "suggestionId": "project-junk",
      "title": "Project build folders",
      "category": "review",
      "label": "app1 · Node.js packages",
      "path": "/Users/me/code/app1/node_modules",
      "size": 11001856,
      "files": 1,
      "action": "whole",
      "mode": "permanent",
      "minAgeHours": null,
      "needsAdmin": false
    }
  ],
  "totalBytes": 11001856
}
```

`history show <id> --json` returns the full record of a clean: each item with its outcome (`status` of `removed`, `partial`, `skipped` or `failed`, bytes `freed`, and `failures` with a `code` such as `in-use`, `permission` or `recent` and a readable `message`), plus the run's totals.

Exit codes: `0` ok, `1` error, `2` bad usage, `3` the clean finished with failures.

#### Safety model

- **Dry run by default.** `roomy-cli clean` without `--yes` lists exactly what would be removed (each item, its size and how it would be removed) and touches nothing.
- **Only suggested items.** `clean` takes suggestion ids from `roomy-cli suggest`, and every `--path` must be one of the paths `suggest` listed. It never deletes an arbitrary path you hand it.
- **Your own files need names.** For `project-junk` (project build folders, the "review" category), `--yes` is refused unless you name each item with `--path`.
- **Stopping is safe.** Ctrl+C during a real clean stops after the current item; a second Ctrl+C quits.
- **The app's safety rails.** System folders stay blocked, links and junctions are never followed, and files newer than a suggestion's age limit are kept.
- **History.** Cleans from the app and the CLI share one history, with what was removed, the space freed and every failure with its reason: `roomy-cli history`, `history show <id>`, `history path`. Nothing is saved while Roomy runs as administrator. Set `ROOMY_DATA_DIR` to keep Roomy's data (including the history) in another folder.

### For AI agents

Roomy has one prompt for AI agents, kept in [`app/src/agent-prompt.md`](app/src/agent-prompt.md). Pasted as-is into Claude, ChatGPT, Codex or any other agent, it explains the `roomy-cli` commands and the rules: dry-run first, show you the list, and delete only with your approval.

- **Copy for agents:** in the app under **CLI & agents** (bottom of the sidebar), and on [roomy.lh3k.dev](https://roomy.lh3k.dev/#agents), one click copies the whole prompt.
- **`roomy-cli agent-prompt`** prints it.
- **Skill:** `roomy-cli skill install` writes `~/.agents/skills/roomy/SKILL.md` (skill frontmatter plus the same prompt) for agents that load skills from there; **Install skill** under **CLI & agents** in the app does the same. Use `--dir` for another skills folder; `roomy-cli skill print` shows the file.

All of these come from that one file, so they never drift apart.

### Develop

Requirements: Node 20+, pnpm 10, Rust stable, and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS (on Windows: the MSVC build tools and WebView2, which Windows 11 already has).

```sh
cd app
pnpm install
pnpm tauri dev        # run the app with hot reload
```

Checks:

```sh
cd app
pnpm typecheck && pnpm lint && pnpm build
cd src-tauri
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

### Build installers

```sh
cd app
pnpm tauri build
```

On Windows this produces `app/src-tauri/target/release/bundle/nsis/Roomy_0.1.5_x64-setup.exe` and an `.msi` in `bundle/msi/`. On macOS use `pnpm tauri build --target universal-apple-darwin` for a universal `.dmg`.

The bundle also creates signed updater artifacts (`createUpdaterArtifacts`), so a local `pnpm tauri build` needs the updater signing key in the environment: set `TAURI_SIGNING_PRIVATE_KEY` (the key or a path to it) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Without them the installers are built but the signing step fails.

Run Roomy as administrator on Windows (there's a button in the app) to look inside protected system folders. Without it, their size is still counted in the "System & unreadable space" block.

### Releases

Pushing a `v*` tag runs `.github/workflows/release.yml`. The tag must match the version in `tauri.conf.json` (bump it in `tauri.conf.json`, `Cargo.toml` and `package.json` together). The workflow builds installers with `tauri-action` (not code-signed yet) and attaches them to a GitHub Release under stable names:

- `https://github.com/Nyaughh/roomy/releases/latest/download/Roomy-setup-x64.exe`
- `https://github.com/Nyaughh/roomy/releases/latest/download/Roomy-x64.msi`
- `https://github.com/Nyaughh/roomy/releases/latest/download/Roomy-macos.dmg` (universal: Apple Silicon and Intel)

It also signs the updater artifacts with the key in the `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` repository secrets, uploads `Roomy-setup-x64.exe.sig`, `Roomy-x64.msi.sig`, `Roomy-macos.app.tar.gz` (+ `.sig`) and writes `latest.json`, which installed copies of Roomy read from `releases/latest/download/latest.json`. The release stays a draft until all of that is uploaded. Re-running the workflow works only while the release is still a draft; a published release is never modified (tag a new version instead). The matching public key is in `tauri.conf.json` (`plugins.updater.pubkey`); if the private key is ever lost, existing installs can't verify new updates and need one manual reinstall with a new key.

`.github/workflows/ci.yml` runs the checks above on pull requests and on pushes to `main`.
