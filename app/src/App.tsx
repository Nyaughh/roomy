import { useCallback, useEffect, useState } from "react";
import { api, errorText, onLiveEvent, onScanDone, type AppInfo, type Summary } from "./api";
import { fromStatus, initialLive, liveAfter, summaryAfter, type Live } from "./live";
import { Home } from "./components/Home";
import { Results } from "./components/Results";
import { Scanning } from "./components/Scanning";
import { TitleBar } from "./components/TitleBar";
import { ToastProvider, useToasts } from "./components/Toasts";
import { UpdaterProvider } from "./components/Updater";

type Screen = { kind: "home" } | { kind: "scanning"; path: string } | { kind: "results" };

function Main() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [screen, setScreen] = useState<Screen>({ kind: "home" });
  const [summary, setSummary] = useState<Summary | null>(null);
  // Bumped per scan so result views start fresh (node ids change).
  const [scanKey, setScanKey] = useState(0);
  const [live, setLive] = useState<Live>(initialLive);
  const toasts = useToasts();

  // Keep the numbers fresh: folder changes, free space and what's out of date.
  useEffect(() => {
    const un = onLiveEvent((e) => {
      setSummary((s) => summaryAfter(s, e));
      setLive((l) => liveAfter(l, e));
    });
    return () => {
      void un.then((f) => f());
    };
  }, []);

  // A new scan (or a restored one) starts with the backend's own view of what's live.
  useEffect(() => {
    if (!summary) return;
    let alive = true;
    api.liveStatus().then(
      (st) => {
        if (alive && st) setLive((l) => fromStatus(l, st));
      },
      () => {},
    );
    return () => {
      alive = false;
    };
    // Only when the scanned root changes, not on every live update.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scanKey, summary?.rootPath]);

  useEffect(() => {
    api.appInfo().then(setInfo, () => {});
    // Restore an existing scan (e.g. after a dev reload).
    api.summary().then((s) => {
      if (s) {
        setSummary(s);
        setScreen({ kind: "results" });
      }
    });
  }, []);

  useEffect(() => {
    const un = onScanDone((d) => {
      if (d.ok && d.summary) {
        setSummary(d.summary);
        setLive(initialLive);
        setScanKey((k) => k + 1);
        setScreen({ kind: "results" });
      } else if (!d.cancelled) {
        toasts.err(d.error ?? "The scan didn't finish.");
        setScreen({ kind: "home" });
      }
    });
    return () => {
      void un.then((f) => f());
    };
  }, [toasts]);

  const scan = useCallback(
    (path: string) => {
      setScreen({ kind: "scanning", path });
      api.startScan(path).catch((e) => {
        toasts.err(errorText(e));
        setScreen({ kind: "home" });
      });
    },
    [toasts],
  );

  const home = useCallback(() => {
    void api.closeScan();
    setSummary(null);
    setScreen({ kind: "home" });
  }, []);

  if (screen.kind === "scanning") {
    return <Scanning path={screen.path} onCancel={() => setScreen(summary ? { kind: "results" } : { kind: "home" })} />;
  }
  if (screen.kind === "results" && summary) {
    return (
      <Results
        key={scanKey}
        info={info}
        summary={summary}
        live={live}
        setSummary={setSummary}
        onRescan={() => scan(summary.rootPath)}
        onHome={home}
      />
    );
  }
  return <Home info={info} onScan={scan} />;
}

export function App() {
  return (
    <ToastProvider>
      <UpdaterProvider>
        <div className="frame">
          <TitleBar />
          <div className="frame-body">
            <Main />
          </div>
        </div>
      </UpdaterProvider>
    </ToastProvider>
  );
}
