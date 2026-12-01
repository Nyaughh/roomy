// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import appCss from "../styles.css?raw";
import tokens from "../tokens.css?raw";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The icon cache, mocked: tests pick what useIcon returns per key.
const icons = new Map<string, string | null | undefined>();
vi.mock("../icons", () => ({
  useIcon: (key: string | null) => (key ? icons.get(key) : null),
  markBroken: vi.fn(),
}));

const { EntityIcon } = await import("./EntityIcon");

const PNG = "data:image/png;base64,iVBORw0KGgo=";
const JPEG = "data:image/jpeg;base64,/9j/4AAQ";

let host: HTMLDivElement;
let root: Root;
let style: HTMLStyleElement;

beforeEach(() => {
  style = document.createElement("style");
  style.textContent = tokens + "\n" + appCss;
  document.head.appendChild(style);
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  icons.clear();
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  style.remove();
  delete document.documentElement.dataset.theme;
});

const render = (ui: React.ReactNode) => act(() => root.render(ui));
const avatar = () => host.querySelector<HTMLElement>(".avatar")!;
const transparent = (c: string) => c === "" || c === "transparent" || c === "rgba(0, 0, 0, 0)";

describe("app icons without a box", () => {
  for (const theme of ["light", "dark"]) {
    it(`shows the real icon on its own (${theme})`, () => {
      document.documentElement.dataset.theme = theme;
      icons.set("steam:1", PNG);
      render(<EntityIcon name="Overwatch" viz="pistachio" iconKey="steam:1" />);
      const el = avatar();
      expect(el.className).toContain("has-icon");
      expect(el.getAttribute("style")).toBeNull(); // no tinted tile
      const cs = getComputedStyle(el);
      expect(transparent(cs.backgroundColor)).toBe(true);
      expect(cs.backgroundImage === "" || cs.backgroundImage === "none").toBe(true);
      expect(cs.boxShadow === "" || cs.boxShadow === "none").toBe(true);
      // Same 30px square as before, so names line up with the rest of the list.
      expect(cs.width).toBe("30px");
      expect(cs.height).toBe("30px");
      const img = el.querySelector("img")!;
      expect(img.getAttribute("src")).toBe(PNG);
      expect(getComputedStyle(img).width).toBe("100%");
    });

    it(`falls back to the initial with no box (${theme})`, () => {
      document.documentElement.dataset.theme = theme;
      icons.set("steam:2", null);
      render(<EntityIcon name="valorant" viz="lilac" iconKey="steam:2" />);
      const el = avatar();
      expect(el.textContent).toBe("V");
      expect(el.className).toContain("letter");
      expect(el.querySelector("img")).toBeNull();
      expect(el.style.background).toBe("");
      expect(el.style.color).toBe("var(--viz-lilac-deep)");
      const cs = getComputedStyle(el);
      expect(transparent(cs.backgroundColor)).toBe(true);
      expect(cs.boxShadow === "" || cs.boxShadow === "none").toBe(true);
    });
  }

  it("uses the initial when there's no icon key at all, and a glyph for names without letters", () => {
    render(<EntityIcon name="  ~~" viz="stone" iconKey={null} />);
    expect(avatar().textContent).toBe("?");
    expect(avatar().className).toContain("letter");
  });

  it("keeps the space empty while the icon loads (no letter flash)", () => {
    render(<EntityIcon name="PEAK" viz="pistachio" iconKey="steam:3" />);
    expect(avatar().className).toContain("loading");
    expect(avatar().textContent).toBe("");
  });

  it("launcher art keeps only its own rounded corners", () => {
    icons.set("steam:4", JPEG);
    render(<EntityIcon name="PEAK" viz="pistachio" iconKey="steam:4" />);
    expect(avatar().className).toContain("art");
    expect(avatar().getAttribute("style")).toBeNull();
  });
});

describe("icon CSS", () => {
  // Every rule that targets .avatar, with its declarations.
  const rules = [...appCss.matchAll(/([^{}]*\.avatar[^{}]*)\{([^}]*)\}/g)].map((m) => ({ sel: m[1].trim(), body: m[2] }));

  it("no rule paints a tile behind icons or letters, in either theme", () => {
    for (const r of rules) {
      if (/hatched/.test(r.sel)) continue; // the "hidden & reserved" swatch isn't an app icon
      const paints = /(^|\s|;)(background(-color|-image)?|box-shadow|border):(?!\s*none\b)/.test(r.body);
      expect(paints, `${r.sel} paints a box`).toBe(false);
    }
    expect(rules.some((r) => /data-theme/.test(r.sel))).toBe(false);
  });

  it("explicitly clears the tile for icons, letters and loading", () => {
    const clear = rules.find((r) => r.sel.includes(".avatar.has-icon") && r.sel.includes(".avatar.letter"));
    expect(clear?.body).toMatch(/background:\s*none/);
    expect(clear?.body).toMatch(/box-shadow:\s*none/);
  });
});
