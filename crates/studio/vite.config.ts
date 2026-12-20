import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  // tauri.conf.json expects frontendDist "web/dist"; vite's default outDir
  // ("dist") would not match.
  build: { outDir: "web/dist" },
  server: { port: 1420, strictPort: true },
});