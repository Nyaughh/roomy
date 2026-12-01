// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CleanEvent, HistoryEntry, Suggestion } from "../api";
import { GB, item, outcome, record, summary } from "../test-fixtures";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// Tauri, mocked: invoke answers from `answers`, listen keeps the handler so tests can emit events.
const answers: Record<string, (args?: Record<string, unknown>) => unknown> = {};
const calls: { cmd: string; args?: Record<string, unknown> }[] = [];
const handlers: Record<string, (e: { payload: unknown }) => void> = {};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    const a = answers[cmd];
    if (!a) return null;
    return a(args);
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, cb: (e: { payload: unknown }) => void) => {
    handlers[name] = cb;
    return () => delete handlers[name];
  }),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: vi.fn() }));

const { Suggestions } = await import("./Suggestions");
const { CleanSummary, CleanHistoryDialog } = await import("./Clean");

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  calls.length = 0;
  for (const k of Object.keys(answers)) delete answers[k];
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  document.body.innerHTML = "";
});

const flush = () => act(async () => {});
const emit = (event: CleanEvent) => act(() => handlers["clean-event"]?.({ payload: event }));
const button = (text: string | RegExp) =>
  [...document.querySelectorAll("button")].find((b) =>
    typeof text === "string" ? b.textContent?.trim() === text : text.test(b.textContent ?? ""),
  );
const click = (b: Element | undefined) => {
  if (!b) throw new Error("no such button");
  return act(async () => (b as HTMLElement).click());
};
const dialogText = () => document.querySelector('[role="dialog"]')?.textContent ?? "";

const suggestions: Suggestion[] = [
  {
    id: "temp",
    title: "Temporary files",
    category: "recommended",
    what: "Leftovers apps no longer need.",
    whySafe: "Apps recreate them.",
    effect: "Nothing you'd notice.",
    note: null,
    action: "contents",
    deleteMode: "permanent",
    needsAdmin: false,
    size: 2 * GB,
    files: 300,
    minAgeHours: 24,
    settingsUri: null,
    items: [
      { path: "C:\\Users\\me\\AppData\\Local\\Temp", label: "Your temp folder", size: GB, files: 120, mtime: 0, defaultSelected: true },
      { path: "C:\\Windows\\Temp", label: "Windows temp folder", size: GB, files: 180, mtime: 0, defaultSelected: true },
    ],
  },
];

async function renderPage() {
  await act(async () =>
    root.render(
      <Suggestions
        summary={summary()}
        suggestions={suggestions}
        loading={false}
        reload={() => {}}
        onSummary={() => {}}
        isAdmin={false}
        onOpenCli={() => {}}
      />,
    ),
  );
  await flush();
}

describe("cleaning from the Suggestions page", () => {
  it("reviews exactly what goes, then shows live progress and stops safely on Cancel", async () => {
    const rec = record(2, {
      items: [
        item(0, { label: "Your temp folder", path: "C:\\Users\\me\\AppData\\Local\\Temp", files: 120 }),
        item(1, { label: "Windows temp folder", path: "C:\\Windows\\Temp", files: 180 }),
      ],
    });
    answers.start_clean = () => rec;
    await renderPage();

    await click(button("Review & clean"));
    const review = dialogText();
    expect(review).toContain("C:\\Users\\me\\AppData\\Local\\Temp");
    expect(review).toContain("120 files");
    expect(review).toContain("Empty the folder (the folder itself stays)");
    expect(review).toContain("deleted permanently");
    expect(review).toContain("files newer than 24 hours are kept");
    expect(review).toContain("2 items · 300 files");

    await click(button(/^Clean up/));
    expect(calls.find((c) => c.cmd === "start_clean")?.args).toEqual({
      selections: [
        { suggestionId: "temp", path: "C:\\Users\\me\\AppData\\Local\\Temp" },
        { suggestionId: "temp", path: "C:\\Windows\\Temp" },
      ],
    });
    expect(calls.some((c) => c.cmd === "clean_suggestions")).toBe(false);

    emit({ type: "item-start", runId: "run-1", index: 0 });
    emit({ type: "progress", runId: "run-1", index: 0, freed: GB / 2, removedFiles: 60, currentFile: "C:\\Users\\me\\AppData\\Local\\Temp\\x.tmp" });
    let text = dialogText();
    expect(text).toContain("Cleaning up…");
    expect(text).toContain("Item 1 of 2");
    expect(text).toContain("512 MB freed so far");
    expect(text).toContain("Your temp folder");
    expect(text).toContain("x.tmp");
    expect(text).toContain("Cancel stops safely after the current item");
    expect(document.querySelector('[role="progressbar"]')?.getAttribute("aria-valuenow")).toBe("25");

    emit({ type: "item-done", runId: "run-1", outcome: outcome(0) });
    emit({ type: "item-start", runId: "run-1", index: 1 });
    text = dialogText();
    expect(text).toContain("Item 2 of 2");
    expect(text).toContain("Done so far");

    // Cancel: says it's stopping, can't be pressed twice.
    await click(button("Cancel"));
    expect(calls.filter((c) => c.cmd === "cancel_clean")).toHaveLength(1);
    const stopping = button("Stopping…");
    expect(stopping).toBeTruthy();
    expect(stopping!.disabled).toBe(true);
    expect(dialogText()).toContain("Stopping…");

    // Closing the dialog doesn't stop or block the clean; the hero keeps count.
    await click(button("Close"));
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(calls.filter((c) => c.cmd === "cancel_clean")).toHaveLength(1);
    const hero = button(/Stopping 2 of 2 · 1\.00 GB freed/);
    expect(hero).toBeTruthy();

    // It reopens.
    await click(hero);
    expect(dialogText()).toContain("Item 2 of 2");
    await click(button("Close"));

    // Finished while closed: the hero offers the summary.
    const final = record(2, {
      items: rec.items,
      finishedAt: 2,
      cancelled: true,
      outcomes: [
        outcome(0),
        outcome(1, { status: "partial", freed: 10 * 1024 * 1024, removedFiles: 3, failedFiles: 2, code: "cancelled", reason: "Stopped by you partway through." }),
      ],
      totals: { items: 2, removed: 1, partial: 1, skipped: 0, failed: 0, freed: GB + 10 * 1024 * 1024, shared: 0, removedFiles: 103 },
    });
    emit({ type: "done", runId: "run-1", record: final, summary: null });
    await flush();
    expect(host.textContent).toContain("Last clean: 1.01 GB freed");
    await click(button("See summary"));
    text = dialogText();
    expect(text).toContain("Clean stopped");
    expect(text).toContain("Partly removed · 1");
    expect(text).toContain("Stopped by you partway through.");
    expect(button("Open history folder")).toBeTruthy();
  });

  it("moves straight to the summary when the progress view is open at the end", async () => {
    answers.start_clean = () => record(1);
    await renderPage();
    await click(button("Review & clean"));
    await click(button(/^Clean up/));
    emit({
      type: "done",
      runId: "run-1",
      record: record(1, {
        finishedAt: 2,
        outcomes: [outcome(0)],
        totals: { items: 1, removed: 1, partial: 0, skipped: 0, failed: 0, freed: GB, shared: 0, removedFiles: 100 },
      }),
      summary: null,
    });
    await flush();
    expect(dialogText()).toContain("Room made");
    await click(button("Done"));
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("shows the summary even when a quick clean finishes before start_clean answers", async () => {
    const final = record(1, {
      finishedAt: 2,
      outcomes: [outcome(0)],
      totals: { items: 1, removed: 1, partial: 0, skipped: 0, failed: 0, freed: GB, shared: 0, removedFiles: 100 },
    });
    answers.start_clean = () => {
      handlers["clean-event"]?.({ payload: { type: "item-start", runId: "run-1", index: 0 } });
      handlers["clean-event"]?.({ payload: { type: "done", runId: "run-1", record: final, summary: null } });
      return record(1);
    };
    await renderPage();
    await click(button("Review & clean"));
    await click(button(/^Clean up/));
    await flush();
    expect(dialogText()).toContain("Room made");
    expect(dialogText()).toContain("Removed · 1");
  });

  it("picks up a clean that was already running", async () => {
    answers.clean_status = () => record(3, { outcomes: [outcome(0), null, null] });
    await renderPage();
    expect(button(/Cleaning 2 of 3 · 1\.00 GB freed/)).toBeTruthy();
    expect(button("Review & clean")).toBeUndefined();
  });
});

describe("clean summary", () => {
  it("lists removed, partial, skipped and failed items with their reasons", async () => {
    const rec = record(4, {
      finishedAt: 2,
      outcomes: [
        outcome(0),
        outcome(1, { status: "partial", freed: 100, failedFiles: 4, keptRecent: 7, code: "in-use", reason: "Some files are open in another app.", failures: [{ path: "C:\\Temp\\item-1\\lock.db", code: "in-use", message: "Used by another process" }] }),
        outcome(2, { status: "skipped", freed: 0, removedFiles: 0, code: "needs-admin", reason: "Needs administrator rights." }),
        outcome(3, { status: "failed", freed: 0, removedFiles: 0, code: "permission", reason: "Windows didn't allow it." }),
      ],
      totals: { items: 4, removed: 1, partial: 1, skipped: 1, failed: 1, freed: GB + 100, shared: 0, removedFiles: 200 },
    });
    await act(async () => root.render(<CleanSummary record={rec} />));
    const text = host.textContent ?? "";
    expect(text).toContain("1.00 GB");
    expect(host.querySelector('[data-testid="clean-totals"]')?.textContent).toMatch(/1 removed.*1 partly.*1 skipped.*1 failed/);
    const group = (k: string) => host.querySelector(`[data-group="${k}"]`)?.textContent ?? "";
    expect(group("removed")).toContain("Item 0");
    expect(group("partial")).toContain("Some files are open in another app.");
    expect(group("partial")).toContain("7 recent files kept");
    expect(group("partial")).toContain("lock.db");
    expect(group("skipped")).toContain("Needs administrator rights.");
    expect(group("failed")).toContain("Windows didn't allow it.");
    expect(text).toContain("Some files stayed");
  });
});

describe("clean history", () => {
  const entries: HistoryEntry[] = [
    { id: "b", source: "cli", startedAt: 1_700_000_200_000, finishedAt: 1_700_000_210_000, cancelled: false, titles: ["npm cache"], totals: { items: 1, removed: 1, partial: 0, skipped: 0, failed: 0, freed: 2 * GB, shared: 0, removedFiles: 10 } },
    { id: "a", source: "app", startedAt: 1_700_000_000_000, finishedAt: 1_700_000_010_000, cancelled: true, titles: ["Temporary files", "Recycle Bin"], totals: { items: 3, removed: 1, partial: 0, skipped: 2, failed: 0, freed: GB, shared: 0, removedFiles: 5 } },
  ];

  it("lists app and command-line runs and opens one", async () => {
    answers.clean_history = () => entries;
    answers.clean_history_entry = (args) =>
      record(1, { id: String(args?.id), source: "cli", finishedAt: 2, outcomes: [outcome(0)], totals: { items: 1, removed: 1, partial: 0, skipped: 0, failed: 0, freed: 2 * GB, shared: 0, removedFiles: 10 } });
    await act(async () => root.render(<CleanHistoryDialog onClose={() => {}} />));
    await flush();
    const rows = [...document.querySelectorAll(".history-row")];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("npm cache");
    expect(rows[0].textContent).toContain("Command line");
    expect(rows[0].textContent).toContain("2.00 GB");
    expect(rows[1].textContent).toContain("Temporary files, Recycle Bin");
    expect(rows[1].textContent).toContain("App");
    expect(rows[1].textContent).toContain("Stopped");

    await click(button("Open history folder"));
    expect(calls.some((c) => c.cmd === "open_history_folder")).toBe(true);

    await click(rows[0]);
    await flush();
    expect(calls.find((c) => c.cmd === "clean_history_entry")?.args).toEqual({ id: "b" });
    expect(dialogText()).toContain("Run from the command line");
    expect(dialogText()).toContain("Removed · 1");
    await click(button("All cleans"));
    expect(document.querySelectorAll(".history-row")).toHaveLength(2);
  });

  it("says so when there's no history yet", async () => {
    answers.clean_history = () => [];
    await act(async () => root.render(<CleanHistoryDialog onClose={() => {}} />));
    await flush();
    expect(dialogText()).toContain("No cleans yet");
  });
});
