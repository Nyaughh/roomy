import { useEffect, useState } from "react";
import type { LiveEvent, LiveStatus, Summary } from "./api";

/** What the app knows about how fresh its numbers are. */
export interface Live {
  /** null until live_status or a live-event says. */
  watching: boolean | null;
  /** Epoch ms of the last applied folder change. */
  lastUpdated: number;
  /** Epoch ms of the last free/used space check that changed something. */
  usageAt: number;
  stale: LiveStatus["stale"];
  pending: number;
}

export const initialLive: Live = { watching: null, lastUpdated: 0, usageAt: 0, stale: [], pending: 0 };

/**
 * The summary after a live event. Returns the same object when nothing the
 * user sees changed, so views don't re-render (or flash) for nothing.
 */
export function summaryAfter(prev: Summary | null, e: LiveEvent): Summary | null {
  if (!prev) return prev;
  if (e.type === "updated") {
    // Only for the folder or drive on screen.
    return e.summary.rootPath === prev.rootPath ? e.summary : prev;
  }
  if (e.type === "usage") {
    if (!prev.isVolume) return prev;
    const used = Math.max(0, e.total - e.free);
    if (prev.volumeTotal === e.total && prev.volumeFree === e.free && prev.used === used) return prev;
    return { ...prev, volumeTotal: e.total, volumeFree: e.free, used };
  }
  return prev;
}

export function liveAfter(prev: Live, e: LiveEvent): Live {
  switch (e.type) {
    case "usage":
      return { ...prev, usageAt: Math.max(prev.usageAt, e.at) };
    case "updated":
      return { ...prev, lastUpdated: Math.max(prev.lastUpdated, e.at), watching: e.summary.watching ?? prev.watching };
    case "stale":
      return fromStatus(prev, e.status);
    case "refresh":
      return prev;
  }
}

export function fromStatus(prev: Live, s: LiveStatus): Live {
  return {
    ...prev,
    watching: s.watching,
    lastUpdated: Math.max(prev.lastUpdated, s.lastUpdated || 0),
    stale: s.stale ?? [],
    pending: s.pending ?? 0,
  };
}

/** How fresh the numbers on screen are, as plain facts for the badge. */
export function freshness(summary: Summary, live: Live) {
  const watching = live.watching ?? summary.watching ?? false;
  const folders = Math.max(summary.lastUpdated || 0, live.lastUpdated);
  // Watching: anything we applied counts. Not watching: folder sizes are as old as the last scan or refresh.
  const at = watching ? Math.max(folders, live.usageAt) : folders;
  const staleCount = Math.max(live.stale.length, summary.staleCount ?? 0);
  return { watching, at, folders, staleCount, pending: live.pending };
}

/**
 * The current time, ticking every `ms` while mounted and the window is
 * visible. Paused while hidden or minimised; catches up when shown again.
 */
export function useNow(ms = 30_000) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    let t: ReturnType<typeof setInterval> | undefined;
    const start = () => {
      if (t !== undefined || document.hidden) return;
      setNow(Date.now());
      t = setInterval(() => setNow(Date.now()), ms);
    };
    const stop = () => {
      if (t !== undefined) clearInterval(t);
      t = undefined;
    };
    const onVisibility = () => (document.hidden ? stop() : start());
    start();
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      stop();
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [ms]);
  return now;
}

/** "just now", "2m ago", "1h ago": coarse on purpose, so it rarely changes. */
export function updatedAgo(at: number, now: number): string {
  const s = Math.max(0, Math.floor((now - at) / 1000));
  if (s < 60) return "just now";
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ago`;
  const h = Math.floor(m / 60);
  if (h < 48) return `${h}h ago`;
  return `${Math.floor(h / 24)}d ago`;
}
