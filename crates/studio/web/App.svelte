<script lang="ts">
import ChatView from "./lib/ChatView.svelte";
import ModelsView from "./lib/ModelsView.svelte";
import ServerView from "./lib/ServerView.svelte";
import SettingsView from "./lib/SettingsView.svelte";

// The tab order and labels for the tablist; the panels below stay explicit
// because each view takes different props.
const TABS = [
  { id: "server", label: "Server" },
  { id: "chat", label: "Chat" },
  { id: "models", label: "Models" },
  { id: "settings", label: "Settings" },
] as const;
type TabId = (typeof TABS)[number]["id"];

let tab = $state<TabId>("server");

// Arrow-key navigation with automatic activation: Left/Right cycle, Home/End
// jump, and the newly selected tab takes focus (with the roving tabindex
// below, the selected tab is the only one in the tab order).
function onTabKeydown(e: KeyboardEvent) {
  const i = TABS.findIndex((t) => t.id === tab);
  let next: number;
  if (e.key === "ArrowRight") next = (i + 1) % TABS.length;
  else if (e.key === "ArrowLeft") next = (i - 1 + TABS.length) % TABS.length;
  else if (e.key === "Home") next = 0;
  else if (e.key === "End") next = TABS.length - 1;
  else return;
  e.preventDefault();
  tab = TABS[next].id;
  document.getElementById(`tab-${tab}`)?.focus();
}
</script>

<!-- role="tablist" replaces any landmark semantics a <nav> would carry, so a
     plain div keeps the markup honest. The container deliberately has no
     tabindex: with the roving tabindex pattern the tabs own focus (selected =
     0, others = -1), so the container is not a focus stop. -->
<!-- svelte-ignore a11y_interactive_supports_focus: roving tabindex on the tabs owns focus; the container is intentionally not focusable -->
<div class="tabs" role="tablist" aria-label="Studio sections" onkeydown={onTabKeydown}>
  {#each TABS as t (t.id)}
    <button
      role="tab"
      id={`tab-${t.id}`}
      aria-controls={`panel-${t.id}`}
      aria-selected={tab === t.id}
      tabindex={tab === t.id ? 0 : -1}
      class={tab === t.id ? "active" : ""}
      onclick={() => (tab = t.id)}
    >
      {t.label}
    </button>
  {/each}
</div>

<!-- Keep-alive: all four views stay mounted and the inactive ones are hidden
     with display:none (non-interactive, out of the a11y tree — which is also
     what keeps the hidden tabpanels from being announced). ChatView keeps
     receiving stream events while hidden, so the conversation survives tab
     switches and a mid-stream turn keeps appending. -->
<div id="panel-server" role="tabpanel" aria-labelledby="tab-server" class={tab === "server" ? "" : "hidden"}>
  <ServerView />
</div>
<div id="panel-chat" role="tabpanel" aria-labelledby="tab-chat" class={tab === "chat" ? "" : "hidden"}>
  <ChatView visible={tab === "chat"} />
</div>
<div id="panel-models" role="tabpanel" aria-labelledby="tab-models" class={tab === "models" ? "" : "hidden"}>
  <ModelsView />
</div>
<div id="panel-settings" role="tabpanel" aria-labelledby="tab-settings" class={tab === "settings" ? "" : "hidden"}>
  <SettingsView />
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