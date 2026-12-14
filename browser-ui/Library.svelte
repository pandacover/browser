<script lang="ts">
  import { Checkbox, Tabs } from "bits-ui";
  import Check from "@lucide/svelte/icons/check";
  import Minus from "@lucide/svelte/icons/minus";
  import { flushSync, onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import Modal from "./Modal.svelte";
  import { connectSurface, post } from "./bridge";

  const sections = {
    bookmarks: "Bookmarks", downloads: "Downloads", history: "History", passwords: "Saved passwords",
  };
  type Section = keyof typeof sections;
  type Record = {
    id?: number; username?: string; key?: string; name?: string; title?: string; url?: string; path?: string;
    state?: "in_progress" | "completed" | "interrupted"; reason?: string; size?: string; at?: number; open?: boolean;
  };
  const recordNames = { bookmarks: "bookmark", history: "history entry", passwords: "password", downloads: "download record" };
  const pluralNames = { bookmarks: "bookmarks", history: "history entries", passwords: "passwords", downloads: "download records" };
  const emptyCopy = {
    bookmarks: "No bookmarks yet. Use the bookmark button in the toolbar to save a page.",
    downloads: "New downloads will appear here.",
    history: "No browsing history yet.",
    passwords: "No passwords saved in this space. Check Unassigned for earlier imports.",
  };
  const date = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
  const narrow = matchMedia("(max-width: 420px)");
  const selected = new SvelteSet<string>();
  let section = $state<Section>("bookmarks");
  let orientation = $state<"horizontal" | "vertical">(narrow.matches ? "horizontal" : "vertical");
  let unassigned = $state(false);
  let spaceName = $state("This space");
  let query = $state("");
  let notice = $state("");
  let rows = $state.raw<Record[]>([]);
  let loaded = $state(false);
  let offset = $state(0);
  let nextOffset = $state(0);
  let previousOffset = $state(0);
  let total = $state(0);
  let entries: HTMLUListElement;
  let filter: HTMLInputElement;
  let request = 0;
  let update: ReturnType<typeof setTimeout>;
  let resetScroll = true;
  let paging = false;
  let showDelete = $state(false);
  let deletion = $state<{ section: Section; keys: string[]; unassigned: boolean }>();
  let focusEntries = false;

  function keyFor(item: Record) {
    return section === "downloads" ? String(item.id) : (item.key ?? "");
  }

  function list() {
    clearTimeout(update);
    post({ cmd: "list", section, offset, query, request: ++request, unassigned: unassigned || undefined });
  }

  function resetPage(changingPage = false) {
    // Retire old actions immediately, including during the search debounce.
    paging = changingPage;
    loaded = false;
    rows = [];
    resetScroll = true;
    selected.clear();
  }

  function changeSection(value: string, showUnassigned = false) {
    unassigned = showUnassigned;
    section = value as Section;
    request++;
    offset = 0;
    query = notice = "";
    resetPage();
    list();
  }

  function changeFilter(event: Event & { currentTarget: HTMLInputElement }) {
    query = event.currentTarget.value;
    request++;
    offset = 0;
    resetPage();
    clearTimeout(update);
    update = setTimeout(list, 120);
  }

  function goToPage(pageOffset: number) {
    offset = pageOffset;
    resetPage(true);
    list();
  }

  function selectPage(checked: boolean) {
    selected.clear();
    if (checked) for (const item of rows) selected.add(keyFor(item));
  }

  function confirmDelete(keys: string[]) {
    deletion = { section, keys, unassigned };
    showDelete = true;
  }

  function deleteEntries() {
    if (!deletion) return;
    const { section: targetSection, keys } = deletion;
    if (section === targetSection) {
      notice = "";
      for (const key of keys) selected.delete(key);
      focusEntries = true;
    }
    showDelete = false;
    post({ cmd: "deleteEntries", section: targetSection, unassigned: deletion.unassigned || undefined, keys: targetSection === "downloads" ? keys.map(Number) : keys });
  }

  function closeFocus(event: Event) {
    if (!focusEntries) return;
    focusEntries = false;
    event.preventDefault();
    (rows.length ? entries : filter).focus({ preventScroll: true });
  }

  function detail(item: Record) {
    const status = item.state && {
      in_progress: "Downloading…",
      completed: "Completed",
      interrupted: item.reason ? "Interrupted · " + item.reason : "Interrupted",
    }[item.state];
    const at = new Date((item.at ?? 0) * 1000);
    return [status, item.size, item.at && Number.isFinite(at.getTime()) && date.format(at)].filter(Boolean).join(" · ");
  }

  function respond(data: { type: string; request: number; offset: number; rows: Record[]; total: number; pageSize: number; text: string; section: Section; spaceName?: string }) {
    if (data.type === "openPasswords") changeSection("passwords");
    if (data.type === "libraryNotice") notice = data.text;
    if (data.type === "libraryChanged" && data.section === section) list();
    if (data.type !== "libraryPage" || data.request !== request) return;
    if (data.spaceName) spaceName = data.spaceName;
    const newPage = resetScroll || data.offset !== offset;
    const scrollTop = newPage ? 0 : entries.scrollTop;
    const active = document.activeElement;
    const key = active?.closest<HTMLElement>(".entry")?.dataset.key;
    if (newPage) selected.clear();
    const keys = new Set(data.rows.map(keyFor));
    for (const selectedKey of selected) if (!keys.has(selectedKey)) selected.delete(selectedKey);
    flushSync(() => {
      rows = data.rows;
      offset = data.offset;
      nextOffset = offset + rows.length;
      previousOffset = Math.max(0, offset - data.pageSize);
      total = data.total;
      loaded = true;
    });
    entries.scrollTop = scrollTop;
    if ((key !== undefined && !keys.has(key)) || (active === entries && !rows.length)
      || (paging && (active === document.body || active?.id === "previous" || active?.id === "next"))) {
      (rows.length ? entries : filter).focus({ preventScroll: true });
    }
    paging = false;
    resetScroll = false;
  }

  onMount(() => {
    if (window !== window.top) return;
    const disconnect = connectSurface(respond);
    const visibility = () => { if (!document.hidden) list(); };
    const resize = () => { orientation = narrow.matches ? "horizontal" : "vertical"; };
    document.addEventListener("visibilitychange", visibility);
    narrow.addEventListener("change", resize);
    list();
    return () => {
      disconnect();
      clearTimeout(update);
      document.removeEventListener("visibilitychange", visibility);
      narrow.removeEventListener("change", resize);
    };
  });
</script>

<Tabs.Root value={section} onValueChange={changeSection} {orientation} activationMode="manual">
  {#snippet child({ props })}
    <main {...props} class="section-page library-page">
      <header class="section-nav">
        <h1>Library</h1>
        <Tabs.List aria-label="Library sections">
          {#snippet child({ props: listProps })}
            <nav {...listProps} class="section-tabs">
              {#each Object.entries(sections) as [value, label] (value)}
                <Tabs.Trigger {value} data-section={value}>{label}</Tabs.Trigger>
              {/each}
            </nav>
          {/snippet}
        </Tabs.List>
      </header>
      <div class="section-content">
        <section id="records" aria-label={sections[section]}>
          {#if section === "passwords"}
            <div id="password-scope" class="actions">
              <button id="this-space" type="button" aria-pressed={!unassigned} onclick={() => changeSection("passwords")}>{spaceName}</button>
              <button id="unassigned" type="button" aria-pressed={unassigned} onclick={() => changeSection("passwords", true)}>Unassigned</button>
            </div>
          {/if}
          <div class="actions list-controls">
            <div class="search">
              <svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="4.25"/><path d="m10 10 3.5 3.5"/></svg>
              <input id="filter" type="search" maxlength="250" value={query} bind:this={filter} oninput={changeFilter}
                placeholder={"Search " + section} aria-label={"Search " + section}>
            </div>
            <button id="downloads-folder" type="button" aria-label="Open Downloads folder" hidden={section !== "downloads"}
              onclick={() => { notice = ""; post({ cmd: "openDownloadsFolder" }); }}>Open <span>Downloads</span> folder</button>
          </div>
          <div id="selection" class="actions" hidden={!rows.length}>
            <label>
              <Checkbox.Root id="select-page" class="record-checkbox" aria-label="Select page"
                checked={rows.length > 0 && selected.size === rows.length}
                indeterminate={selected.size > 0 && selected.size < rows.length} onCheckedChange={selectPage}>
                {#if selected.size > 0 && selected.size < rows.length}<Minus size={12} />
                {:else if selected.size}<Check size={12} />{/if}
              </Checkbox.Root>
              Select page
            </label>
            <button id="delete-selected" type="button" disabled={!selected.size} onclick={() => confirmDelete([...selected])}>
              {selected.size ? `Delete selected (${selected.size})` : "Delete selected"}
            </button>
          </div>
          <p id="notice" role="status" hidden={!notice}>{notice}</p>
          <p id="empty" role="status" hidden={!loaded || !!rows.length}>
            {query.trim() ? "No matching results." : unassigned ? "No unassigned passwords." : emptyCopy[section]}
          </p>
          <!-- svelte-ignore a11y_no_noninteractive_tabindex (The scrollable record list accepts Page Down and End.) -->
          <ul id="entries" role="list" tabindex="0" bind:this={entries} hidden={!rows.length} aria-busy={!loaded}>
            {#each rows as item (keyFor(item))}
              {@const key = keyFor(item)}
              {@const download = section === "downloads"}
              {@const title = download ? item.name || "Download" : item.title || item.url || ""}
              {@const location = item.path || item.url}
              {@const summary = detail(item)}
              <li class="entry" data-key={key}>
                <Checkbox.Root class="record-checkbox" data-control="select" aria-label={"Select " + title}
                  checked={selected.has(key)} onCheckedChange={(checked) => checked ? selected.add(key) : selected.delete(key)}>
                  {#if selected.has(key)}<Check size={12} />{/if}
                </Checkbox.Root>
                <div>
                  {#if download || section === "passwords"}
                    <span class="entry-title">{title}</span>
                    {#if section === "passwords"}<div class="entry-location username">{item.username || "No username"}</div>{/if}
                  {:else}
                    <button type="button" class="entry-title" data-control="open-page"
                      onclick={() => { notice = ""; post({ cmd: "openPage", url: item.url }); }}>{title}</button>
                  {/if}
                  {#if location}<div class="entry-location" title={location}>{location}</div>{/if}
                  {#if summary}<div class="entry-status">{summary}</div>{/if}
                </div>
                <div class="actions">
                  {#if unassigned}
                    <button type="button" data-control="assign" title={"Assign to " + spaceName}
                      onclick={() => { notice = ""; post({ cmd: "assignPassword", key }); }}>Assign to this space</button>
                  {/if}
                  {#if download && item.state === "completed"}
                    {#if item.open}
                      <button type="button" data-control="open-download" aria-label={"Open " + title}
                        onclick={() => { notice = ""; post({ cmd: "openDownload", id: item.id }); }}>Open</button>
                    {/if}
                    <button type="button" data-control="reveal" aria-label={"Show in folder " + title}
                      onclick={() => { notice = ""; post({ cmd: "revealDownload", id: item.id }); }}>Show in folder</button>
                  {/if}
                  <button type="button" data-control="delete" aria-label={"Delete " + title} onclick={() => confirmDelete([key])}>Delete</button>
                </div>
              </li>
            {/each}
          </ul>
          <div id="pages" class="actions" hidden={!loaded || (offset === 0 && nextOffset >= total)}>
            <span id="range" aria-live="polite">{offset + 1}–{nextOffset} of {total}</span>
            <button id="previous" type="button" disabled={offset === 0} onclick={() => goToPage(previousOffset)}>Previous</button>
            <button id="next" type="button" disabled={nextOffset >= total} onclick={() => goToPage(nextOffset)}>Next</button>
          </div>
        </section>
      </div>
    </main>
  {/snippet}
</Tabs.Root>

{#if deletion}
  <Modal id="delete-dialog" bind:open={showDelete} onCloseAutoFocus={closeFocus}
    title={deletion.keys.length === 1 ? `Delete this ${recordNames[deletion.section]}?` : `Delete ${deletion.keys.length} ${pluralNames[deletion.section]}?`}>
    <div class="actions">
      <button type="button" onclick={() => { showDelete = false; }}>Cancel</button>
      <button type="button" class="primary" onclick={deleteEntries}>Delete</button>
    </div>
  </Modal>
{/if}
