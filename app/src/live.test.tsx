// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { NodeDetails } from "./api";
import { freshness, initialLive, liveAfter, summaryAfter } from "./live";
import { GB, summary } from "./test-fixtures";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const answers: Record<string, (args?: Record<string, unknown>) => unknown> = {};
const calls: { cmd: string; args?: Record<string, unknown> }[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    return answers[cmd]?.(args) ?? null;
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: vi.fn() }));

const { Freshness } = await import("./components/Freshness");
const { ContextMenu } = await import("./components/ContextMenu");

describe("live updates", () => {
  it("replaces the summary on `updated` for the same root only", () => {
    const prev = summary();
    const next = summary({ generation: 2, scannedBytes: 381 * GB });
    expect(summaryAfter(prev, { type: "updated", summary: next, paths: ["C:\\x"], at: 5 })).toBe(next);
    const other = summary({ rootPath: "D:\\", generation: 9 });
    expect(summaryAfter(prev, { type: "updated", summary: other, paths: [], at: 5 })).toBe(prev);
    expect(summaryAfter(null, { type: "updated", summary: next, paths: [], at: 5 })).toBeNull();
  });

  it("updates free and used on `usage`, and keeps the same object when nothing changed", () => {
    const prev = summary();
    const after = summaryAfter(prev, { type: "usage", total: 500 * GB, free: 90 * GB, at: 7 })!;
    expect(after.volumeFree).toBe(90 * GB);
    expect(after.used).toBe(410 * GB);
    expect(after.generation).toBe(prev.generation); // no reload of the views
    expect(summaryAfter(after, { type: "usage", total: 500 * GB, free: 90 * GB, at: 8 })).toBe(after);
    // A folder scan has no drive numbers to update.
    const folder = summary({ isVolume: false });
    expect(summaryAfter(folder, { type: "usage", total: 1, free: 1, at: 1 })).toBe(folder);
  });

  it("tracks last update, watching and stale folders", () => {
    let l = liveAfter(initialLive, { type: "usage", total: 1, free: 1, at: 100 });
    expect(l.usageAt).toBe(100);
    l = liveAfter(l, { type: "updated", summary: summary({ watching: true }), paths: [], at: 200 });
    expect(l.lastUpdated).toBe(200);
    l = liveAfter(l, { type: "stale", status: { watching: true, lastUpdated: 150, stale: [{ id: 4, path: "C:\\big" }], pending: 2 } });
    expect(l.lastUpdated).toBe(200);
    expect(l.stale).toHaveLength(1);
    expect(l.pending).toBe(2);
    const f = freshness(summary({ lastUpdated: 50 }), l);
    expect(f).toMatchObject({ watching: true, at: 200, staleCount: 1, pending: 2 });
  });

  it("when not watching, the age is the folders' age, not the free-space check's", () => {
    const l = { ...initialLive, watching: false, usageAt: 9_000 };
    expect(freshness(summary({ lastUpdated: 1_000, watching: false }), l).at).toBe(1_000);
  });
});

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
  vi.useRealTimers();
});

describe("freshness badge", () => {
  it("ticks 'Updated … ago' and says whether it's live", () => {
    vi.useFakeTimers();
    vi.setSystemTime(1_700_000_005_000);
    act(() =>
      root.render(<Freshness summary={summary({ lastUpdated: 1_700_000_000_000 })} live={{ ...initialLive, watching: true }} onSummary={() => {}} />),
    );
    const badge = () => host.querySelector('[data-testid="freshness"]')!;
    expect(badge().textContent).toContain("Live");
    expect(badge().textContent).toContain("Updated 5 s ago");
    expect(badge().className).toContain("live");
    act(() => vi.advanceTimersByTime(10_000));
    expect(badge().textContent).toContain("Updated 15 s ago");
    act(() => vi.advanceTimersByTime(60_000));
    expect(badge().textContent).toContain("Updated 1 min ago");
  });

  it("shows 'Not live' and lists out-of-date folders with a refresh each", async () => {
    vi.setSystemTime?.(Date.now());
    const s = summary({ watching: false, staleCount: 1 });
    answers.refresh_node = () => summary({ generation: 5, watching: false });
    const onSummary = vi.fn();
    await act(async () =>
      root.render(
        <Freshness summary={s} live={{ ...initialLive, watching: false, stale: [{ id: 42, path: "C:\\Users\\me\\Videos" }] }} onSummary={onSummary} />,
      ),
    );
    expect(host.textContent).toContain("Not live");
    const chip = [...host.querySelectorAll("button")].find((b) => b.textContent === "1 folder out of date")!;
    await act(async () => chip.click());
    const dialog = document.querySelector('[role="dialog"]')!;
    expect(dialog.textContent).toContain("C:\\Users\\me\\Videos");
    const refresh = [...dialog.querySelectorAll("button")].find((b) => b.textContent?.includes("Refresh"))!;
    await act(async () => refresh.click());
    expect(calls.find((c) => c.cmd === "refresh_node")?.args).toEqual({ id: 42 });
    expect(onSummary).toHaveBeenCalledWith(expect.objectContaining({ generation: 5 }));
  });
});

describe("explorer context menu", () => {
  const details = (stale: boolean): NodeDetails => ({
    node: { id: 7, name: "Videos", size: GB, logical: GB, files: 3, kind: "dir", mtime: 0, hasChildren: true, denied: false, hardlink: false, mount: false, stale },
    path: "C:\\Users\\me\\Videos",
    crumbs: [],
    pseudo: false,
    blocked: null,
  });

  it("offers Refresh this folder, marked when the folder changed", async () => {
    answers.get_node = () => details(true);
    const onRefresh = vi.fn();
    await act(async () => root.render(<ContextMenu menu={{ id: 7, x: 0, y: 0 }} onClose={() => {}} onOpen={() => {}} onRefresh={onRefresh} />));
    const item = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Refresh this folder"))!;
    expect(item).toBeTruthy();
    expect(item.textContent).toContain("Changed");
    await act(async () => item.click());
    expect(onRefresh).toHaveBeenCalledWith(7);
  });
});
