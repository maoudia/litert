import { defineConfig } from "vitest/config";

// The e2e/ specs run under Playwright (`npm run e2e`), not vitest: they
// import @playwright/test and must stay out of vitest's default
// **/*.{test,spec}.* discovery. Everything else keeps vitest's defaults
// (this file replaces vite.config.ts for tests; the unit tests import no
// .svelte files, so no Svelte plugin is needed here).
export default defineConfig({
  test: {
    exclude: ["e2e/**", "**/node_modules/**", "**/dist/**"],
  },
});