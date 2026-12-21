// Ambient fallback for the plain TypeScript CLI (`tsc --noEmit -p .`): TS7
// has no content mapper there, so it cannot parse .svelte files and an import
// of one would fail with TS2307 (pre-existing since main.ts first imported
// App.svelte). `npm run check` resolves the real component types through
// @sveltejs/ts-content-mapper via tsconfig.svelte.json; this wildcard only
// applies when a .svelte import resolves to no file.
declare module "*.svelte" {
  import type { Component } from "svelte";
  const component: Component<any>;
  export default component;
}
