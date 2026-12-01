// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import appCss from "./styles.css?raw";
import appTokens from "./tokens.css?raw";
// The site's stylesheets (allowed for tests in vite.config.ts).
import webCss from "../../web/src/styles/global.css?raw";
import webTokens from "../../web/src/styles/tokens.css?raw";

type Theme = typeof import("./theme");

let reduceMotion = false;

async function load(): Promise<Theme> {
  vi.resetModules();
  return import("./theme");
}

beforeEach(() => {
  reduceMotion = false;
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: q.includes("reduced-motion") ? reduceMotion : true,
    addEventListener: () => {},
  }));
  localStorage.clear();
  delete document.documentElement.dataset.theme;
  document.documentElement.className = "";
});

afterEach(() => {
  vi.unstubAllGlobals();
  delete (document as { startViewTransition?: unknown }).startViewTransition;
});

describe("theme switch", () => {
  it("changes everything in one view transition, with component transitions paused", async () => {
    const t = await load();
    t.initTheme();
    expect(document.documentElement.dataset.theme).toBe("light");

    const seen: string[] = [];
    window.addEventListener("roomy-theme", (e) => seen.push((e as CustomEvent).detail));
    let pausedDuringSwap = false;
    let finish!: () => void;
    const finished = new Promise<void>((r) => (finish = r));
    const start = vi.fn((cb: () => void) => {
      cb();
      pausedDuringSwap = document.documentElement.classList.contains("theme-switching");
      return { finished };
    });
    (document as { startViewTransition?: unknown }).startViewTransition = start;

    t.setThemePref("dark");
    expect(start).toHaveBeenCalledTimes(1);
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(seen).toEqual(["dark"]);
    expect(pausedDuringSwap).toBe(true);

    finish();
    await finished;
    await Promise.resolve();
    expect(document.documentElement.classList.contains("theme-switching")).toBe(false);
  });

  it("switches everything at once without view transitions or with reduced motion", async () => {
    reduceMotion = true;
    const t = await load();
    t.initTheme();
    const start = vi.fn();
    (document as { startViewTransition?: unknown }).startViewTransition = start;
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => frames.push(cb));

    t.setThemePref("dark");
    expect(start).not.toHaveBeenCalled();
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(document.documentElement.classList.contains("theme-switching")).toBe(true);
    frames.forEach((f) => f(0));
    expect(document.documentElement.classList.contains("theme-switching")).toBe(false);
  });

  it("does nothing when the theme doesn't change", async () => {
    const t = await load();
    t.initTheme();
    const start = vi.fn();
    (document as { startViewTransition?: unknown }).startViewTransition = start;
    t.setThemePref("light");
    expect(start).not.toHaveBeenCalled();
    expect(document.documentElement.classList.contains("theme-switching")).toBe(false);
  });
});

describe("one timing for theme switches, in the app and on the site", () => {
  const flat = (s: string) => s.replace(/\s+/g, " ");
  it.each([
    ["app", appCss, appTokens],
    ["site", webCss, webTokens],
  ])("%s", (_, css, tokens) => {
    expect(flat(tokens)).toContain("--theme-dur: var(--dur-base);");
    expect(flat(tokens)).toContain("--theme-ease: var(--ease);");
    expect(flat(css)).toContain(
      ":root.theme-switching *, :root.theme-switching *::before, :root.theme-switching *::after { transition: none !important; }",
    );
    expect(flat(css)).toContain(
      "::view-transition-old(root), ::view-transition-new(root) { animation-duration: var(--theme-dur); animation-timing-function: var(--theme-ease); }",
    );
  });
});
