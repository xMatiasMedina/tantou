import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
// @ts-expect-error node types are not installed for the config file
import process from "node:process";

const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(() => ({
  plugins: [react()],
  clearScreen: false,
  // WebView2 is evergreen Chromium; pdf.js 6 relies on modern syntax.
  build: { target: "esnext", chunkSizeWarningLimit: 2500 },
  worker: { format: "es" as const },
  server: {
    port: 5899,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: "ws", host, port: 5900 } : undefined,
    watch: { ignored: ["**/src-tauri/**", "**/crates/**"] },
  },
}));
