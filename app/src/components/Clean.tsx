import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { ArrowLeft, CircleCheck, CircleMinus, CircleSlash, CircleX, FolderOpen, History, Info, Terminal } from "lucide-react";
import {
  api,
  errorText,
  onCleanEvent,
  type CleanEvent,
  type CleanItem,
  type CleanRecord,
  type HistoryEntry,
  type ItemOutcome,
  type ItemStatus,
} from "../api";
import { actionWords, cleanProgress, cleanReducer, initialClean, reasonLabel, type CleanState } from "../clean-state";
import { bytes, count, middleTruncate, plural, when } from "../format";
import { Dialog } from "./Dialog";
import { binName } from "./DeleteFlow";
import { useToasts } from "./Toasts";

/** Duplicate copies moved to the bin alongside a clean (not part of the clean's own record). */
export interface DupeResult {
  trashed: number;
  moved: number;
  failed: { path: string; error: string }[];
}

/**
 * Follows the app's clean run: the record from start_clean or clean_status,
 * then clean-event. Closing any dialog never touches the run itself.
 */
export function useCleanRun(onDone: (e: Extract<CleanEvent, { type: "done" }>) => void) {
  const [state, dispatch] = useReducer(cleanReducer, initialClean);
  const doneRef = useRef(onDone);
  useEffect(() => {
    doneRef.current = onDone;
  }, [onDone]);

  useEffect(() => {
    let alive = true;
    const un = onCleanEvent((event) => {
      dispatch({ type: "event", event });
      if (event.type === "done") doneRef.current(event);
    });
    // Pick up a run that started before this view existed (or finished meanwhile).
    api.cleanStatus().then(
      (record) => {
        if (alive && record) dispatch({ type: "start", record });
      },
      () => {},
    );
    return () => {
      alive = false;
      void un.then((f) => f());
    };
  }, []);

  const start = useCallback(async (selections: { suggestionId: string; path: string }[]) => {
    const record = await api.startClean(selections);
    dispatch({ type: "start", record });
    return record;
  }, []);

  const cancel = useCallback(async () => {
    dispatch({ type: "stopping" });
    try {
      await api.cancelClean();
    } catch (e) {
      dispatch({ type: "stop-failed" });
      throw e;
    }
  }, []);

  const running = !!state.record && !state.done;
  return { state, start, cancel, running };
}

const STATUS: Record<ItemStatus | "waiting", { icon: typeof CircleCheck; label: string; cls: string }> = {
  removed: { icon: CircleCheck, label: "Removed", cls: "ok" },
  partial: { icon: CircleMinus, label: "Partly removed", cls: "warn" },
  skipped: { icon: CircleSlash, label: "Skipped", cls: "muted" },
  failed: { icon: CircleX, label: "Couldn't remove", cls: "bad" },
  waiting: { icon: CircleSlash, label: "Not started", cls: "muted" },
};

function itemPath(i: CleanItem) {
  return i.path === "recycle-bin" ? `Everything in the ${binName}` : i.path;
}

/** "Empty the folder, deleted permanently · files newer than 24 hours are kept" */
export function itemAction(i: Pick<CleanItem, "action" | "mode" | "minAgeHours">) {
  const w = actionWords(i.action, i.mode, i.minAgeHours, binName);
  return `${w.what}, ${w.how}${w.keep ? ` · ${w.keep}` : ""}`;
}

function outcomeNote(o: ItemOutcome): string | null {
  const parts: string[] = [];
  if (o.status !== "removed" && o.reason) parts.push(o.reason);
  else if (o.status !== "removed" && o.code) parts.push(reasonLabel(o.code));
  if (o.removedFiles > 0 && o.status !== "removed") parts.push(`${plural(o.removedFiles, "file")} removed`);
  if (o.failedFiles > 0) parts.push(`${plural(o.failedFiles, "file")} left`);
  if (o.keptRecent > 0) parts.push(`${plural(o.keptRecent, "recent file")} kept`);
  if (o.shared > 0) parts.push(`${bytes(o.shared)} still used by other hard links`);
  return parts.length ? parts.join(" · ") : null;
}

/** One item with what happened to it. */
export function OutcomeRow({ item, outcome }: { item: CleanItem; outcome: ItemOutcome | null }) {
  const st = STATUS[outcome?.status ?? "waiting"];
  const Icon = st.icon;
  const note = outcome ? outcomeNote(outcome) : null;
  return (
    <div className={`outcome ${st.cls}`} data-status={outcome?.status ?? "waiting"}>
      <Icon className="o-icon" aria-label={st.label} />
      <div className="o-main">
        <div className="o-name">
          {item.label}
          {outcome && outcome.status !== "removed" && outcome.code && (
            <span className={`chip ${outcome.status === "failed" ? "bad" : outcome.status === "partial" ? "warn" : ""}`}>
              {reasonLabel(outcome.code)}
            </span>
          )}
        </div>
        <div className="o-path" title={item.path}>
          {middleTruncate(itemPath(item), 110)}
        </div>
        {note && <div className="o-note">{note}</div>}
        {outcome && outcome.failures.length > 0 && (
          <details className="o-fails">
            <summary>
              {outcome.failedFiles > outcome.failures.length
                ? `Show ${outcome.failures.length} of ${count(outcome.failedFiles)} files that stayed`
                : `Show ${plural(outcome.failures.length, "file")} that stayed`}
            </summary>
            {outcome.failures.map((f, i) => (
              <div key={i} className="o-fail">
                <span className="mono ellip" title={f.path}>
                  {middleTruncate(f.path, 90)}
                </span>
                <span className="faint">{f.message || reasonLabel(f.code)}</span>
              </div>
            ))}
          </details>
        )}
      </div>
      <b className="o-size">{outcome ? (outcome.freed > 0 ? bytes(outcome.freed) : "–") : bytes(item.size)}</b>
    </div>
  );
}

/** Live progress of a running clean. */
export function CleanProgressDialog({
  state,
  onCancel,
  onClose,
}: {
  state: CleanState;
  onCancel: () => void;
  onClose: () => void;
}) {
  const p = cleanProgress(state);
  const r = state.record!;
  const item = p.item;
  const finished = [...state.finishedOrder].reverse();
  return (
    <Dialog
      wide
      title={state.stopping ? "Stopping…" : "Cleaning up…"}
      description={`Item ${p.position} of ${p.total} · ${bytes(state.freed)} freed so far`}
      onClose={onClose}
      footer={
        <>
          <span className="left">Closing this window doesn't stop the clean.</span>
          <button className="btn" onClick={onClose} data-autofocus>
            Close
          </button>
          <button
            className="btn"
            onClick={onCancel}
            disabled={state.stopping}
            title="Stops safely after the item in progress"
          >
            {state.stopping && <span className="spinner" />}
            {state.stopping ? "Stopping…" : "Cancel"}
          </button>
        </>
      }
    >
      <div
        className="bar clean-bar"
        role="progressbar"
        aria-label="Clean progress"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(p.fraction * 100)}
      >
        <span className="fill" style={{ width: `${(p.fraction * 100).toFixed(1)}%` }} />
      </div>
      <div className="clean-stats">
        <span>
          <b>{p.finished}</b> of {p.total} done
        </span>
        <span>
          <b className="room-mark">{bytes(state.freed)}</b> freed
        </span>
        <span>
          <b>{count(state.removedFiles)}</b> files removed
        </span>
      </div>
      {item ? (
        <div className="clean-current" aria-live="polite">
          <div className="cc-head">
            <span className="spinner" />
            <span className="cc-name ellip">{item.label}</span>
            <span className="chip">{item.title}</span>
            <b className="cc-size">{bytes(item.size)}</b>
          </div>
          <div className="cc-path mono ellip" title={item.path}>
            {itemPath(item)}
          </div>
          <div className="cc-what">{itemAction(item)}</div>
          {state.currentFile && (
            <div className="cc-file mono ellip" title={state.currentFile}>
              {middleTruncate(state.currentFile, 110)}
            </div>
          )}
        </div>
      ) : (
        <div className="clean-current muted">{state.stopping ? "Finishing up…" : "Getting the next item ready…"}</div>
      )}
      <div className="info-box">
        <Info />
        <div>
          Cancel stops safely after the current item. Nothing is left half-deleted while Roomy says it's done.
        </div>
      </div>
      {finished.length > 0 && (
        <>
          <h3 className="loc-title">Done so far</h3>
          <div className="outcomes">
            {finished.map((i) => (
              <OutcomeRow key={i} item={r.items[i]} outcome={r.outcomes[i]} />
            ))}
          </div>
        </>
      )}
    </Dialog>
  );
}

export function summaryTitle(r: CleanRecord, dupes?: DupeResult | null) {
  if (r.finishedAt == null) return "Still cleaning";
  if (r.cancelled) return "Clean stopped";
  if (r.totals.freed + (dupes?.trashed ?? 0) > 0) return "Room made";
  if (r.totals.removed + r.totals.partial > 0 || r.totals.shared > 0) return "Cleaned up";
  return "Nothing was removed";
}

const GROUPS: { key: ItemStatus | "waiting"; title: string }[] = [
  { key: "failed", title: "Couldn't remove" },
  { key: "partial", title: "Partly removed" },
  { key: "skipped", title: "Skipped" },
  { key: "waiting", title: "Not started" },
  { key: "removed", title: "Removed" },
];

/** Everything a finished run did: totals, then each item grouped by what happened. */
export function CleanSummary({ record, dupes }: { record: CleanRecord; dupes?: DupeResult | null }) {
  const t = record.totals;
  const groups = GROUPS.map((g) => ({
    ...g,
    rows: record.items.filter((it) => (record.outcomes[it.index]?.status ?? "waiting") === g.key),
  })).filter((g) => g.rows.length);
  const fails = t.failed + t.partial;
  return (
    <div className="clean-summary">
      <div className="result-hero">
        <div className="amount room-mark">{bytes(t.freed)}</div>
        <div className="muted">freed on your drive</div>
        {dupes && dupes.trashed > 0 && (
          <div className="muted" style={{ marginTop: 6 }}>
            plus {bytes(dupes.trashed)} of duplicate copies moved to the {binName}
          </div>
        )}
        {t.shared > 0 && (
          <div className="muted" style={{ marginTop: 6 }}>
            {bytes(t.shared)} more was removed but is still used by other hard links, so it stays on disk
          </div>
        )}
      </div>
      <div className="clean-stats" data-testid="clean-totals">
        <span>
          <b>{t.removed}</b> removed
        </span>
        {t.partial > 0 && (
          <span>
            <b>{t.partial}</b> partly
          </span>
        )}
        {t.skipped > 0 && (
          <span>
            <b>{t.skipped}</b> skipped
          </span>
        )}
        {t.failed > 0 && (
          <span>
            <b>{t.failed}</b> failed
          </span>
        )}
        <span>
          <b>{count(t.removedFiles)}</b> files
        </span>
        <span className="faint">
          {record.source === "cli" ? "Command line" : "App"} · {when(record.startedAt)}
        </span>
      </div>
      {record.cancelled && (
        <div className="info-box">
          <Info />
          <div>You stopped this clean. Items it hadn't started weren't touched.</div>
        </div>
      )}
      {fails > 0 && (
        <div className="warn-box" style={{ background: "var(--amber-soft)" }}>
          <Info style={{ color: "var(--amber)" }} />
          <div>
            Some files stayed, usually because an app had them open or Windows protects them. That's normal for caches
            of open apps; close the app and clean again to get the rest.
          </div>
        </div>
      )}
      {groups.map((g) => (
        <div className="review-group" key={g.key} data-group={g.key}>
          <h3>
            {g.title} · {g.rows.length}
          </h3>
          <div className="outcomes">
            {g.rows.map((it) => (
              <OutcomeRow key={it.index} item={it} outcome={record.outcomes[it.index]} />
            ))}
          </div>
        </div>
      ))}
      {dupes && (dupes.moved > 0 || dupes.failed.length > 0) && (
        <div className="review-group" data-group="dupes">
          <h3>Duplicate copies · moved to the {binName}</h3>
          <div className="muted" style={{ fontSize: 13 }}>
            {plural(dupes.moved, "copy", "copies")} moved ({bytes(dupes.trashed)}).
            {dupes.failed.length > 0 && ` ${plural(dupes.failed.length, "copy", "copies")} couldn't be moved.`}
          </div>
          {dupes.failed.slice(0, 6).map((f) => (
            <div key={f.path} className="o-fail">
              <span className="mono ellip">{f.path}</span>
              <span className="faint">{f.error}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

function OpenFolderButton() {
  const toasts = useToasts();
  return (
    <button className="btn ghost sm" onClick={() => api.openHistoryFolder().catch((e) => toasts.err(errorText(e)))}>
      <FolderOpen /> Open history folder
    </button>
  );
}

export function CleanSummaryDialog({
  record,
  dupes,
  onClose,
}: {
  record: CleanRecord;
  dupes?: DupeResult | null;
  onClose: () => void;
}) {
  return (
    <Dialog
      wide
      title={summaryTitle(record, dupes)}
      onClose={onClose}
      footer={
        <>
          <OpenFolderButton />
          <span style={{ flex: 1 }} />
          <button className="btn primary" onClick={onClose} data-autofocus>
            Done
          </button>
        </>
      }
    >
      <CleanSummary record={record} dupes={dupes} />
    </Dialog>
  );
}

function entryLine(h: HistoryEntry) {
  const t = h.totals;
  const parts = [plural(t.items, "item")];
  if (t.partial + t.failed > 0) parts.push(`${t.partial + t.failed} with files left`);
  if (t.skipped > 0) parts.push(`${t.skipped} skipped`);
  return parts.join(" · ");
}

/** Past runs from the app and the command line, newest first. */
export function CleanHistoryDialog({ onClose }: { onClose: () => void }) {
  const [list, setList] = useState<HistoryEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<CleanRecord | null>(null);
  const [loading, setLoading] = useState<string | null>(null);
  const toasts = useToasts();

  useEffect(() => {
    api.cleanHistory(200).then(setList, (e) => setError(errorText(e)));
  }, []);

  const show = (id: string) => {
    setLoading(id);
    api
      .cleanHistoryEntry(id)
      .then(setOpen, (e) => toasts.err(errorText(e)))
      .finally(() => setLoading(null));
  };

  if (open) {
    return (
      <Dialog
        wide
        title={summaryTitle(open)}
        description={`${open.source === "cli" ? "Run from the command line" : "Run from the app"} on ${when(open.startedAt)}`}
        onClose={onClose}
        footer={
          <>
            <button className="btn ghost sm" onClick={() => setOpen(null)}>
              <ArrowLeft /> All cleans
            </button>
            <OpenFolderButton />
            <span style={{ flex: 1 }} />
            <button className="btn primary" onClick={onClose} data-autofocus>
              Done
            </button>
          </>
        }
      >
        <CleanSummary record={open} />
      </Dialog>
    );
  }

  return (
    <Dialog
      wide
      title="Clean history"
      description="Every clean, from the app or the command line, with what it removed."
      onClose={onClose}
      footer={
        <>
          <OpenFolderButton />
          <span style={{ flex: 1 }} />
          <button className="btn primary" onClick={onClose} data-autofocus>
            Close
          </button>
        </>
      }
    >
      {error ? (
        <div className="warn-box">
          <Info />
          <div>Roomy couldn't read the history: {error}</div>
        </div>
      ) : !list ? (
        <div className="empty">
          <span className="spinner" />
        </div>
      ) : list.length === 0 ? (
        <div className="empty">
          <History />
          <div>No cleans yet. When you clean, Roomy keeps a record of what it removed here.</div>
        </div>
      ) : (
        <div className="history-list">
          {list.map((h) => (
            <button key={h.id} className="history-row" onClick={() => show(h.id)} disabled={loading != null}>
              <div className="h-main">
                <div className="h-title ellip">{h.titles.join(", ") || "Clean"}</div>
                <div className="h-sub">
                  {when(h.startedAt)} · {entryLine(h)}
                </div>
              </div>
              <span className="chip" title={h.source === "cli" ? "Run with roomy-cli" : "Run from the Roomy app"}>
                {h.source === "cli" ? <Terminal /> : null}
                {h.source === "cli" ? "Command line" : "App"}
              </span>
              {h.finishedAt == null ? (
                <span className="chip warn">Running</span>
              ) : h.cancelled ? (
                <span className="chip">Stopped</span>
              ) : null}
              {loading === h.id ? <span className="spinner" /> : <b className="h-size">{bytes(h.totals.freed)}</b>}
            </button>
          ))}
        </div>
      )}
    </Dialog>
  );
}

/** The hero's compact line while a clean runs: "Cleaning 12 of 30 · 1.2 GB freed". */
export function cleanShort(state: CleanState) {
  const p = cleanProgress(state);
  return `${state.stopping ? "Stopping" : "Cleaning"} ${p.position} of ${p.total} · ${bytes(state.freed)} freed`;
}
