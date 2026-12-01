import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { api, errorText, onLiveEvent, type Summary } from "../api";
import { bytes, count, middleTruncate, plural } from "../format";
import { freshness, updatedAgo, useNow, type Live } from "../live";
import { Dialog } from "./Dialog";
import { useToasts } from "./Toasts";

/**
 * "Updated 5 s ago" in the top bar: how fresh the numbers are. The tooltip
 * says whether Roomy keeps them up to date on its own. Text only changes;
 * nothing flashes.
 */
export function Freshness({
  summary,
  live,
  onSummary,
}: {
  summary: Summary;
  live: Live;
  onSummary: (s: Summary) => void;
}) {
  const now = useNow(30_000);
  const f = freshness(summary, live);
  const [showStale, setShowStale] = useState(false);
  const label = f.at ? `Updated ${updatedAgo(f.at, now)}` : "";
  const tip = f.watching
    ? "Live: Roomy watches for changes and updates sizes and free space on its own."
    : "Free space stays live. Folder sizes are from the last scan or refresh; use Refresh this folder or Rescan to update them.";
  return (
    <>
      {label && (
        <span className="freshness" title={tip} data-testid="freshness">
          {label}
        </span>
      )}
      {f.staleCount > 0 && (
        <button
          className="chip warn stale-chip"
          onClick={() => setShowStale(true)}
          title="New files appeared in these folders that Roomy hasn't counted yet"
        >
          {plural(f.staleCount, "folder")} out of date
        </button>
      )}
      {showStale && (
        <StaleDialog
          root={summary.rootPath}
          stale={live.stale}
          total={f.staleCount}
          onSummary={onSummary}
          onClose={() => setShowStale(false)}
        />
      )}
    </>
  );
}

/** At most this many folders are listed; the rest are summed up. */
const SHOWN = 12;

/** The top-level folder under the scanned root that `path` is in. */
export function topLevel(root: string, path: string): string {
  const sep = root.includes("\\") ? "\\" : "/";
  const base = root.endsWith(sep) ? root : root + sep;
  if (!path.toLowerCase().startsWith(base.toLowerCase())) return path;
  const first = path.slice(base.length).split(/[\\/]/)[0];
  return first ? base + first : path;
}

function StaleDialog({
  root,
  stale,
  total,
  onSummary,
  onClose,
}: {
  root: string;
  stale: Live["stale"];
  total: number;
  onSummary: (s: Summary) => void;
  onClose: () => void;
}) {
  const toasts = useToasts();
  const [busy, setBusy] = useState<number | null>(null);
  const [progress, setProgress] = useState<{ files: number; bytes: number } | null>(null);
  const [done, setDone] = useState<Set<number>>(new Set());

  // Counting a big folder (C:\Windows, C:\Users) takes a while: show how far it got.
  useEffect(() => {
    if (busy == null) return;
    const un = onLiveEvent((e) => {
      if (e.type === "refresh" && e.id === busy && !e.done) setProgress({ files: e.files, bytes: e.bytes });
    });
    return () => {
      void un.then((f) => f());
    };
  }, [busy]);

  const refresh = async (id: number) => {
    setBusy(id);
    setProgress(null);
    try {
      onSummary(await api.refreshNode(id));
      setDone((d) => new Set(d).add(id));
    } catch (e) {
      toasts.err(errorText(e));
    } finally {
      setBusy(null);
      setProgress(null);
    }
  };
  const left = stale.filter((s) => !done.has(s.id));
  const shown = left.slice(0, SHOWN);
  const hidden = left.slice(SHOWN);
  // Grouped by top-level folder, biggest change first (the backend sorts).
  const groups: { top: string; items: typeof shown }[] = [];
  for (const s of shown) {
    const top = topLevel(root, s.path);
    const g = groups.find((x) => x.top === top);
    if (g) g.items.push(s);
    else groups.push({ top, items: [s] });
  }
  return (
    <Dialog
      wide
      title="Folders out of date"
      description="Enough was added to these folders to change their sizes. Refresh counts a folder again; it stays up to date afterwards."
      onClose={onClose}
      footer={
        <button className="btn primary" onClick={onClose} data-autofocus>
          Done
        </button>
      }
    >
      {left.length === 0 ? (
        <div className="muted">{total > 0 && stale.length === 0 ? "Rescan to bring everything up to date." : "Everything is up to date."}</div>
      ) : (
        <>
          {groups.map((g) => (
            <div className="review-group" key={g.top}>
              <h3>{middleTruncate(g.top, 80)}</h3>
              <div className="review-list">
                {g.items.map((s) => (
                  <div className="review-item" key={s.id}>
                    <div className="ri-main">
                      <div className="ri-path" style={{ color: "var(--text)" }} title={s.path}>
                        {middleTruncate(s.path, 100)}
                      </div>
                      <div className="muted" style={{ fontSize: 12 }} data-testid="stale-detail">
                        {busy === s.id
                          ? progress
                            ? `Counting… ${count(progress.files)} files, ${bytes(progress.bytes)}`
                            : "Counting…"
                          : s.delta
                            ? `About ${bytes(s.delta)} added`
                            : "Lots of new files"}
                      </div>
                    </div>
                    <button className="btn sm" onClick={() => refresh(s.id)} disabled={busy != null}>
                      {busy === s.id ? <span className="spinner" /> : <RefreshCw />} Refresh
                    </button>
                  </div>
                ))}
              </div>
            </div>
          ))}
          {hidden.length > 0 && (
            <div className="muted" data-testid="stale-more">
              And {plural(hidden.length, "more folder")}, about {bytes(hidden.reduce((a, s) => a + (s.delta ?? 0), 0))} added.
            </div>
          )}
        </>
      )}
    </Dialog>
  );
}
