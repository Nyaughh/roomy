import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

/** macOS keeps its own traffic lights over our bar; elsewhere we draw the buttons. */
export const isMac = navigator.userAgent.includes("Mac");
const isWindows = navigator.userAgent.includes("Windows");

/** Set before first paint so layout (and --titlebar-h) is right from the start. */
export function initWindowChrome() {
  document.documentElement.dataset.platform = isMac ? "mac" : isWindows ? "windows" : "linux";
}

/**
 * The strip across the top of the window. Drag it to move the window,
 * double-click it to maximize or restore. Windows and Linux get our own
 * minimize / maximize / close buttons; macOS keeps the native traffic lights.
 */
export function TitleBar() {
  const [maximized, setMaximized] = useState(false);
  const [focused, setFocused] = useState(true);
  const maxRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const win = getCurrentWindow();
    const sync = () => {
      win.isMaximized().then(setMaximized, () => {});
    };
    sync();
    const unResize = win.onResized(sync);
    const unFocus = win.onFocusChanged(({ payload }) => setFocused(payload));
    return () => {
      void unResize.then((f) => f());
      void unFocus.then((f) => f());
    };
  }, []);

  // Windows 11 shows snap layouts when the system thinks the pointer is over a
  // maximize button. Tell the native side where ours is.
  useEffect(() => {
    if (!isWindows) return;
    const el = maxRef.current;
    if (!el) return;
    const report = () => {
      const r = el.getBoundingClientRect();
      invoke("set_maximize_button_rect", {
        x: r.left,
        y: r.top,
        width: r.width,
        height: r.height,
        scale: window.devicePixelRatio,
      }).catch(() => {});
    };
    report();
    const ro = new ResizeObserver(report);
    ro.observe(el);
    ro.observe(document.documentElement);
    // Moving to a screen with another scale changes physical pixels only.
    const unScale = getCurrentWindow().onScaleChanged(report);
    return () => {
      ro.disconnect();
      void unScale.then((f) => f());
    };
  }, []);

  // Hover and press states for the maximize button come from the native side
  // while snap layouts own the pointer there.
  const [nativeMax, setNativeMax] = useState<"" | "hover" | "pressed">("");
  useEffect(() => {
    if (!isWindows) return;
    const un = listen<string>("maximize-button-state", ({ payload }) =>
      setNativeMax(payload === "hover" || payload === "pressed" ? payload : ""),
    );
    return () => {
      void un.then((f) => f());
    };
  }, []);

  const win = () => getCurrentWindow();

  return (
    <div className={`titlebar${focused ? "" : " blurred"}`} data-tauri-drag-region="deep">
      <span className="tb-title">Roomy</span>
      {!isMac && (
        <div className="tb-controls" role="group" aria-label="Window">
          <button
            type="button"
            className="tb-btn"
            aria-label="Minimize"
            title="Minimize"
            onClick={() => void win().minimize()}
          >
            <svg viewBox="0 0 10 10" aria-hidden="true">
              <path d="M0 5.5h10" />
            </svg>
          </button>
          <button
            type="button"
            ref={maxRef}
            className={`tb-btn${nativeMax ? ` is-${nativeMax}` : ""}`}
            aria-label={maximized ? "Restore" : "Maximize"}
            title={maximized ? "Restore Down" : "Maximize"}
            onClick={() => void win().toggleMaximize()}
          >
            {maximized ? (
              <svg viewBox="0 0 10 10" aria-hidden="true">
                <path d="M2.5 2.5V.5h7v7h-2" />
                <rect x=".5" y="2.5" width="7" height="7" />
              </svg>
            ) : (
              <svg viewBox="0 0 10 10" aria-hidden="true">
                <rect x=".5" y=".5" width="9" height="9" />
              </svg>
            )}
          </button>
          <button
            type="button"
            className="tb-btn close"
            aria-label="Close"
            title="Close"
            onClick={() => void win().close()}
          >
            <svg viewBox="0 0 10 10" aria-hidden="true">
              <path d="M.5.5l9 9M9.5.5l-9 9" />
            </svg>
          </button>
        </div>
      )}
    </div>
  );
}
