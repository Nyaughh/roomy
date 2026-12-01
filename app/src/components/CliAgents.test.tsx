// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import prompt from "../agent-prompt.md?raw";
import type { AppInfo, CliStatus } from "../api";
import { initialLive } from "../live";
import { summary } from "../test-fixtures";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// Tauri, mocked: invoke answers from `answers` (a thrown error becomes a rejection).
const answers: Record<string, (args?: Record<string, unknown>) => unknown> = {};
const calls: string[] = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push(cmd);
    const a = answers[cmd];
    return a ? a(args) : null;
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
const openUrl = vi.fn<(url: string) => Promise<void>>(async () => {});
vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: vi.fn(), openUrl: (url: string) => openUrl(url) }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn(async () => null) }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
// The theme module (via Results and Home) reads matchMedia on import.
vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }));

const { CliAgentsDialog, CLI_COMMANDS, CLI_DOCS_URL, macLinkCommand } = await import("./CliAgents");
const { Suggestions } = await import("./Suggestions");
const { Home } = await import("./Home");
const { Results } = await import("./Results");
const { ToastProvider } = await import("./Toasts");

let host: HTMLDivElement;
let root: Root;
const writeText = vi.fn<(text: string) => Promise<void>>(async () => {});

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  calls.length = 0;
  for (const k of Object.keys(answers)) delete answers[k];
  writeText.mockReset();
  writeText.mockImplementation(async () => {});
  openUrl.mockClear();
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  document.body.innerHTML = "";
});

const flush = () => act(async () => {});
const btn = (label: string) =>
  [...document.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === label || b.getAttribute("aria-label") === label,
  );
const click = async (b: Element | undefined) => {
  if (!b) throw new Error("no such button");
  await act(async () => (b as HTMLElement).click());
  await flush();
};
const statusText = () => document.querySelector('[data-testid="cli-status"]')?.textContent ?? "";
const toast = (kind: "ok" | "err") => document.querySelector(`.toast.${kind}`)?.textContent ?? "";

async function openPanel(status: CliStatus | Error, platform: AppInfo["platform"] = "windows") {
  answers.cli_status = () => {
    if (status instanceof Error) throw status;
    return status;
  };
  const onClose = vi.fn();
  await act(async () =>
    root.render(
      <ToastProvider>
        <CliAgentsDialog platform={platform} onClose={onClose} />
      </ToastProvider>,
    ),
  );
  await flush();
  return onClose;
}

const WIN_PATH = "C:\\Users\\me\\AppData\\Local\\Roomy\\roomy-cli.exe";
const MAC_PATH = "/Applications/Roomy.app/Contents/MacOS/roomy-cli";

describe("CLI & agents panel", () => {
  it("asks where roomy-cli is once, when it opens, and says a new terminal finds it", async () => {
    await openPanel({ path: WIN_PATH, exists: true, onPath: true });
    expect(calls.filter((c) => c === "cli_status")).toHaveLength(1);
    expect(statusText()).toContain("roomy-cli is ready");
    expect(statusText()).toContain("A new terminal finds it");
    expect(statusText()).toContain(WIN_PATH);
    expect(statusText()).not.toContain("won't find it");
    expect(document.body.textContent).toContain("open a new terminal so it picks up roomy-cli");
  });

  it("on Windows, says the installer adds the folder to the user PATH when it's missing", async () => {
    await openPanel({ path: WIN_PATH, exists: true, onPath: false }, "windows");
    expect(statusText()).toContain("a new terminal won't find it");
    expect(statusText()).toContain(WIN_PATH);
    expect(statusText()).toContain("installer adds this folder to your user PATH");
  });

  it("on a Mac, gives the link command for the real path, with a copy button", async () => {
    await openPanel({ path: MAC_PATH, exists: true, onPath: false }, "macos");
    const cmd = macLinkCommand(MAC_PATH);
    expect(cmd).toBe(`sudo mkdir -p /usr/local/bin && sudo ln -sfn "${MAC_PATH}" /usr/local/bin/roomy-cli`);
    expect(statusText()).toContain("/usr/local/bin/roomy-cli");
    expect(statusText()).toContain(cmd);
    await click(btn(`Copy ${cmd}`));
    expect(writeText).toHaveBeenCalledWith(cmd);
  });

  it("says so when roomy-cli is missing, or when the check fails", async () => {
    await openPanel({ path: WIN_PATH, exists: false, onPath: false });
    expect(statusText()).toContain("isn't next to the app");
    expect(statusText()).toContain("Reinstall Roomy");
    act(() => root.unmount());
    root = createRoot(host);
    await openPanel(new Error("no exe"));
    expect(statusText()).toContain("Couldn't check where roomy-cli is: no exe");
  });

  it("copies each key command with its own button", async () => {
    await openPanel({ path: WIN_PATH, exists: true, onPath: true });
    const cmds = CLI_COMMANDS.map((c) => c.cmd);
    expect(cmds).toEqual([
      "roomy-cli suggest",
      "roomy-cli clean <id>",
      "roomy-cli clean <id> --yes",
      "roomy-cli scan <path>",
      "roomy-cli biggest <path>",
      "roomy-cli history",
    ]);
    for (const c of cmds) {
      const b = btn(`Copy ${c}`);
      await click(b);
      expect(writeText).toHaveBeenLastCalledWith(c);
      expect(b?.getAttribute("title")).toBe("Copied");
    }
    expect(document.body.textContent).toContain("--json");
  });

  it("copies the whole agent prompt in one click, and shows it on request", async () => {
    await openPanel({ path: WIN_PATH, exists: true, onPath: true });
    expect(prompt.length).toBeGreaterThan(0);
    await click(btn("Copy for agents"));
    expect(writeText).toHaveBeenCalledWith(prompt);
    expect(toast("ok")).toContain("Copied the prompt");
    expect(document.querySelector('[data-testid="agent-prompt"]')).toBeNull();
    await click(btn("Show the prompt"));
    expect(document.querySelector('[data-testid="agent-prompt"]')?.textContent).toBe(prompt);
    await click(btn("Hide the prompt"));
    expect(document.querySelector('[data-testid="agent-prompt"]')).toBeNull();
  });

  it("says so when the clipboard refuses", async () => {
    writeText.mockRejectedValueOnce(new Error("denied"));
    (document as { execCommand?: unknown }).execCommand = () => false;
    await openPanel({ path: WIN_PATH, exists: true, onPath: true });
    await click(btn("Copy for agents"));
    expect(toast("err")).toContain("Couldn't copy");
  });

  it("installs the skill and shows where it went", async () => {
    const path = "C:\\Users\\me\\.agents\\skills\\roomy\\SKILL.md";
    answers.install_skill = () => path;
    await openPanel({ path: WIN_PATH, exists: true, onPath: true });
    await click(btn("Install skill"));
    expect(calls).toContain("install_skill");
    expect(toast("ok")).toContain(path);
  });

  it("shows the reason when installing the skill is refused", async () => {
    answers.install_skill = () => {
      throw "Roomy is running as administrator; install the skill from a normal Roomy or with `roomy-cli skill install`.";
    };
    await openPanel({ path: WIN_PATH, exists: true, onPath: true });
    await click(btn("Install skill"));
    expect(toast("err")).toContain("running as administrator");
    expect(btn("Install skill")?.hasAttribute("disabled")).toBe(false);
  });

  it("opens the command-line docs in the browser, and closes", async () => {
    const onClose = await openPanel({ path: WIN_PATH, exists: true, onPath: true });
    await click(btn("Command-line docs"));
    expect(openUrl).toHaveBeenCalledWith(CLI_DOCS_URL);
    expect(CLI_DOCS_URL).toBe("https://github.com/Nyaughh/roomy#command-line-roomy-cli");
    await click(btn("Close"));
    expect(onClose).toHaveBeenCalled();
  });
});

describe("ways to the panel", () => {
  it("Suggestions has no Copy for agents button, only a quiet CLI & agents link", async () => {
    const onOpenCli = vi.fn();
    await act(async () =>
      root.render(
        <ToastProvider>
          <Suggestions
            summary={summary()}
            suggestions={[]}
            loading={false}
            reload={() => {}}
            onSummary={() => {}}
            isAdmin={false}
            onOpenCli={onOpenCli}
          />
        </ToastProvider>,
      ),
    );
    await flush();
    expect(btn("Copy for agents")).toBeUndefined();
    const link = btn("CLI & agents");
    expect(link?.classList.contains("link")).toBe(true);
    await click(link);
    expect(onOpenCli).toHaveBeenCalledTimes(1);
  });

  const info: AppInfo = { elevated: false, platform: "windows", version: "0.1.5", home: null };

  it("the sidebar has a CLI & agents entry that opens the panel", async () => {
    answers.cli_status = () => ({ path: WIN_PATH, exists: true, onPath: true });
    answers.get_suggestions = () => [];
    await act(async () =>
      root.render(
        <ToastProvider>
          <Results
            info={info}
            summary={summary()}
            live={initialLive}
            setSummary={() => {}}
            onRescan={() => {}}
            onHome={() => {}}
          />
        </ToastProvider>,
      ),
    );
    await flush();
    const entry = document.querySelector<HTMLButtonElement>(".sidebar .cli-entry");
    expect(entry?.textContent?.trim()).toBe("CLI & agents");
    expect(calls).not.toContain("cli_status");
    await click(entry!);
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe("CLI & agents");
    expect(statusText()).toContain("roomy-cli is ready");
  });

  it("the home screen has one too", async () => {
    answers.list_volumes = () => [];
    answers.cli_status = () => ({ path: WIN_PATH, exists: true, onPath: true });
    await act(async () =>
      root.render(
        <ToastProvider>
          <Home info={info} onScan={() => {}} />
        </ToastProvider>,
      ),
    );
    await flush();
    await click(btn("CLI & agents"));
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe("CLI & agents");
  });
});
