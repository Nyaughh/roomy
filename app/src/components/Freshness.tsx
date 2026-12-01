import { useState } from "react";
import { RefreshCw } from "lucide-react";
import { api, errorText, type Summary } from "../api";
import { ago, middleTruncate, plural } from "../format";
import { freshness, useNow, type Live } from "../live";
import { Dialog } from "./Dialog";
import { useToasts } from "./Toasts";

/**
 * "● Updated 5 s ago" in the top bar: how fresh the numbers are and whether
 * Roomy keeps them up to date on its own. Text only changes; nothing flashes.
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
  const now = useNow(1000);
  const f = freshness(summary, live);
  const [showStale, setShowStale] = useState(false);
  const label = f.pending > 0 ? "Updating…" : f.at ? `Updated ${ago(f.at, now)}` : "";
  const tip = f.watching
    ? "Live: Roomy watches for changes and updates sizes and free space on its own."
    : "Free space stays live. Folder sizes are from the last scan or refresh; use Refresh this folder or Rescan to update them.";
  return (
    <>
      <span className={`freshness${f.watching ? " live" : ""}`} title={tip} data-testid="freshness">
        <i className="fresh-dot" aria-hidden />
        <span className="fresh-mode">{f.watching ? "Live" : "Not live"}</span>
        {label && <span className="fresh-when">· {label}</span>}
      </span>
      {f.staleCount > 0 && (
        <button
          className="chip warn stale-chip"
          onClick={() => setShowStale(true)}
          title="These folders changed but are too big to recount on their own"
        >
          {plural(f.staleCount, "folder")} out of date
        </button>
      )}
      {showStale && (
        <StaleDialog stale={live.stale} total={f.staleCount} onSummary={onSummary} onClose={() => setShowStale(false)} />
      )}
    </>
  );
}

function StaleDialog({
  stale,
  total,
  onSummary,
  onClose,
}: {
  stale: Live["stale"];
  total: number;
  onSummary: (s: Summary) => void;
  onClose: () => void;
}) {
  const toasts = useToasts();
  const [busy, setBusy] = useState<number | null>(null);
  const [done, setDone] = useState<Set<number>>(new Set());
  const refresh = async (id: number) => {
    setBusy(id);
    try {
      onSummary(await api.refreshNode(id));
      setDone((d) => new Set(d).add(id));
    } catch (e) {
      toasts.err(errorText(e));
    } finally {
      setBusy(null);
    }
  };
  const left = stale.filter((s) => !done.has(s.id));
  return (
    <Dialog
      wide
      title="Folders out of date"
      description="Something changed inside these folders. They're big, so Roomy waits for you before counting them again."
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
        <div className="review-list">
          {left.map((s) => (
            <div className="review-item" key={s.id}>
              <div className="ri-main">
                <div className="ri-path" style={{ color: "var(--text)" }} title={s.path}>
                  {middleTruncate(s.path, 100)}
                </div>
              </div>
              <button className="btn sm" onClick={() => refresh(s.id)} disabled={busy != null}>
                {busy === s.id ? <span className="spinner" /> : <RefreshCw />} Refresh
              </button>
            </div>
          ))}
        </div>
      )}
    </Dialog>
  );
}
