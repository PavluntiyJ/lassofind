import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vitest/config";

// Tauri expects a fixed port and must see Rust-side errors.
export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, host: "127.0.0.1" },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    outDir: "build",
    target: "es2022",
    sourcemap: false,
    // One page per window kind: settings, overlay (per monitor), drawer UI.
    // Paths are relative to the Vite root (this folder).
    rollupOptions: {
      input: {
        main: "index.html",
        overlay: "overlay.html",
        drawer: "drawer.html",
      },
    },
  },
  test: {
    include: ["src/**/*.test.ts"],
  },
});
