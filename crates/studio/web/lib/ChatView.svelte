<script lang="ts">
import { onDestroy, onMount } from "svelte";
import { chatCancel, chatModels, chatSend, onChatEvent } from "./api";
import {
  applyChatEvent,
  initialState,
  type ChatMsg,
  type ChatState,
} from "./chatState";
import type { ChatEvent } from "./types";

// Keep-alive: App hides the inactive view with display:none instead of
// unmounting, so this component stays mounted across tab switches. `visible`
// lets the scroll effect re-pin when the tab is shown again.
let { visible = true } = $props();

let messages = $state<ChatState>(initialState());
let draft = $state("");
// Not rendered — only the event filter reads it, so a plain binding suffices.
let currentTurn: number | null = null;
// Double-fire guard for send(): set synchronously before awaiting chatSend so
// a second Enter or click within one IPC round-trip cannot spawn a second
// turn. Not rendered, like currentTurn above.
let sending = false;
// Model picker: "default" is the sentinel for the config/env-resolved model
// (sent as null). serverModels stays empty when the server was down at mount
// time — a best-effort list, not an error state.
const DEFAULT_MODEL = "default";
let selectedModel = $state(DEFAULT_MODEL);
let serverModels = $state<string[]>([]);
// Stop was clicked and we are waiting for the turn's Done event to flip busy.
let stopping = $state(false);
let messagesEl: HTMLElement | undefined;
let unlisten: (() => void) | undefined;
let destroyed = false;

// Best-effort model list: the server is often not started yet, and a
// rejection there is expected — the picker simply keeps "default (config)"
// and shows no banner (Review Focus #4). Called on mount (the pinned load)
// and again whenever the chat tab becomes visible, so a server started after
// app launch still populates the picker without a reload.
function loadServerModels() {
  chatModels()
    .then((models) => {
      if (destroyed) return;
      serverModels = models;
      // Guard: a selection that vanished from the refreshed list (e.g. the
      // server restarted with a different registry) falls back to the
      // config/env sentinel instead of sending a stale model id.
      if (selectedModel !== DEFAULT_MODEL && !models.includes(selectedModel)) {
        selectedModel = DEFAULT_MODEL;
      }
    })
    .catch(() => {});
}

// Pin the view to the newest content. While hidden the container has no
// layout (scrollHeight 0), so the write is skipped; on tab switch this
// re-runs and shows mid-stream progress. Always-to-bottom for v1 —
// remembering a scrolled-up position is an M4 concern.
$effect(() => {
  if (!visible) return;
  const el = messagesEl;
  if (el && messages.length > 0) el.scrollTop = el.scrollHeight;
});

// Refresh the picker list whenever the chat tab is shown, so a server
// started after app launch still populates it (loadServerModels, above).
$effect(() => {
  if (!visible) return;
  loadServerModels();
});

function handleEvent(event: ChatEvent) {
  messages = applyChatEvent(messages, event, currentTurn);
  // Any turn-ending event clears the stopping flag: Done (normal finish or
  // after cancel) and Error both end the turn, so "Stopping…" never outlives
  // the turn it referred to.
  if (event.turn === currentTurn && event.kind !== "token") stopping = false;
}

function withTurn(next: ChatMsg[], busy: boolean, error: string | null) {
  const state = next as ChatState;
  state.busy = busy;
  state.error = error;
  messages = state;
}

onMount(() => {
  onChatEvent(handleEvent).then((off) => {
    // Tab switched away before the listener registered: drop it at once
    // instead of leaking the subscription.
    if (destroyed) off();
    else unlisten = off;
  });
  loadServerModels();
});

onDestroy(() => {
  destroyed = true;
  unlisten?.();
});

async function send() {
  const prompt = draft.trim();
  if (prompt === "" || messages.busy || sending) return;
  sending = true;
  const history = messages
    .filter((m) => m.text !== "")
    .map((m) => ({ role: m.role, content: m.text }));
  let turn: number;
  try {
    // The sentinel maps to null: the backend then resolves the model from
    // env/config exactly like the pre-picker wire did.
    turn = await chatSend({
      prompt,
      history,
      model: selectedModel === DEFAULT_MODEL ? null : selectedModel,
    });
  } catch (e) {
    // The turn never started (e.g. the server is down): banner only — no
    // user message is orphaned and the busy state never flips. The draft
    // stays, so a retry is one keystroke away.
    sending = false;
    withTurn([...messages], messages.busy, String(e));
    return;
  }
  // Only after the turn actually started: show the user message and open
  // the turn, so a rejected send leaves nothing behind. busy takes the
  // guard over from here until the done/error events.
  withTurn([...messages, { role: "user", text: prompt }], true, null);
  currentTurn = turn;
  draft = "";
  sending = false;
}

// Stop the running turn: the producer aborts the stream and the turn ends
// with Done (partial text stays). A false result means the turn was already
// finished — its Done/Error event drives the state refresh, so there is
// nothing to report and no error to show.
async function stop() {
  if (currentTurn === null || stopping) return;
  stopping = true;
  const cancelled = await chatCancel(currentTurn).catch(() => false);
  // The flag is set immediately for feedback; if the turn had already
  // finished before the cancel landed, its Done event was consumed already
  // and nothing will clear the flag — so drop it here instead.
  if (!cancelled) stopping = false;
}

function onKeydown(e: KeyboardEvent) {
  // isComposing: Enter confirming an IME composition must not send.
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    send();
  }
}
</script>

<main>
  <h1>Chat</h1>

  {#if messages.error}
    <div class="error" role="alert">{messages.error}</div>
  {/if}

  <section class="messages" bind:this={messagesEl}>
    {#each messages as msg}
      <div class="bubble {msg.role}"><pre>{msg.text}</pre></div>
    {/each}
  </section>

  <div class="controls">
    <label class="model-picker">
      Model
      <select bind:value={selectedModel}>
        <option value={DEFAULT_MODEL}>default (config)</option>
        {#each serverModels as model}
          <option value={model}>{model}</option>
        {/each}
      </select>
    </label>
    {#if messages.busy}
      <button onclick={stop} disabled={stopping}>
        {stopping ? "Stopping…" : "Stop"}
      </button>
    {/if}
  </div>

  <div class="composer">
    <textarea
      bind:value={draft}
      rows="3"
      placeholder="Send a message…"
      onkeydown={onKeydown}
    ></textarea>
    <button onclick={send} disabled={messages.busy || draft.trim() === ""}>
      {messages.busy ? "Generating…" : "Send"}
    </button>
  </div>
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

  .error {
    background: #ffebe9;
    color: #cf222e;
    border: 1px solid #cf222e;
    border-radius: 8px;
    padding: 0.5rem 0.75rem;
    margin-bottom: 1rem;
  }

  .messages {
    border: 1px solid #d0d0d0;
    border-radius: 8px;
    padding: 0.75rem 1rem;
    margin-bottom: 1rem;
    min-height: 8rem;
    max-height: 26rem;
    overflow-y: auto;
  }

  .bubble {
    display: flex;
    margin: 0.5rem 0;
  }

  .bubble.user {
    justify-content: flex-end;
  }

  .bubble pre {
    margin: 0;
    max-width: 85%;
    padding: 0.5rem 0.75rem;
    border-radius: 8px;
    background: #f6f8fa;
    font-family: ui-monospace, monospace;
    font-size: 0.85rem;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .bubble.user pre {
    background: #d1f5d3;
  }

  .controls {
    display: flex;
    gap: 0.5rem;
    align-items: center;
    margin-bottom: 0.5rem;
  }

  .model-picker {
    display: flex;
    gap: 0.5rem;
    align-items: center;
    font-size: 0.85rem;
  }

  .model-picker select {
    font-family: inherit;
    font-size: 0.85rem;
    padding: 0.3rem 0.5rem;
    border: 1px solid #d0d0d0;
    border-radius: 6px;
    background: #f6f8fa;
  }

  .composer {
    display: flex;
    gap: 0.5rem;
    align-items: flex-end;
  }

  .composer textarea {
    flex: 1;
    font-family: inherit;
    font-size: 0.9rem;
    padding: 0.5rem;
    border: 1px solid #d0d0d0;
    border-radius: 6px;
    resize: vertical;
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