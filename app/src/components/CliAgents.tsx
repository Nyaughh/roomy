import { useEffect, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Bot, Check, CircleAlert, CircleCheck, Copy, ExternalLink, Eye, EyeOff, Info, Sparkles } from "lucide-react";
import { api, errorText, type AppInfo, type CliStatus } from "../api";
import { agentPrompt, copyText } from "./AgentPrompt";
import { Dialog } from "./Dialog";
import { useToasts } from "./Toasts";

/** The README's command-line section. */
export const CLI_DOCS_URL = "https://github.com/Nyaughh/roomy#command-line-roomy-cli";

export const CLI_COMMANDS: { cmd: string; what: string }[] = [
  { cmd: "roomy-cli suggest", what: "What Roomy suggests cleaning, each with an id." },
  { cmd: "roomy-cli clean <id>", what: "A dry run: lists exactly what would go. Deletes nothing." },
  { cmd: "roomy-cli clean <id> --yes", what: "The same clean, for real." },
  { cmd: "roomy-cli scan <path>", what: "Totals and the biggest things directly inside a folder or drive." },
  { cmd: "roomy-cli biggest <path>", what: "The biggest folders and files anywhere under a path." },
  { cmd: "roomy-cli history", what: "Past cleans, from the app and the CLI." },
];

type Platform = AppInfo["platform"] | undefined;

/** The command that links roomy-cli into /usr/local/bin on a Mac. */
export function macLinkCommand(path: string): string {
  return `sudo mkdir -p /usr/local/bin && sudo ln -sfn "${path}" /usr/local/bin/roomy-cli`;
}

/**
 * "CLI & agents": the prompt for AI agents, the skill, and where roomy-cli is.
 * Asks the backend where the CLI is once, when it opens. No polling.
 */
export function CliAgentsDialog({ platform, onClose }: { platform: Platform; onClose: () => void }) {
  const toasts = useToasts();
  const [status, setStatus] = useState<CliStatus | null>(null);
  const [statusErr, setStatusErr] = useState<string | null>(null);
  const [showPrompt, setShowPrompt] = useState(false);
  const [installing, setInstalling] = useState(false);
  // The last thing copied, to show a check on its button.
  const [copied, setCopied] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    api.cliStatus().then(
      (s) => live && setStatus(s),
      (e) => live && setStatusErr(errorText(e)),
    );
    return () => {
      live = false;
    };
  }, []);

  const copy = (key: string, text: string, ok?: string) =>
    copyText(text).then(
      () => {
        setCopied(key);
        if (ok) toasts.ok(ok);
      },
      () => toasts.err("Couldn't copy. Select the text and copy it instead."),
    );

  const copyPrompt = () => copy("prompt", agentPrompt, "Copied the prompt. Paste it into your AI agent's chat.");

  const installSkill = () => {
    setInstalling(true);
    api
      .installSkill()
      .then(
        (path) => toasts.ok(`Installed the Roomy skill: ${path}`),
        (e) => toasts.err(errorText(e)),
      )
      .finally(() => setInstalling(false));
  };

  const openDocs = () => openUrl(CLI_DOCS_URL).catch((e) => toasts.err(errorText(e)));

  return (
    <Dialog
      wide
      title="CLI & agents"
      description="Use Roomy from a terminal, or let an AI agent find and clean space with your OK."
      onClose={onClose}
      footer={
        <>
          <button className="btn ghost sm cli-docs" onClick={openDocs}>
            <ExternalLink /> Command-line docs
          </button>
          <button className="btn" onClick={onClose} data-autofocus>
            Close
          </button>
        </>
      }
    >
      <section className="cli-section">
        <h3>For AI agents</h3>
        <p className="muted">
          One prompt teaches Claude, ChatGPT, Codex or any other agent to use <code>roomy-cli</code>: dry-run first, show
          you the list, and delete only when you say so.
        </p>
        <div className="cli-actions">
          <button className="btn primary sm" onClick={copyPrompt}>
            {copied === "prompt" ? <Check /> : <Bot />} Copy for agents
          </button>
          <button className="btn ghost sm" onClick={() => setShowPrompt((v) => !v)} aria-expanded={showPrompt}>
            {showPrompt ? <EyeOff /> : <Eye />} {showPrompt ? "Hide the prompt" : "Show the prompt"}
          </button>
          <button
            className="btn ghost sm"
            onClick={installSkill}
            disabled={installing}
            title="Save the prompt as a skill, ~/.agents/skills/roomy/SKILL.md, for agents that load skills"
          >
            <Sparkles /> Install skill
          </button>
        </div>
        {showPrompt && (
          <pre className="prompt-text cli-prompt" data-testid="agent-prompt">
            {agentPrompt}
          </pre>
        )}
        <p className="muted cli-small">
          Install skill saves it as <code>~/.agents/skills/roomy/SKILL.md</code> for agents that load skills from there.
        </p>
      </section>

      <section className="cli-section">
        <h3>Command line</h3>
        <CliStatusView status={status} error={statusErr} platform={platform} copied={copied} onCopy={copy} />
        <div className="info-box cli-hint">
          <Info />
          <div>After installing or updating Roomy, open a new terminal so it picks up roomy-cli.</div>
        </div>
        <ul className="cli-cmds" aria-label="Key commands">
          {CLI_COMMANDS.map((c) => (
            <li key={c.cmd}>
              <div className="cli-cmd">
                <code>{c.cmd}</code>
                <CopyButton text={c.cmd} copied={copied === c.cmd} onCopy={() => copy(c.cmd, c.cmd)} />
              </div>
              <div className="muted cli-small">{c.what}</div>
            </li>
          ))}
        </ul>
        <p className="muted cli-small">
          Add <code>--json</code> to any command for scripts and agents. <code>roomy-cli --help</code> lists everything.
        </p>
      </section>
    </Dialog>
  );
}

function CliStatusView({
  status,
  error,
  platform,
  copied,
  onCopy,
}: {
  status: CliStatus | null;
  error: string | null;
  platform: Platform;
  copied: string | null;
  onCopy: (key: string, text: string) => void;
}) {
  if (error) {
    return (
      <div className="cli-status" data-testid="cli-status">
        <CircleAlert className="warn" />
        <div>Couldn't check where roomy-cli is: {error}</div>
      </div>
    );
  }
  if (!status) {
    return (
      <div className="cli-status" data-testid="cli-status">
        <span className="spinner" style={{ width: 16, height: 16 }} />
        <div className="muted">Checking where roomy-cli is…</div>
      </div>
    );
  }
  const path = (
    <div className="cli-path">
      <code className="mono">{status.path}</code>
      <CopyButton text={status.path} copied={copied === "path"} onCopy={() => onCopy("path", status.path)} />
    </div>
  );
  const link = macLinkCommand(status.path);
  if (!status.exists) {
    return (
      <div className="cli-status" data-testid="cli-status">
        <CircleAlert className="warn" />
        <div>
          <div className="cli-status-title">roomy-cli isn't next to the app</div>
          <div className="muted">It should be here. Reinstall Roomy to get it back.</div>
          {path}
        </div>
      </div>
    );
  }
  if (status.onPath) {
    return (
      <div className="cli-status" data-testid="cli-status">
        <CircleCheck className="ok" />
        <div>
          <div className="cli-status-title">roomy-cli is ready</div>
          <div className="muted">A new terminal finds it. It's installed here:</div>
          {path}
        </div>
      </div>
    );
  }
  return (
    <div className="cli-status" data-testid="cli-status">
      <CircleAlert className="warn" />
      <div>
        <div className="cli-status-title">roomy-cli is installed, but a new terminal won't find it</div>
        <div className="muted">It's here:</div>
        {path}
        {platform === "windows" ? (
          <div className="muted">
            The Roomy installer adds this folder to your user PATH. Run the installer again to add it, or run roomy-cli by
            its full path.
          </div>
        ) : platform === "macos" ? (
          <>
            <div className="muted">
              The install command links it as <code>/usr/local/bin/roomy-cli</code>. Installed from the .dmg? Link it
              yourself:
            </div>
            <div className="cli-path">
              <code className="mono">{link}</code>
              <CopyButton text={link} copied={copied === "link"} onCopy={() => onCopy("link", link)} />
            </div>
          </>
        ) : (
          <div className="muted">Add this folder to your PATH, or run roomy-cli by its full path.</div>
        )}
      </div>
    </div>
  );
}

function CopyButton({ text, copied, onCopy }: { text: string; copied: boolean; onCopy: () => void }) {
  return (
    <button className="btn ghost sm icon-btn" onClick={onCopy} title={copied ? "Copied" : "Copy"} aria-label={`Copy ${text}`}>
      {copied ? <Check /> : <Copy />}
    </button>
  );
}
