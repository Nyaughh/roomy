// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import css from "../styles.css?raw";
import { Dialog } from "./Dialog";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  // Mimic the app: dialogs are declared deep inside a scrolling page.
  host = document.createElement("div");
  host.className = "page";
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  document.body.innerHTML = "";
});

const render = (ui: React.ReactNode) => act(() => root.render(ui));
const overlay = () => document.querySelector<HTMLElement>(".overlay");
const key = (k: string, init: KeyboardEventInit = {}) =>
  act(() => {
    document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, ...init }));
  });

function longList(n: number) {
  return Array.from({ length: n }, (_, i) => <div key={i}>C:\cache\item-{i}</div>);
}

describe("Dialog", () => {
  it("renders on document.body, outside the page that declared it", () => {
    render(
      <Dialog title="Clean up?" onClose={() => {}} footer={<button data-autofocus>Cancel</button>}>
        {longList(500)}
      </Dialog>,
    );
    expect(overlay()?.parentElement).toBe(document.body);
    expect(host.querySelector(".overlay")).toBeNull();
    expect(document.querySelector('[role="dialog"]')?.getAttribute("aria-labelledby")).toBeTruthy();
  });

  it("closes with Escape and with a click on the backdrop", () => {
    const onClose = vi.fn();
    render(
      <Dialog title="Clean up?" onClose={onClose} footer={<button data-autofocus>Cancel</button>}>
        {longList(3)}
      </Dialog>,
    );
    key("Escape");
    expect(onClose).toHaveBeenCalledTimes(1);
    act(() => overlay()!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
    expect(onClose).toHaveBeenCalledTimes(2);
    // Clicks inside the dialog don't close it.
    act(() => document.querySelector(".dialog")!.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("uses the latest onClose without stealing focus on every render", () => {
    const calls: number[] = [];
    let bump = () => {};
    function Host() {
      const [n, setN] = useState(0);
      bump = () => setN((x) => x + 1);
      return (
        <Dialog
          title="Clean up?"
          // A new function on every render, like the callers pass.
          onClose={() => calls.push(n)}
          footer={
            <>
              <button data-autofocus>Cancel</button>
              <button id="go">Clean</button>
            </>
          }
        />
      );
    }
    render(<Host />);
    expect(document.activeElement?.textContent).toBe("Cancel");
    act(() => document.getElementById("go")!.focus());
    act(() => bump());
    act(() => bump());
    expect(document.activeElement?.id).toBe("go");
    key("Escape");
    expect(calls).toEqual([2]);
  });

  it("only the most recently opened dialog reacts to Escape", () => {
    const first = vi.fn();
    const second = vi.fn();
    render(<Dialog title="First" onClose={first} />);
    render(
      <>
        <Dialog title="First" onClose={first} />
        <Dialog title="Second" onClose={second} />
      </>,
    );
    key("Escape");
    expect(second).toHaveBeenCalledTimes(1);
    expect(first).not.toHaveBeenCalled();
  });

  it("keeps a way out when its content throws", () => {
    const onClose = vi.fn();
    const spy = vi.spyOn(console, "error").mockImplementation(() => {});
    function Broken(): React.ReactNode {
      throw new Error("bad item");
    }
    render(
      <Dialog title="Clean up?" onClose={onClose}>
        <Broken />
      </Dialog>,
    );
    spy.mockRestore();
    const close = [...document.querySelectorAll("button")].find((b) => b.textContent === "Close");
    expect(close).toBeTruthy();
    act(() => close!.click());
    expect(onClose).toHaveBeenCalledTimes(1);
    key("Escape");
    expect(onClose).toHaveBeenCalledTimes(2);
  });
});

// jsdom has no layout, so guard the CSS that keeps a long dialog on screen.
// The bug: `.overlay` was a grid with place-items: center, so a tall dialog
// grew its row and was centered far below the window, leaving only the
// dimmed backdrop visible.
describe("dialog layout CSS", () => {
  const rule = (sel: string) => {
    const m = css.match(new RegExp(`(?:^|\\n)${sel.replace(".", "\\.")} \\{([^}]*)\\}`));
    if (!m) throw new Error(`no rule for ${sel}`);
    return m[1];
  };

  it("centers with auto margins in a scrollable flex overlay", () => {
    const o = rule(".overlay");
    expect(o).toMatch(/display:\s*flex/);
    expect(o).not.toMatch(/display:\s*grid/);
    expect(o).toMatch(/overflow:\s*auto/);
    expect(rule(".dialog")).toMatch(/margin:\s*auto/);
  });

  it("caps the dialog height by the window, not by its own content", () => {
    expect(rule(".dialog")).toMatch(/max-height:[^;]*100vh/);
    expect(rule(".dialog-body")).toMatch(/overflow:\s*auto/);
    expect(rule(".dialog-body")).toMatch(/min-height:\s*0/);
  });
});
