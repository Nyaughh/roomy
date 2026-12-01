import type { CleanItem, CleanRecord, ItemOutcome, Summary } from "./api";

/** Shared test data shaped like the backend's payloads. */
export const GB = 1024 ** 3;

export function item(index: number, over: Partial<CleanItem> = {}): CleanItem {
  return {
    index,
    suggestionId: "temp",
    title: "Temporary files",
    category: "recommended",
    label: `Item ${index}`,
    path: `C:\\Temp\\item-${index}`,
    size: GB,
    files: 100,
    action: "contents",
    mode: "permanent",
    minAgeHours: 24,
    ...over,
  };
}

export function outcome(index: number, over: Partial<ItemOutcome> = {}): ItemOutcome {
  return {
    index,
    status: "removed",
    freed: GB,
    shared: 0,
    removedFiles: 100,
    failedFiles: 0,
    keptRecent: 0,
    code: null,
    reason: null,
    failures: [],
    ...over,
  };
}

export function record(n: number, over: Partial<CleanRecord> = {}): CleanRecord {
  return {
    id: "run-1",
    source: "app",
    version: "0.1.4",
    startedAt: 1_700_000_000_000,
    finishedAt: null,
    cancelled: false,
    items: Array.from({ length: n }, (_, i) => item(i)),
    outcomes: Array.from({ length: n }, () => null),
    totals: { items: n, removed: 0, partial: 0, skipped: 0, failed: 0, freed: 0, shared: 0, removedFiles: 0 },
    ...over,
  };
}

export function summary(over: Partial<Summary> = {}): Summary {
  return {
    rootPath: "C:\\",
    isVolume: true,
    volumeTotal: 500 * GB,
    volumeFree: 100 * GB,
    used: 400 * GB,
    scannedBytes: 380 * GB,
    scannedLogical: 380 * GB,
    files: 1000,
    dirs: 100,
    deniedDirs: 0,
    deniedSamples: [],
    gap: 20 * GB,
    gapParts: [],
    hardlinkBytes: 0,
    linksSkipped: 0,
    elapsedMs: 1000,
    elevated: false,
    generation: 1,
    lastUpdated: 1_700_000_000_000,
    watching: true,
    staleCount: 0,
    ...over,
  };
}
