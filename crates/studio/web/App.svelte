<script lang="ts">
import ChatView from "./lib/ChatView.svelte";
import ServerView from "./lib/ServerView.svelte";

let tab = $state<"server" | "chat">("server");
</script>

<nav class="tabs">
  <button
    class={tab === "server" ? "active" : ""}
    onclick={() => (tab = "server")}
  >
    Server
  </button>
  <button
    class={tab === "chat" ? "active" : ""}
    onclick={() => (tab = "chat")}
  >
    Chat
  </button>
</nav>

{#if tab === "server"}
  <ServerView />
{:else}
  <ChatView />
{/if}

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
</style>