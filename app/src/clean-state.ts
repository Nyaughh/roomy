import type { CleanAction, CleanEvent, CleanItem, CleanRecord, ItemOutcome, Mode, ReasonCode } from "./api";

/**
 * The live view of one clean run, built from the record `start_clean` (or
 * `clean_status`) returns plus the `clean-event`s that follow. Pure, so the
 * progress view is easy to test: events in, view state out.
 */
export interface CleanState {
  record: CleanRecord | null;
  /** Index of the item being worked on, or null between items. */
  current: number | null;
  /** Whole-run totals from the latest progress event. */
  freed: number;
  removedFiles: number;
  /** Run total `freed` when the current item started (for the item's own share). */
  freedAtItemStart: number;
  currentFile: string | null;
  /** Indexes in the order they finished, newest last. */
  finishedOrder: number[];
  stopping: boolean;
  done: boolean;
  /** Events that arrived before the run's record (start_clean may resolve after the first events). */
  early: CleanEvent[];
}

export type CleanMsg =
  | { type: "start"; record: CleanRecord }
  | { type: "event"; event: CleanEvent }
  | { type: "stopping" }
  | { type: "stop-failed" }
  | { type: "reset" };

export const initialClean: CleanState = {
  record: null,
  current: null,
  freed: 0,
  removedFiles: 0,
  freedAtItemStart: 0,
  currentFile: null,
  finishedOrder: [],
  stopping: false,
  done: false,
  early: [],
};

const EARLY_MAX = 500;

function sumFreed(outcomes: (ItemOutcome | null)[]) {
  return outcomes.reduce((a, o) => a + (o?.freed ?? 0), 0);
}

function sumFiles(outcomes: (ItemOutcome | null)[]) {
  return outcomes.reduce((a, o) => a + (o?.removedFiles ?? 0), 0);
}

/** State for a record we just got (fresh start or restored from clean_status). */
function fromRecord(record: CleanRecord): CleanState {
  const finishedOrder = record.outcomes.flatMap((o, i) => (o ? [i] : []));
  const done = record.finishedAt != null;
  const freed = done ? record.totals.freed : sumFreed(record.outcomes);
  // While running, the first item without an outcome is the one being worked on.
  const next = record.outcomes.findIndex((o) => !o);
  return {
    ...initialClean,
    record,
    current: done || next < 0 ? null : next,
    freed,
    removedFiles: done ? record.totals.removedFiles : sumFiles(record.outcomes),
    freedAtItemStart: freed,
    finishedOrder,
    stopping: !done && record.cancelled,
    done,
  };
}

function applyEvent(s: CleanState, e: CleanEvent): CleanState {
  const r = s.record;
  if (!r) {
    // No record yet: keep the event for when start_clean answers.
    return { ...s, early: [...s.early, e].slice(-EARLY_MAX) };
  }
  if (e.runId !== r.id) return s;
  if (s.done && e.type !== "done") return s;
  switch (e.type) {
    case "item-start":
      return { ...s, current: e.index, currentFile: null, freedAtItemStart: s.freed };
    case "progress":
      return {
        ...s,
        current: e.index,
        // Never step backwards if events arrive out of order.
        freed: Math.max(s.freed, e.freed),
        removedFiles: Math.max(s.removedFiles, e.removedFiles),
        currentFile: e.currentFile ?? s.currentFile,
      };
    case "item-done": {
      const o = e.outcome;
      if (o.index < 0 || o.index >= r.items.length) return s;
      const outcomes = r.outcomes.slice();
      const had = outcomes[o.index] != null;
      outcomes[o.index] = o;
      const doneFreed = sumFreed(outcomes);
      const doneFiles = sumFiles(outcomes);
      return {
        ...s,
        record: { ...r, outcomes },
        current: s.current === o.index ? null : s.current,
        currentFile: s.current === o.index ? null : s.currentFile,
        freed: Math.max(s.freed, doneFreed),
        removedFiles: Math.max(s.removedFiles, doneFiles),
        freedAtItemStart: Math.max(s.freed, doneFreed),
        finishedOrder: had ? s.finishedOrder : [...s.finishedOrder, o.index],
      };
    }
    case "done": {
      const rec = e.record;
      const seen = new Set(s.finishedOrder);
      const finishedOrder = [...s.finishedOrder];
      rec.outcomes.forEach((o, i) => {
        if (o && !seen.has(i)) finishedOrder.push(i);
      });
      return {
        ...s,
        record: rec,
        current: null,
        currentFile: null,
        freed: rec.totals.freed,
        removedFiles: rec.totals.removedFiles,
        finishedOrder,
        stopping: false,
        done: true,
      };
    }
  }
}

export function cleanReducer(s: CleanState, a: CleanMsg): CleanState {
  switch (a.type) {
    case "start": {
      // A newer view of the same run (e.g. clean_status after events) shouldn't lose what we know.
      if (s.record?.id === a.record.id && !s.early.length) {
        return s.done ? s : { ...fromRecord(a.record), ...keepLive(s, a.record) };
      }
      let next = fromRecord(a.record);
      for (const e of s.early) if (e.runId === a.record.id) next = applyEvent(next, e);
      return next;
    }
    case "event":
      return applyEvent(s, a.event);
    case "stopping":
      return s.record && !s.done ? { ...s, stopping: true } : s;
    case "stop-failed":
      return { ...s, stopping: false };
    case "reset":
      return initialClean;
  }
}

/** Merge a re-fetched record of the run we're already following. */
function keepLive(s: CleanState, rec: CleanRecord): Partial<CleanState> {
  const outcomes = rec.outcomes.map((o, i) => o ?? s.record?.outcomes[i] ?? null);
  const merged = { ...rec, outcomes };
  const fresh = fromRecord(merged);
  const seen = new Set(s.finishedOrder);
  return {
    record: merged,
    freed: Math.max(s.freed, fresh.freed),
    removedFiles: Math.max(s.removedFiles, fresh.removedFiles),
    freedAtItemStart: s.freedAtItemStart,
    current: s.current ?? fresh.current,
    currentFile: s.currentFile,
    finishedOrder: [...s.finishedOrder, ...fresh.finishedOrder.filter((i) => !seen.has(i))],
    stopping: s.stopping || fresh.stopping,
  };
}

/** Numbers the progress view shows. */
export function cleanProgress(s: CleanState) {
  const r = s.record;
  const total = r?.items.length ?? 0;
  const finished = r ? r.outcomes.filter(Boolean).length : 0;
  const item: CleanItem | null = r && s.current != null ? (r.items[s.current] ?? null) : null;
  // Share of the current item done, by bytes freed against its suggested size.
  const itemFrac = item && item.size > 0 ? Math.min(1, Math.max(0, (s.freed - s.freedAtItemStart) / item.size)) : 0;
  const fraction = total ? (s.done ? 1 : Math.min(1, (finished + itemFrac) / total)) : 0;
  // "12 of 30": the item in hand, or how many are done between items.
  const position = s.done ? finished : item ? Math.min(total, s.current! + 1) : Math.min(total, finished + (finished < total ? 1 : 0));
  return { total, finished, item, fraction, position, planned: r?.items.reduce((a, i) => a + i.size, 0) ?? 0 };
}

const days = (h: number) => (h % 24 === 0 && h >= 48 ? `${h / 24} days` : h === 24 ? "24 hours" : `${h} hours`);

/** What happens to an item, in a few plain words ("Empty the folder · permanently · …"). */
export function actionWords(
  action: CleanAction | "guide",
  mode: Mode,
  minAgeHours: number | null,
  binName: string,
): { what: string; how: string; keep: string | null } {
  const keep = minAgeHours ? `files newer than ${days(minAgeHours)} are kept` : null;
  switch (action) {
    case "contents":
      return { what: "Empty the folder", how: mode === "trash" ? `moved to the ${binName}` : "deleted permanently", keep };
    case "whole":
      return { what: "Remove it", how: mode === "trash" ? `moved to the ${binName}` : "deleted permanently", keep };
    case "recycleBin":
      return { what: `Empty the ${binName}`, how: "deleted permanently", keep: null };
    default:
      return { what: "", how: "", keep: null };
  }
}

/** Short label for a reason code. */
export function reasonLabel(code: ReasonCode | null): string {
  switch (code) {
    case "in-use":
      return "In use";
    case "permission":
      return "No permission";
    case "protected":
      return "Protected";
    case "needs-admin":
      return "Needs administrator";
    case "recent":
      return "Recently changed";
    case "link":
      return "Link, not followed";
    case "not-found":
      return "Already gone";
    case "cancelled":
      return "Stopped";
    case "error":
      return "Error";
    default:
      return "";
  }
}
