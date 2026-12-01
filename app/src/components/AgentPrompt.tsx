import prompt from "../agent-prompt.md?raw";

/** The prompt that teaches an AI agent to use roomy-cli safely (one source: agent-prompt.md). */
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
