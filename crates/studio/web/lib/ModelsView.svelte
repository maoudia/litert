<script lang="ts">
import { onMount } from "svelte";
import { modelsDelete, modelsImport, modelsList, modelsRename } from "./api";
import type { ImportRequest } from "./types";

// Raw passthrough: every op's result goes into `output` verbatim — the UI
// never parses litert-lm's stdout (pinned).
let output = $state("");
let error = $state<string | null>(null);

// Per-op busy flags — the M3 `sending` pattern, expressed reactively because
// the buttons render them. Each handler checks its flag and sets it
// synchronously before the first await, so a second click within one IPC
// round-trip returns early: no double-fire. Long imports block the invoke
// (known limitation); the button stays busy with a "running…" label.
let busyList = $state(false);
let busyImport = $state(false);
let busyRename = $state(false);
let busyDelete = $state(false);

// Import form.
let importSource = $state("");
let importId = $state("");
let importHfRepo = $state("");
let importHfToken = $state("");

// Rename form.
let renameOld = $state("");
let renameNew = $state("");

// Delete form + two-step confirm: first click arms ("Confirm delete?"), the
// second runs modelsDelete; a click outside the section disarms (below).
let deleteId = $state("");
let deleteArmed = $state(false);
let deleteSectionEl: HTMLElement | undefined;

onMount(() => {
  const onDocClick = (e: MouseEvent) => {
    if (!deleteArmed) return;
    const t = e.target;
    // The arm/confirm click itself bubbles here too — contains() keeps it.
    if (t instanceof Node && deleteSectionEl?.contains(t)) return;
    deleteArmed = false;
  };
  document.addEventListener("click", onDocClick);
  return () => document.removeEventListener("click", onDocClick);
});

async function refresh() {
  if (busyList) return;
  busyList = true;
  try {
    output = await modelsList();
    error = null;
  } catch (e) {
    // A failed op leaves no stale result beside the error banner.
    output = "";
    error = String(e);
  } finally {
    busyList = false;
  }
}

async function importModel() {
  if (busyImport || importSource.trim() === "") return;
  busyImport = true;
  try {
    const req: ImportRequest = {
      source: importSource.trim(),
      id: importId || null,
      hfRepo: importHfRepo || null,
      hfToken: importHfToken || null,
    };
    output = await modelsImport(req);
    error = null;
  } catch (e) {
    output = "";
    error = String(e);
  } finally {
    busyImport = false;
  }
}

async function renameModel() {
  // Empty-field guard, same pattern as the import source: no invoke with a
  // blank id (the backend would reject it with a raw error today).
  if (busyRename || renameOld.trim() === "" || renameNew.trim() === "") return;
  busyRename = true;
  try {
    output = await modelsRename(renameOld.trim(), renameNew.trim());
    error = null;
  } catch (e) {
    output = "";
    error = String(e);
  } finally {
    busyRename = false;
  }
}

async function deleteModel() {
  if (busyDelete) return;
  if (!deleteArmed) {
    deleteArmed = true;
    return;
  }
  deleteArmed = false;
  busyDelete = true;
  try {
    output = await modelsDelete(deleteId);
    error = null;
  } catch (e) {
    output = "";
    error = String(e);
  } finally {
    busyDelete = false;
  }
}
</script>

<main>
  <h1>Models</h1>

  {#if error}
    <div class="error" role="alert">{error}</div>
  {/if}

  <section class="card">
    <div class="card-head">
      <h2>Registry</h2>
      <button onclick={refresh} disabled={busyList}>
        {busyList ? "running…" : "Refresh list"}
      </button>
    </div>
    <pre>{output}</pre>
  </section>

  <section class="card">
    <h2>Import</h2>
    <label>
      Path or file name (required)
      <input bind:value={importSource} placeholder="/path/to/model.litertlm" />
    </label>
    <label>
      Registry id (optional)
      <input bind:value={importId} />
    </label>
    <label>
      HF repo (optional)
      <input bind:value={importHfRepo} placeholder="org/model-litert-lm" />
    </label>
    <label>
      HF token (optional)
      <input bind:value={importHfToken} type="password" />
    </label>
    <button
      onclick={importModel}
      disabled={busyImport || importSource.trim() === ""}
    >
      {busyImport ? "running…" : "Import"}
    </button>
  </section>

  <section class="card">
    <h2>Rename</h2>
    <label>
      Current id
      <input bind:value={renameOld} />
    </label>
    <label>
      New id
      <input bind:value={renameNew} />
    </label>
    <button
      onclick={renameModel}
      disabled={busyRename || renameOld.trim() === "" || renameNew.trim() === ""}
    >
      {busyRename ? "running…" : "Rename"}
    </button>
  </section>

  <section class="card" bind:this={deleteSectionEl}>
    <h2>Delete</h2>
    <label>
      Model id
      <input bind:value={deleteId} />
    </label>
    <button
      class={deleteArmed ? "danger" : ""}
      onclick={deleteModel}
      disabled={busyDelete}
    >
      {deleteArmed ? "Confirm delete?" : "Delete"}
    </button>
  </section>
</main>

<style>
  main {
    font-family: system-ui, sans-serif;
    padding: 1.5rem;
    max-width: 60rem;
    margin: 0 auto;
  }

  h1 {
    font-size: 1.4rem;
    margin: 0 0 1rem;
  }

  h2 {
    font-size: 1rem;
    margin: 0 0 0.75rem;
  }

  .card {
    border: 1px solid #d0d0d0;
    border-radius: 8px;
    padding: 0.75rem 1rem;
    margin-bottom: 1rem;
  }

  .card-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 0.5rem;
  }

  .error {
    background: #ffebe9;
    color: #cf222e;
    border: 1px solid #cf222e;
    border-radius: 8px;
    padding: 0.5rem 0.75rem;
    margin-bottom: 1rem;
  }

  label {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    font-size: 0.85rem;
    color: #57606a;
    margin-bottom: 0.75rem;
  }

  input {
    padding: 0.4rem 0.5rem;
    border: 1px solid #d0d0d0;
    border-radius: 6px;
    font-family: inherit;
    font-size: 0.9rem;
  }

  button {
    padding: 0.4rem 1rem;
    border-radius: 6px;
    border: 1px solid #d0d0d0;
    background: #f6f8fa;
    cursor: pointer;
  }

  button:disabled {
    opacity: 0.5;
    cursor: default;
  }

  button.danger {
    border-color: #cf222e;
    color: #cf222e;
  }

  pre {
    font-family: ui-monospace, monospace;
    font-size: 0.8rem;
    background: #f6f8fa;
    border-radius: 6px;
    padding: 0.5rem;
    margin: 0;
    min-height: 6rem;
    max-height: 20rem;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
