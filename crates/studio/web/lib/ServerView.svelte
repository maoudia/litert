<script lang="ts">
import { onDestroy, onMount } from "svelte";
import { serverLogs, serverStart, serverStatus, serverStop } from "./api";
import type { ServerStatus } from "./types";

let status = $state<ServerStatus | null>(null);
let logs = $state("");
let busy = $state(false);
let error = $state<string | null>(null);
let timer: ReturnType<typeof setInterval> | undefined;

async function refresh() {
  status = await serverStatus();
}

async function refreshAll() {
  status = await serverStatus();
  logs = await serverLogs();
}

onMount(() => {
  refreshAll().catch((e) => (error = String(e)));
  timer = setInterval(
    () => refresh().catch((e) => (error = String(e))),
    3000,
  );
});

onDestroy(() => clearInterval(timer));

async function action(run: () => Promise<unknown>) {
  busy = true;
  try {
    await run();
    await refreshAll();
    error = null;
  } catch (e) {
    error = String(e);
  } finally {
    busy = false;
  }
}
</script>

<main>
  <h1>Server</h1>

  {#if error}
    <div class="error" role="alert">{error}</div>
  {/if}

  {#if status}
    <section class="card">
      <p>
        <span class="pill {status.running ? "running" : "stopped"}">
          {status.running ? "Running" : "Stopped"}
        </span>
        {#if status.pid !== null}
          <span class="detail">pid {status.pid}</span>
        {/if}
      </p>
      <p class="detail">{status.host}:{status.port}</p>
      <p class="detail">
        {status.binary}
        <span class="source">({status.binary_source})</span>
      </p>
    </section>
  {:else}
    <p class="detail">Loading status…</p>
  {/if}

  <div class="controls">
    <button onclick={() => action(serverStart)} disabled={busy || status?.running}>
      Start
    </button>
    <button onclick={() => action(serverStop)} disabled={busy || !status?.running}>
      Stop
    </button>
  </div>

  <section class="card logs">
    <div class="logs-head">
      <h2>Logs</h2>
      <button onclick={() => action(serverLogs)} disabled={busy}>Refresh</button>
    </div>
    <pre>{logs}</pre>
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
    margin: 0;
  }

  .card {
    border: 1px solid #d0d0d0;
    border-radius: 8px;
    padding: 0.75rem 1rem;
    margin-bottom: 1rem;
  }

  .card p {
    margin: 0.25rem 0;
  }

  .pill {
    display: inline-block;
    padding: 0.1rem 0.6rem;
    border-radius: 999px;
    font-size: 0.8rem;
    font-weight: 600;
  }

  .pill.running {
    background: #d1f5d3;
    color: #1a7f37;
  }

  .pill.stopped {
    background: #eee;
    color: #57606a;
  }

  .detail {
    color: #57606a;
    font-size: 0.9rem;
    overflow-wrap: anywhere;
  }

  .source {
    font-style: italic;
  }

  .error {
    background: #ffebe9;
    color: #cf222e;
    border: 1px solid #cf222e;
    border-radius: 8px;
    padding: 0.5rem 0.75rem;
    margin-bottom: 1rem;
  }

  .controls {
    display: flex;
    gap: 0.5rem;
    margin-bottom: 1rem;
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

  .logs-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 0.5rem;
  }

  pre {
    font-family: ui-monospace, monospace;
    font-size: 0.8rem;
    background: #f6f8fa;
    border-radius: 6px;
    padding: 0.5rem;
    margin: 0;
    height: 16rem;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>