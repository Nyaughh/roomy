// @ts-check
import { defineConfig } from "astro/config";

// Static site: `pnpm build` writes plain HTML/CSS/JS to dist/.
export default defineConfig({
  site: "https://roomy.lh3k.dev",
  output: "static",
  trailingSlash: "ignore",
  build: {
    inlineStylesheets: "always",
  },
  prefetch: false,
  devToolbar: { enabled: false },
  vite: {
    server: {
      // The agent prompt has one source, app/src/agent-prompt.md, outside this project; let the dev server read it.
      // Paths are relative to this folder (Vite resolves them against the project root).
      fs: { allow: [".", "../app/src/agent-prompt.md"] },
    },
  },
});
