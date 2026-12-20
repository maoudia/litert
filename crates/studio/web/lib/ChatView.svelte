<script lang="ts">
import { onDestroy, onMount } from "svelte";
import { chatSend, onChatEvent } from "./api";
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
let messagesEl: HTMLElement | undefined;
let unlisten: (() => void) | undefined;
let destroyed = false;

// Pin the view to the newest content. While hidden the container has no
// layout (scrollHeight 0), so the write is skipped; on tab switch this
// re-runs and shows mid-stream progress. Always-to-bottom for v1 —
// remembering a scrolled-up position is an M4 concern.
$effect(() => {
  if (!visible) return;
  const el = messagesEl;
  if (el && messages.length > 0) el.scrollTop = el.scrollHeight;
});

function handleEvent(event: ChatEvent) {
  messages = applyChatEvent(messages, event, currentTurn);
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
    turn = await chatSend({ prompt, history });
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