<script>
  import { onMount } from "svelte";
  import initialize from "./chrome-controller.js";

  import SidebarAgentGroup from "./SidebarAgentGroup.svelte";
  import SidebarUpdates from "./SidebarUpdates.svelte";
  import { post } from "./bridge";

  let updates;
  let agents;
  let controller;
  onMount(() => { controller = initialize(updates, agents); });
</script>

<!-- The agent's gradient, for the ring around the favicon of the tab it works in. -->
<svg width="0" height="0" style="position:absolute" aria-hidden="true"><defs>
  <linearGradient id="agent-grad" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#c9a6f5"/><stop offset=".45" stop-color="#9ca9f2"/><stop offset="1" stop-color="#74c4f3"/></linearGradient>
</defs></svg>

<aside id="sidebar">
  <header id="topbar">
    <!-- The current space. Click for the space menu: switch, colour, rename, new, delete. -->
    <button id="space-selector" title="Spaces" aria-haspopup="menu">
      <span id="space-name"></span>
      <svg class="chevron" viewBox="0 0 16 16"><path d="M5.25 6.75L8 9.5l2.75-2.75"/></svg>
    </button>
    <input id="space-rename" type="text" spellcheck="false" maxlength="40" aria-label="Space name" hidden>
  </header>

  <button id="search" title="Search tabs, or ask the agent (Ctrl+K)">
    <svg viewBox="0 0 16 16"><circle cx="7.25" cy="7.25" r="4.5"/><path d="M10.5 10.5L13.5 13.5"/></svg>
    <span class="search-label">Search tabs or ask</span>
    <kbd>Ctrl</kbd><kbd>K</kbd>
  </button>

  <div id="space-carousel">
    <div id="space-track">
      <div id="tab-list" class="space-list">
        <!-- While a today tab is dragged, the label turns into the place to drop it. -->
        <div id="pinned-label" class="section pinned-label">
          <span class="section-label">Pinned</span>
          <div id="drop-pin" aria-hidden="true">
            <svg viewBox="0 0 24 24"><path d="M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/></svg>
            <span>Drop to pin</span>
          </div>
        </div>
        <!-- Pinned tabs, then #today (its label and New tab), then today's tabs. Each section can
             have group headers. Dragging a tab across #today pins or unpins it. -->
        <div id="tabs" class="space-tabs" role="tablist" aria-orientation="vertical">
          <div id="today">
            <div class="section">
              <span class="section-label">Today</span>
              <button id="clear-today" class="section-action" title="Archive today's tabs (you can find them in Archive)" tabindex="-1">
                <svg viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="3.25" rx="1"/><path d="M3 6.25v5.5a1.25 1.25 0 0 0 1.25 1.25h7.5A1.25 1.25 0 0 0 13 11.75v-5.5M6.5 8.75h3"/></svg>
                <span id="clear-today-label">Archive</span>
              </button>
            </div>
            <button id="new-tab" class="tab-row new-tab" title="New tab (Ctrl+T)">
              <span class="tab-icon"><svg viewBox="0 0 16 16"><path d="M8 3.25v9.5M3.25 8h9.5"/></svg></span>
              <span class="tab-title">New tab</span>
              <kbd>Ctrl T</kbd>
            </button>
          </div>
        </div>
        <!-- Tabs background agent tasks opened in this space (spec 08), below today's. -->
        <SidebarAgentGroup bind:this={agents} toggle={(open) => controller.toggleAgentGroup(!open)} />
      <div id="list-fill" title="Double-click for a new tab"></div>
      </div>
      <div id="space-preview" class="space-list space-preview" aria-hidden="true" inert hidden></div>
    </div>
  </div>

  <SidebarUpdates bind:this={updates} send={(cmd, extra) => post({ cmd, ...extra })} />
  <footer id="footer">
    <button id="archive" title="Archived tabs" aria-label="Archive">
      <svg viewBox="0 0 16 16"><rect x="2" y="3" width="12" height="3.25" rx="1"/><path d="M3 6.25v5.5a1.25 1.25 0 0 0 1.25 1.25h7.5A1.25 1.25 0 0 0 13 11.75v-5.5M6.5 8.75h3"/></svg>
      <span id="archive-label">Archive</span>
      <span id="archive-count" class="num"></span>
    </button>
    <button id="open-library" class="icon-button" title="Library" aria-label="Library">
      <svg viewBox="0 0 16 16"><rect x="2" y="3" width="3" height="10" rx=".65"/><rect x="5" y="3" width="3" height="10" rx=".65"/><path d="m9.6 3.7 2.8-.8 2.7 9.55-2.8.8z"/></svg>
    </button>
  </footer>

  <div id="resize-handle" title="Drag to resize the sidebar"></div>
  <div id="menu" hidden></div>
  <!-- Tab group errors stay visible for a few seconds. -->
  <div id="notice" role="alert" hidden></div>
</aside>
