import { useState } from "react";
import { Bot, Copy, Eye } from "lucide-react";
import prompt from "../agent-prompt.md?raw";
import { Dialog } from "./Dialog";
import { useToasts } from "./Toasts";

export const agentPrompt = prompt;

/** Copy text, falling back to a hidden textarea where the clipboard API isn't allowed. */
export async function copyText(text: string): Promise<void> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return;
    }
  } catch {
    // Fall through to the old way.
  }
  const ta = document.createElement("textarea");
  ta.value = text;
  ta.setAttribute("readonly", "");
  ta.style.position = "fixed";
  ta.style.opacity = "0";
  document.body.appendChild(ta);
  ta.select();
  const ok = document.execCommand?.("copy") ?? false;
  ta.remove();
  if (!ok) throw new Error("Couldn't reach the clipboard.");
}

/**
 * "Copy for agents": the prompt that teaches Claude, ChatGPT, Codex or any
 * agent to use the Roomy command line safely. One click copies all of it.
 */
export function CopyForAgents() {
  const toasts = useToasts();
  const [showing, setShowing] = useState(false);
  const copy = () =>
    copyText(agentPrompt).then(
      () => toasts.ok("Copied the prompt. Paste it into your AI agent's chat."),
      () => toasts.err("Couldn't copy. Use Show prompt and select the text instead."),
    );
  return (
    <>
      <span className="agent-copy">
        <button
          className="btn ghost sm"
          onClick={copy}
          title="Copy a prompt that teaches an AI agent to find and clean space with the Roomy command line"
        >
          <Bot /> Copy for agents
        </button>
        <button className="btn ghost sm icon-btn" onClick={() => setShowing(true)} title="Show prompt" aria-label="Show prompt">
          <Eye />
        </button>
      </span>
      {showing && (
        <Dialog
          wide
          title="Prompt for AI agents"
          description="Paste this into Claude, ChatGPT, Codex or any agent. It explains the Roomy command line and the rules: look first, show you the list, and delete only when you say so."
          onClose={() => setShowing(false)}
          footer={
            <>
              <button className="btn" onClick={() => setShowing(false)} data-autofocus>
                Close
              </button>
              <button className="btn primary" onClick={copy}>
                <Copy /> Copy prompt
              </button>
            </>
          }
        >
          <pre className="prompt-text" data-testid="agent-prompt">
            {agentPrompt}
          </pre>
        </Dialog>
      )}
    </>
  );
}
