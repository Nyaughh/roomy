import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type NodeKind = "file" | "dir" | "link" | "gap" | "gapPart";
export type Mode = "trash" | "permanent";

export interface AppInfo {
  elevated: boolean;
  platform: "windows" | "macos" | "linux";
  version: string;
  home: string | null;
}

export interface Volume {
  path: string;
  label: string;
  fs: string;
  total: number;
  free: number;
  kind: string;
  isSystem: boolean;
}

export interface GapPart {
  label: string;
  bytes: number | null;
  explain: string;
}

export interface Summary {
  rootPath: string;
  isVolume: boolean;
  volumeTotal: number | null;
  volumeFree: number | null;
  used: number | null;
  scannedBytes: number;
  scannedLogical: number;
  files: number;
  dirs: number;
  deniedDirs: number;
  deniedSamples: string[];
  gap: number;
  gapParts: GapPart[];
  hardlinkBytes: number;
  linksSkipped: number;
  elapsedMs: number;
  elevated: boolean;
  generation: number;
  /** Epoch ms of the last applied change (or the scan's end). */
  lastUpdated: number;
  /** True while Roomy watches the scanned folders for changes. */
  watching: boolean;
  /** Folders with changes not applied yet (too big to rescan on their own). */
  staleCount: number;
}

export interface ScanProgress {
  files: number;
  dirs: number;
  bytes: number;
  denied: number;
  current: string;
  elapsedMs: number;
  target: number | null;
}

export interface ScanDone {
  ok: boolean;
  cancelled: boolean;
  error: string | null;
  summary: Summary | null;
}

export interface NodeInfo {
  id: number;
  name: string;
  size: number;
  logical: number;
  files: number;
  kind: NodeKind;
  mtime: number;
  hasChildren: boolean;
  denied: boolean;
  hardlink: boolean;
  mount: boolean;
  /** The folder, or something under it, changed since Roomy last looked. */
  stale: boolean;
}

export interface Children {
  parent: NodeInfo;
  items: NodeInfo[];
  rest: { count: number; size: number } | null;
}

export interface TreemapNode {
  id: number | null;
  name: string;
  size: number;
  kind: NodeKind | "rest";
  count: number;
  children: TreemapNode[];
}

export interface Crumb {
  id: number;
  name: string;
}

export interface NodeDetails {
  node: NodeInfo;
  path: string;
  crumbs: Crumb[];
  pseudo: boolean;
  blocked: string | null;
}

export interface LargeFile {
  node: NodeInfo;
  folder: string;
}

export interface TypeStat {
  category: string;
  size: number;
  count: number;
  exts: { ext: string; size: number; count: number }[];
}

export interface ItemResult {
  id: number;
  name: string;
  ok: boolean;
  error: string | null;
  bytes: number;
}

export interface DeleteReport {
  mode: Mode;
  results: ItemResult[];
  bytes: number;
  /** Removed bytes still used by another hard link (not freed). */
  shared: number;
  summary: Summary | null;
}

export type SuggestionCategory = "recommended" | "developer" | "review";
export type SuggestionAction = "contents" | "whole" | "recycleBin" | "guide";

export interface SuggestionItem {
  path: string;
  label: string;
  size: number;
  files: number;
  mtime: number;
  defaultSelected: boolean;
}

export interface Suggestion {
  id: string;
  title: string;
  category: SuggestionCategory;
  what: string;
  whySafe: string;
  effect: string;
  note: string | null;
  action: SuggestionAction;
  deleteMode: Mode;
  needsAdmin: boolean;
  size: number;
  files: number;
  items: SuggestionItem[];
  minAgeHours: number | null;
  settingsUri: string | null;
}

export type CleanCategory = SuggestionCategory;
/** contents = empty the folder, whole = remove the item, recycleBin = empty the bin. */
export type CleanAction = "contents" | "whole" | "recycleBin";

/** One thing a clean acts on, known before it starts. */
export interface CleanItem {
  index: number;
  suggestionId: string;
  title: string;
  category: CleanCategory;
  label: string;
  /** "recycle-bin" for the bin. */
  path: string;
  size: number;
  files: number;
  action: CleanAction;
  mode: Mode;
  /** Files newer than this are kept. */
  minAgeHours: number | null;
  needsAdmin?: boolean;
}

export type ReasonCode =
  | "in-use"
  | "permission"
  | "protected"
  | "needs-admin"
  | "recent"
  | "link"
  | "not-found"
  | "cancelled"
  | "error";

export interface Failure {
  path: string;
  code: ReasonCode;
  message: string;
}

export type ItemStatus = "removed" | "partial" | "skipped" | "failed";

export interface ItemOutcome {
  index: number;
  status: ItemStatus;
  /** Bytes really given back. */
  freed: number;
  /** Removed names whose data lives on through another hard link. */
  shared: number;
  removedFiles: number;
  failedFiles: number;
  /** Files kept because they're newer than minAgeHours. */
  keptRecent: number;
  code: ReasonCode | null;
  reason: string | null;
  /** Up to 20 examples. */
  failures: Failure[];
}

export interface CleanTotals {
  items: number;
  removed: number;
  partial: number;
  skipped: number;
  failed: number;
  freed: number;
  shared: number;
  removedFiles: number;
}

/** One clean run; also what the history stores. */
export interface CleanRecord {
  id: string;
  source: "app" | "cli";
  version: string;
  startedAt: number;
  /** null while running. */
  finishedAt: number | null;
  cancelled: boolean;
  items: CleanItem[];
  /** Same order as items; null = not reached yet. */
  outcomes: (ItemOutcome | null)[];
  totals: CleanTotals;
}

export interface HistoryEntry {
  id: string;
  source: "app" | "cli";
  startedAt: number;
  finishedAt: number | null;
  cancelled: boolean;
  totals: CleanTotals;
  /** Distinct suggestion titles. */
  titles: string[];
}

export type CleanEvent =
  | { type: "item-start"; runId: string; index: number }
  | {
      type: "progress";
      runId: string;
      index: number;
      /** Totals for the whole run so far. */
      freed: number;
      removedFiles: number;
      currentFile: string | null;
    }
  | { type: "item-done"; runId: string; outcome: ItemOutcome }
  | { type: "done"; runId: string; record: CleanRecord; summary: Summary | null };

export interface LiveStatus {
  /** false: not watchable here, only free space is live. */
  watching: boolean;
  lastUpdated: number;
  /** Folders whose uncounted changes would visibly move the numbers. */
  stale: { id: number; path: string; /** bytes found but not counted yet */ delta?: number }[];
  pending: number;
}

export type LiveEvent =
  | { type: "usage"; total: number; free: number; at: number }
  | { type: "updated"; summary: Summary; paths: string[]; at: number }
  | { type: "stale"; status: LiveStatus }
  /** A folder being counted again (Refresh): progress, then done. */
  | { type: "refresh"; id: number; files: number; bytes: number; done: boolean };

export interface DupeFile {
  id: number;
  path: string;
  mtime: number;
}

export interface DupeGroup {
  size: number;
  wasted: number;
  files: DupeFile[];
}

/** Where roomy-cli is for this install, and whether a new terminal finds it. */
export interface CliStatus {
  path: string;
  exists: boolean;
  onPath: boolean;
}

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  listVolumes: () => invoke<Volume[]>("list_volumes"),
  relaunchElevated: () => invoke<void>("relaunch_elevated"),
  openStorageSettings: () => invoke<void>("open_storage_settings"),
  startScan: (path: string) => invoke<void>("start_scan", { path }),
  cancelScan: () => invoke<void>("cancel_scan"),
  closeScan: () => invoke<void>("close_scan"),
  summary: () => invoke<Summary | null>("get_summary"),
  children: (id: number, limit?: number) => invoke<Children>("get_children", { id, limit }),
  treemap: (id: number, depth?: number) => invoke<TreemapNode>("get_treemap", { id, depth }),
  node: (id: number) => invoke<NodeDetails>("get_node", { id }),
  largestFiles: (limit?: number) => invoke<LargeFile[]>("largest_files", { limit }),
  fileTypes: () => invoke<TypeStat[]>("file_types"),
  deleteNodes: (ids: number[], mode: Mode) => invoke<DeleteReport>("delete_nodes", { ids, mode }),
  suggestions: () => invoke<Suggestion[]>("get_suggestions"),
  startClean: (selections: { suggestionId: string; path: string }[]) =>
    invoke<CleanRecord>("start_clean", { selections }),
  cancelClean: () => invoke<void>("cancel_clean"),
  cleanStatus: () => invoke<CleanRecord | null>("clean_status"),
  cleanHistory: (limit?: number) => invoke<HistoryEntry[]>("clean_history", { limit }),
  cleanHistoryEntry: (id: string) => invoke<CleanRecord>("clean_history_entry", { id }),
  openHistoryFolder: () => invoke<void>("open_history_folder"),
  refreshNode: (id: number) => invoke<Summary>("refresh_node", { id }),
  /** null when nothing is scanned. */
  liveStatus: () => invoke<LiveStatus | null>("live_status"),
  findDuplicates: () => invoke<DupeGroup[]>("find_duplicates"),
  cancelDuplicates: () => invoke<void>("cancel_duplicates"),
  cliStatus: () => invoke<CliStatus>("cli_status"),
  /** Writes ~/.agents/skills/roomy/SKILL.md; returns the path written. */
  installSkill: () => invoke<string>("install_skill"),
};

export function onScanProgress(cb: (p: ScanProgress) => void): Promise<UnlistenFn> {
  return listen<ScanProgress>("scan-progress", (e) => cb(e.payload));
}

export function onScanDone(cb: (d: ScanDone) => void): Promise<UnlistenFn> {
  return listen<ScanDone>("scan-done", (e) => cb(e.payload));
}

export function onDupesProgress(cb: (p: { done: number; total: number }) => void): Promise<UnlistenFn> {
  return listen<{ done: number; total: number }>("dupes-progress", (e) => cb(e.payload));
}

export function onCleanEvent(cb: (e: CleanEvent) => void): Promise<UnlistenFn> {
  return listen<CleanEvent>("clean-event", (e) => cb(e.payload));
}

export function onLiveEvent(cb: (e: LiveEvent) => void): Promise<UnlistenFn> {
  return listen<LiveEvent>("live-event", (e) => cb(e.payload));
}

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return "Something went wrong.";
}

export type StorageCategory =
  | "apps"
  | "games"
  | "projects"
  | "media"
  | "documents"
  | "downloads"
  | "system"
  | "caches"
  | "other";

export type EntityKind = "app" | "game" | "project" | "folder" | "fileType" | "system" | "cache" | "hidden";

export interface EntitySummary {
  id: number;
  category: StorageCategory;
  kind: EntityKind;
  name: string;
  detail: string | null;
  size: number;
  /** files / data / cache / build & deps */
  buckets: [number, number, number, number];
  files: number;
  reclaimable: number;
  /** Bytes "Clear cache" really frees (hard links aware). */
  clearable: number;
  /** Bytes "Clean build & deps" really frees (hard links aware). */
  cleanable: number;
  canUninstall: boolean;
  canClearCache: boolean;
  canCleanBuild: boolean;
  locations: number;
  mtime: number;
  /** Key for the app's real icon (see icons.ts), when Roomy knows where it is. */
  icon: string | null;
}

export interface StorageView {
  total: number;
  used: number | null;
  free: number | null;
  capacity: number | null;
  isVolume: boolean;
  generation: number;
  categories: { category: StorageCategory; size: number; count: number }[];
  entities: EntitySummary[];
}

export type UninstallInfo =
  | { type: "command"; command: string }
  | { type: "url"; url: string; label: string }
  | { type: "launcher"; name: string; url: string | null }
  | { type: "settings" }
  | { type: "reveal"; path: string };

export interface EntityDetails {
  entity: EntitySummary;
  locations: { node: number; path: string; bucket: number; bytes: number; isDir: boolean }[];
  cachePaths: [string, number][];
  buildPaths: [string, number][];
  uninstall: UninstallInfo | null;
}

export interface ActionReport {
  message: string;
  freed: number;
  failed: number;
  summary: Summary | null;
}

export const storageApi = {
  storage: () => invoke<StorageView>("get_storage"),
  entity: (id: number) => invoke<EntityDetails>("get_entity", { id }),
  action: (id: number, action: "uninstall" | "clearCache" | "cleanBuild" | "refresh") =>
    invoke<ActionReport>("entity_action", { id, action }),
};
