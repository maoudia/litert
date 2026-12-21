<script lang="ts">
import { onDestroy, onMount } from "svelte";
import { settingsGet, settingsSave } from "./api";
import type { FileConfig } from "./types";

// The 7 config keys as strings; an empty field is None on the wire.
let host = $state("");
let port = $state("");
let model = $state("");
let system = $state("");
let backend = $state("");
let maxTokens = $state("");
let binary = $state("");

// Data protection: Save stays disabled until a load succeeds. A hand-edited
// config.toml with unknown keys makes settings_get fail (deny_unknown_fields),
// and saving a partially-loaded form would overwrite the file with garbage —
// the banner tells the user to fix config.toml instead.
let loaded = $state(false);
let loadError = $state<string | null>(null);
let loading = $state(false);

let error = $state<string | null>(null);
let saving = $state(false);
let savedFlash = $state(false);
let flashTimer: ReturnType<typeof setTimeout> | undefined;

function fill(cfg: FileConfig) {
  host = cfg.host ?? "";
  port = cfg.port != null ? String(cfg.port) : "";
  model = cfg.model ?? "";
  system = cfg.system ?? "";
  backend = cfg.backend ?? "";
  maxTokens = cfg.max_tokens != null ? String(cfg.max_tokens) : "";
  binary = cfg.binary ?? "";
}

async function load() {
  if (loading) return;
  loading = true;
  loadError = null;
  try {
    fill(await settingsGet());
    loaded = true;
  } catch (e) {
    // The form keeps what it had; on a first failure it stays empty and Save
    // stays disabled — no silent overwrite of a broken config.toml.
    loadError = String(e);
  } finally {
    loading = false;
  }
}

onMount(load);
onDestroy(() => clearTimeout(flashTimer));

async function save() {
  if (!loaded || saving) return;
  // Numeric fields: empty (or whitespace-only — Number("  ") would be 0) →
  // None; anything that is not a whole number in the Rust side's range →
  // banner, nothing sent (port is a u16, max_tokens a u32).
  const portN = port.trim() === "" ? null : Number(port.trim());
  const tokensN = maxTokens.trim() === "" ? null : Number(maxTokens.trim());
  if (portN !== null && (!Number.isInteger(portN) || portN < 1 || portN > 65535)) {
    error = `port: "${port.trim()}" must be a whole number from 1 to 65535`;
    return;
  }
  if (tokensN !== null && (!Number.isInteger(tokensN) || tokensN < 1 || tokensN > 4294967295)) {
    error = `max_tokens: "${maxTokens.trim()}" must be a whole number from 1 to 4294967295`;
    return;
  }
  saving = true;
  error = null;
  savedFlash = false;
  try {
    const cfg: FileConfig = {};
    if (host !== "") cfg.host = host;
    if (portN !== null) cfg.port = portN;
    if (model !== "") cfg.model = model;
    if (system !== "") cfg.system = system;
    if (backend !== "") cfg.backend = backend;
    if (tokensN !== null) cfg.max_tokens = tokensN;
    if (binary !== "") cfg.binary = binary;
    await settingsSave(cfg);
    savedFlash = true;
    clearTimeout(flashTimer);
    flashTimer = setTimeout(() => (savedFlash = false), 2000);
  } catch (e) {
    error = String(e);
  } finally {
    saving = false;
  }
}
</script>

<main>
  <h1>Settings</h1>

  {#if loadError}
    <div class="error" role="alert">
      <p class="error-text">{loadError}</p>
      <p class="error-text">
        Fix config.toml in the app's state directory, then retry. Saving stays
        disabled until the load succeeds, so a broken file is never overwritten.
      </p>
      <button onclick={load} disabled={loading}>
        {loading ? "Loading…" : "Retry"}
      </button>
    </div>
  {/if}

  {#if error}
    <div class="error" role="alert">{error}</div>
  {/if}

  <section class="card">
    {#if !loaded && !loadError}
      <p class="hint">Loading…</p>
    {:else}
      <label>
        Host
        <input bind:value={host} />
      </label>
      <label>
        Port
        <input bind:value={port} />
      </label>
      <label>
        Model
        <input bind:value={model} />
      </label>
      <label>
        System prompt
        <input bind:value={system} />
      </label>
      <label>
        Backend
        <input bind:value={backend} />
      </label>
      <label>
        Max tokens
        <input bind:value={maxTokens} />
      </label>
      <label>
        Binary path
        <input bind:value={binary} />
      </label>
      <p class="hint">Empty fields are removed from config.toml.</p>
      <div class="actions">
        <button onclick={save} disabled={!loaded || saving}>
          {saving ? "Saving…" : "Save"}
        </button>
        {#if savedFlash}
          <span class="flash" role="status">Saved.</span>
        {/if}
      </div>
    {/if}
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

  .card {
    border: 1px solid #d0d0d0;
    border-radius: 8px;
    padding: 0.75rem 1rem;
  }

  .error {
    background: #ffebe9;
    color: #cf222e;
    border: 1px solid #cf222e;
    border-radius: 8px;
    padding: 0.5rem 0.75rem;
    margin-bottom: 1rem;
  }

  .error-text {
    margin: 0 0 0.5rem;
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

  .hint {
    font-size: 0.85rem;
    color: #57606a;
    margin: 0 0 0.75rem;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 0.75rem;
  }

  .flash {
    color: #1a7f37;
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
</style>
