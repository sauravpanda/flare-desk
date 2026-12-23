/// <reference types="vitest/config" />
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
export default defineConfig({
  plugins: [react()],
  // `tauri dev`/`tauri build` set TAURI_ENV_DEBUG; the phone developer screen reads it.
  envPrefix: ["VITE_", "TAURI_ENV_"],
  server: { port: 1420, strictPort: true },
  clearScreen: false,
  // theme.test.ts reads the stylesheet's tokens with `?raw`.
  test: { css: { include: [/styles\.css/] } },
});
