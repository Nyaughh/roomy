import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// Tauri expects a fixed dev port and serves the built files from dist/.
export default defineConfig(({ mode }) => ({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
    // Tests also check the website's stylesheets; the dev server never needs them.
    fs: mode === "test" ? { allow: [".", "../web/src/styles"] } : undefined,
  },
  build: {
    target: "es2022",
    chunkSizeWarningLimit: 1000,
  },
  test: {
    // Lets tests read stylesheets with `?raw`.
    css: true,
  },
}));
