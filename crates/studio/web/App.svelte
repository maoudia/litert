<script lang="ts">
import ChatView from "./lib/ChatView.svelte";
import ServerView from "./lib/ServerView.svelte";

let tab = $state<"server" | "chat">("server");
</script>

<nav class="tabs">
  <button
    aria-pressed={tab === "server"}
    class={tab === "server" ? "active" : ""}
    onclick={() => (tab = "server")}
  >
    Server
  </button>
  <button
    aria-pressed={tab === "chat"}
    class={tab === "chat" ? "active" : ""}
    onclick={() => (tab = "chat")}
  >
    Chat
  </button>
</nav>

<!-- Keep-alive: both views stay mounted and the inactive one is hidden with
     display:none (non-interactive, out of the a11y tree). ChatView keeps
     receiving stream events while hidden, so the conversation survives tab
     switches and a mid-stream turn keeps appending. -->
<div class={tab === "server" ? "" : "hidden"}>
  <ServerView />
</div>
<div class={tab === "chat" ? "" : "hidden"}>
  <ChatView visible={tab === "chat"} />
</div>

<style>
  .tabs {
    display: flex;
    gap: 0.5rem;
    max-width: 60rem;
    margin: 0 auto;
    padding: 1rem 1.5rem 0;
  }

  .tabs button {
    padding: 0.4rem 1rem;
    border-radius: 6px;
    border: 1px solid #d0d0d0;
    background: #f6f8fa;
    cursor: pointer;
  }

  .tabs button.active {
    border-color: #57606a;
    font-weight: 600;
  }

  .hidden {
    display: none;
  }
</style>