import { describe, expect, it } from "vitest";
import type { CleanEvent } from "./api";
import { GB, outcome, record } from "./test-fixtures";
import { actionWords, cleanProgress, cleanReducer, initialClean, type CleanState } from "./clean-state";

const run = (s: CleanState, ...events: CleanEvent[]) =>
  events.reduce((acc, event) => cleanReducer(acc, { type: "event", event }), s);

describe("clean progress state", () => {
  it("follows item-start, progress and item-done", () => {
    let s = cleanReducer(initialClean, { type: "start", record: record(3) });
    expect(cleanProgress(s)).toMatchObject({ total: 3, finished: 0, position: 1 });

    s = run(s, { type: "item-start", runId: "run-1", index: 0 });
    s = run(s, { type: "progress", runId: "run-1", index: 0, freed: GB / 2, removedFiles: 40, currentFile: "C:\\Temp\\item-0\\a.tmp" });
    let p = cleanProgress(s);
    expect(p.item?.label).toBe("Item 0");
    expect(p.position).toBe(1);
    expect(s.currentFile).toBe("C:\\Temp\\item-0\\a.tmp");
    expect(s.freed).toBe(GB / 2);
    // Half of the first of three items.
    expect(p.fraction).toBeCloseTo(0.5 / 3);

    s = run(s, { type: "item-done", runId: "run-1", outcome: outcome(0) });
    s = run(s, { type: "item-start", runId: "run-1", index: 1 });
    p = cleanProgress(s);
    expect(p.finished).toBe(1);
    expect(p.position).toBe(2);
    expect(s.freed).toBe(GB);
    expect(s.currentFile).toBeNull();
    expect(s.finishedOrder).toEqual([0]);

    s = run(s, {
      type: "item-done",
      runId: "run-1",
      outcome: outcome(1, { status: "failed", freed: 0, removedFiles: 0, code: "in-use", reason: "An app has these files open." }),
    });
    expect(s.record!.outcomes[1]?.code).toBe("in-use");
    expect(s.freed).toBe(GB);
  });

  it("never counts freed space backwards on out-of-order progress", () => {
    let s = cleanReducer(initialClean, { type: "start", record: record(2) });
    s = run(
      s,
      { type: "progress", runId: "run-1", index: 0, freed: 500, removedFiles: 5, currentFile: null },
      { type: "progress", runId: "run-1", index: 0, freed: 300, removedFiles: 3, currentFile: null },
    );
    expect(s.freed).toBe(500);
    expect(s.removedFiles).toBe(5);
  });

  it("keeps events that arrive before start_clean answers", () => {
    let s = run(initialClean, { type: "item-start", runId: "run-1", index: 0 }, {
      type: "progress",
      runId: "run-1",
      index: 0,
      freed: 1234,
      removedFiles: 3,
      currentFile: "x",
    });
    expect(s.record).toBeNull();
    s = cleanReducer(s, { type: "start", record: record(2) });
    expect(s.current).toBe(0);
    expect(s.freed).toBe(1234);
    expect(s.early).toEqual([]);
  });

  it("ignores events from another run", () => {
    const s = cleanReducer(initialClean, { type: "start", record: record(2) });
    const after = run(s, { type: "item-done", runId: "other", outcome: outcome(0) });
    expect(after).toBe(s);
  });

  it("finishes with the final record and its totals", () => {
    let s = cleanReducer(initialClean, { type: "start", record: record(2) });
    s = run(s, { type: "item-done", runId: "run-1", outcome: outcome(0) });
    const final = record(2, {
      finishedAt: 1_700_000_100_000,
      outcomes: [outcome(0), outcome(1, { status: "partial", freed: 10, code: "in-use", reason: "In use" })],
      totals: { items: 2, removed: 1, partial: 1, skipped: 0, failed: 0, freed: GB + 10, shared: 0, removedFiles: 200 },
    });
    s = run(s, { type: "done", runId: "run-1", record: final, summary: null });
    expect(s.done).toBe(true);
    expect(s.freed).toBe(GB + 10);
    expect(s.finishedOrder).toEqual([0, 1]);
    expect(cleanProgress(s)).toMatchObject({ fraction: 1, finished: 2, position: 2 });
    // Nothing after done changes it.
    expect(run(s, { type: "item-start", runId: "run-1", index: 0 })).toBe(s);
  });

  it("marks stopping on cancel, and clears it when the cancel call fails", () => {
    let s = cleanReducer(initialClean, { type: "start", record: record(2) });
    s = cleanReducer(s, { type: "stopping" });
    expect(s.stopping).toBe(true);
    s = cleanReducer(s, { type: "stop-failed" });
    expect(s.stopping).toBe(false);
  });

  it("restores a running clean from clean_status", () => {
    const rec = record(3, { outcomes: [outcome(0), outcome(1, { freed: 5 }), null] });
    const s = cleanReducer(initialClean, { type: "start", record: rec });
    expect(s.done).toBe(false);
    expect(s.current).toBe(2);
    expect(s.freed).toBe(GB + 5);
    expect(cleanProgress(s).position).toBe(3);
    expect(s.finishedOrder).toEqual([0, 1]);
  });

  it("restores a cancelled-but-running clean as stopping", () => {
    const s = cleanReducer(initialClean, { type: "start", record: record(2, { cancelled: true }) });
    expect(s.stopping).toBe(true);
  });

  it("restores a finished clean as done", () => {
    const rec = record(1, {
      finishedAt: 1,
      outcomes: [outcome(0)],
      totals: { items: 1, removed: 1, partial: 0, skipped: 0, failed: 0, freed: GB, shared: 0, removedFiles: 100 },
    });
    const s = cleanReducer(initialClean, { type: "start", record: rec });
    expect(s.done).toBe(true);
    expect(s.freed).toBe(GB);
  });
});

describe("action words", () => {
  it("says what happens and what is kept", () => {
    expect(actionWords("contents", "permanent", 24, "Recycle Bin")).toEqual({
      what: "Empty the folder",
      how: "deleted permanently",
      keep: "files newer than 24 hours are kept",
    });
    expect(actionWords("contents", "permanent", 72, "Recycle Bin").keep).toBe("files newer than 3 days are kept");
    expect(actionWords("whole", "trash", null, "Recycle Bin")).toEqual({
      what: "Remove it",
      how: "moved to the Recycle Bin",
      keep: null,
    });
    expect(actionWords("recycleBin", "permanent", null, "Recycle Bin").what).toBe("Empty the Recycle Bin");
  });
});
