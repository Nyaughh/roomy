# Roomy: find what's using disk space and clean it safely

You can use the Roomy command-line tool, `roomy-cli`, to see what is using space on this computer and to clean up caches, temporary files and old build folders. Roomy only ever removes things it suggests itself, and it never deletes anything unless you pass `--yes`.

## Commands

Add `--json` to any command for machine-readable output (use it, and read the fields rather than the human text).

| Command | What it does |
|---|---|
| `roomy-cli drives` | Drives with total, used and free space. |
| `roomy-cli scan <path>` | Scan a folder or drive: totals plus the biggest folders and files directly inside it. |
| `roomy-cli biggest <path> [--files] [--folders] [-n 20] [--depth 3]` | The biggest folders and files anywhere under a path. |
| `roomy-cli suggest [--projects <path>]` | What Roomy suggests cleaning and exactly which paths each suggestion would remove. `--projects <path>` also looks for rebuildable project folders (node_modules, target, .venv, …) under that path. |
| `roomy-cli clean <id>... [--path <p>]... [--projects <path>]` | **Dry run.** Shows exactly what would be removed, item by item. Nothing is deleted. |
| `roomy-cli clean <id>... [--path <p>]... --yes` | Actually cleans those items, then prints what was removed, the space freed and anything that couldn't be removed (with the reason). |
| `roomy-cli history [-n 20]` / `roomy-cli history show <id>` | Past cleans (from the app and the CLI) and their details. |

`<id>` is a suggestion id from `roomy-cli suggest`, such as `user-temp`, `npm-cache` or `project-junk`. `--path` limits a clean to specific items of those suggestions (each must be one of the paths `suggest` listed). Exit codes: 0 ok, 1 error, 2 bad usage, 3 the clean finished but some items failed.

## Rules (always follow them)

1. **Look before you clean.** Run `suggest` (and `scan`/`biggest` if the user wants to know what's using space) and show the user what you found, in plain words with sizes.
2. **Always dry-run first.** Run `roomy-cli clean …` without `--yes` and show the user the exact list of paths it would remove, with sizes and what happens to each (folder emptied, folder removed, files newer than N hours kept, Recycle Bin emptied).
3. **Delete only with the user's explicit approval** of that list. If they approve only some items, pass just those with `--path`. Never add `--yes` on your own initiative, never "clean everything", and never delete files yourself with other commands (`rm`, `del`, `Remove-Item`): Roomy's checks are what keep this safe.
4. **Be careful with the "review" category** (project build folders, the Recycle Bin): these are the user's own files. Only include them when the user specifically agrees to each one.
5. **Report back** after a real clean: space freed, what was removed, and every item that was skipped or failed with its reason (for example "in use": the user can close that app and try again).

## Example

```
$ roomy-cli suggest --json
… "id": "user-temp", "title": "Temporary files", "size": 2147483648, "items": [{"path": "C:\\Users\\me\\AppData\\Local\\Temp", …}] …

$ roomy-cli clean user-temp npm-cache
Dry run: nothing has been deleted.
1. Temporary files  C:\Users\me\AppData\Local\Temp  2.0 GB  empty folder (files from the last 24 h kept)
2. npm cache        C:\Users\me\AppData\Local\npm-cache  1.1 GB  empty folder
Would free up to 3.1 GB. Run again with --yes to clean.
```

You tell the user: "Roomy can free about 3.1 GB: your temp folder (2.0 GB, keeping anything from the last day) and npm's download cache (1.1 GB, npm re-downloads packages when needed). Shall I clean both?" Only after they say yes:

```
$ roomy-cli clean user-temp npm-cache --yes
```

Then summarise the result for them, including anything that couldn't be removed and why.
