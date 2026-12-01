export type ThemePref = "system" | "dark" | "light";

const KEY = "roomy-theme";
const media = window.matchMedia("(prefers-color-scheme: light)");
const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

export function getThemePref(): ThemePref {
  const v = localStorage.getItem(KEY);
  // Light first (brand v2); "system" and "dark" are opt-in.
  return v === "dark" || v === "system" ? v : "light";
}

function resolve(pref: ThemePref): "dark" | "light" {
  return pref === "system" ? (media.matches ? "light" : "dark") : pref;
}

function swap(theme: "dark" | "light") {
  document.documentElement.dataset.theme = theme;
  // Listeners (the treemap canvas) redraw synchronously, so the new colours
  // are in place before the transition captures the new look.
  window.dispatchEvent(new CustomEvent("roomy-theme", { detail: theme }));
}

/**
 * Switch the theme so the whole window changes together, on one duration and
 * easing (--theme-dur / --theme-ease): a single cross-fade of everything,
 * canvas included. Components' own colour transitions are paused meanwhile
 * (.theme-switching), so none of them animates on its own schedule. Without
 * view transitions, or with reduced motion, everything switches at once.
 */
function apply(pref: ThemePref, animate: boolean) {
  const theme = resolve(pref);
  const root = document.documentElement;
  if (root.dataset.theme === theme) return;
  // At startup nothing is on screen yet, so there's nothing to animate.
  if (!animate) {
    swap(theme);
    return;
  }
  root.classList.add("theme-switching");
  const done = () => root.classList.remove("theme-switching");
  if (typeof document.startViewTransition === "function" && !reduceMotion.matches) {
    const vt = document.startViewTransition(() => swap(theme));
    vt.finished.finally(done);
    return;
  }
  swap(theme);
  // Apply the new colours with transitions paused, then turn them back on.
  void getComputedStyle(root).color;
  requestAnimationFrame(done);
}

export function setThemePref(pref: ThemePref) {
  localStorage.setItem(KEY, pref);
  apply(pref, true);
}

export function initTheme() {
  apply(getThemePref(), false);
  media.addEventListener("change", () => {
    if (getThemePref() === "system") apply("system", true);
  });
}

export function currentTheme(): "dark" | "light" {
  return document.documentElement.dataset.theme === "light" ? "light" : "dark";
}
