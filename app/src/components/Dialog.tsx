import { Component, useEffect, useId, useRef, type ErrorInfo, type ReactNode } from "react";
import { createPortal } from "react-dom";

// Open dialogs, innermost last. Only the innermost one reacts to keys.
const stack: symbol[] = [];

/**
 * Modal dialog with focus trapping, Escape and backdrop click to close.
 *
 * It renders into document.body, so no scroll container or transformed
 * ancestor can move it, and its height is capped by the window so the
 * dialog (and its buttons) are always on screen however long the content is.
 */
export function Dialog({
  title,
  description,
  children,
  footer,
  onClose,
  wide,
}: {
  title: ReactNode;
  description?: ReactNode;
  children?: ReactNode;
  footer?: ReactNode;
  onClose: () => void;
  wide?: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const descId = useId();
  // Callers often pass a new function every render. Keep the latest one
  // without re-running the effect, which would steal focus on each render.
  const closeRef = useRef(onClose);
  useEffect(() => {
    closeRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    const me = Symbol("dialog");
    stack.push(me);
    const prev = document.activeElement as HTMLElement | null;
    const el = ref.current;
    const focusables = () =>
      Array.from(
        el?.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled), [tabindex='0']") ?? [],
      );
    // Focus the safest action (Cancel is rendered first in footers).
    const first = el?.querySelector<HTMLElement>("[data-autofocus]:not(:disabled)") ?? focusables()[0] ?? el;
    first?.focus({ preventScroll: true });
    const onKey = (e: KeyboardEvent) => {
      if (stack[stack.length - 1] !== me) return;
      if (e.key === "Escape") {
        e.stopPropagation();
        e.preventDefault();
        closeRef.current();
      } else if (e.key === "Tab") {
        const list = focusables();
        if (!list.length) {
          e.preventDefault();
          return;
        }
        const head = list[0];
        const last = list[list.length - 1];
        const inside = el?.contains(document.activeElement);
        if (e.shiftKey && (document.activeElement === head || !inside)) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && (document.activeElement === last || !inside)) {
          e.preventDefault();
          head.focus();
        }
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      const i = stack.indexOf(me);
      if (i >= 0) stack.splice(i, 1);
      if (prev?.isConnected) prev.focus({ preventScroll: true });
    };
  }, []);

  return createPortal(
    <div
      className="overlay"
      data-testid="dialog-overlay"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) closeRef.current();
      }}
    >
      <div
        className={`dialog${wide ? " wide" : ""}`}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={description ? descId : undefined}
        tabIndex={-1}
        ref={ref}
      >
        <DialogBoundary onClose={() => closeRef.current()}>
          <div className="dialog-head">
            <h2 id={titleId}>{title}</h2>
            {description && <p id={descId}>{description}</p>}
          </div>
          {children && <div className="dialog-body">{children}</div>}
          {footer && <div className="dialog-foot">{footer}</div>}
        </DialogBoundary>
      </div>
    </div>,
    document.body,
  );
}

/** If a dialog's content throws, show a way out instead of a dead overlay. */
class DialogBoundary extends Component<{ children: ReactNode; onClose: () => void }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  componentDidCatch(error: unknown, info: ErrorInfo) {
    console.error("Dialog content failed to render", error, info.componentStack);
  }

  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <>
        <div className="dialog-head">
          <h2>Something went wrong</h2>
          <p>Roomy couldn't show this. Nothing was changed.</p>
        </div>
        <div className="dialog-foot">
          <button className="btn primary" onClick={this.props.onClose} data-autofocus>
            Close
          </button>
        </div>
      </>
    );
  }
}
