// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import prompt from "../agent-prompt.md?raw";
import { CopyForAgents } from "./AgentPrompt";
import { ToastProvider } from "./Toasts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
const writeText = vi.fn(async () => {});

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  writeText.mockClear();
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  document.body.innerHTML = "";
});

const btn = (label: string) =>
  [...document.querySelectorAll("button")].find((b) => b.textContent?.trim() === label || b.getAttribute("aria-label") === label)!;

describe("Copy for agents", () => {
  it("copies the whole agent prompt in one click and says so", async () => {
    await act(async () =>
      root.render(
        <ToastProvider>
          <CopyForAgents />
        </ToastProvider>,
      ),
    );
    expect(prompt.length).toBeGreaterThan(0);
    await act(async () => btn("Copy for agents").click());
    expect(writeText).toHaveBeenCalledWith(prompt);
    expect(document.querySelector(".toast.ok")?.textContent).toContain("Copied the prompt");
  });

  it("shows the prompt and copies from there too", async () => {
    await act(async () =>
      root.render(
        <ToastProvider>
          <CopyForAgents />
        </ToastProvider>,
      ),
    );
    await act(async () => btn("Show prompt").click());
    expect(document.querySelector('[data-testid="agent-prompt"]')?.textContent).toBe(prompt);
    await act(async () => btn("Copy prompt").click());
    expect(writeText).toHaveBeenCalledTimes(1);
  });

  it("says so when the clipboard refuses", async () => {
    writeText.mockRejectedValueOnce(new Error("denied"));
    (document as { execCommand?: unknown }).execCommand = () => false;
    await act(async () =>
      root.render(
        <ToastProvider>
          <CopyForAgents />
        </ToastProvider>,
      ),
    );
    await act(async () => btn("Copy for agents").click());
    expect(document.querySelector(".toast.err")?.textContent).toContain("Couldn't copy");
  });
});
