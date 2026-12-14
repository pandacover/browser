<script lang="ts">
  import { Select, Switch, Tabs } from "bits-ui";
  import { onMount } from "svelte";
  import Performance from "./Performance.svelte";
  import Modal from "./Modal.svelte";
  import { connect, send, type SettingsSnapshot } from "./bridge";

  const categories = [
    ["appearance", "Appearance"],
    ["updates", "Updates"],
    ["performance", "Performance"],
    ["import", "Import"],
    ["passwords", "Passwords"],
  ];
  const fontSizes = [90, 100, 110, 125].map((scale) => ({ value: String(scale), label: `${scale}%` }));
  const narrow = matchMedia("(max-width: 420px)");
  let orientation = $state<"horizontal" | "vertical">(narrow.matches ? "horizontal" : "vertical");
  let settings = $state.raw<SettingsSnapshot>();
  let restarting = $state(false);
  let update = $derived(settings?.update);
  let importDisabled = $derived(!settings || settings.importBusy);

  let updateState = $derived.by(() => {
    if (!update) return "";
    const { status, next, percent, checked, error } = update;
    const labels = {
      idle: error ? "Update check failed." : checked ? "Browser is up to date." : "Check for a newer version.",
      checking: "Checking for updates…",
      available: `Version ${next} is available.`,
      downloading: `Downloading ${next} · ${percent}%`,
      ready: `Version ${next} is ready to install.`,
      installing: "Installing the update…",
    };
    return labels[status];
  });
  let updateAction = $derived(update?.status === "ready" ? "Restart to update"
    : update?.status === "available" && update.canInstall ? "Download update" : "Check for updates");
  let updateDisabled = $derived(!update || ["checking", "downloading", "installing"].includes(update.status));
  let updateNote = $derived(update && (!update.canInstall ? update.unavailable
    : update.status === "ready" ? "The update also installs when you quit." : ""));

  onMount(() => {
    const onResize = () => { orientation = narrow.matches ? "horizontal" : "vertical"; };
    narrow.addEventListener("change", onResize);
    const disconnect = connect((snapshot) => { settings = snapshot; });
    return () => {
      disconnect();
      narrow.removeEventListener("change", onResize);
    };
  });

  $effect(() => {
    if (update?.status !== "ready") restarting = false;
  });

  function onUpdateAction() {
    if (update?.status === "ready") {
      restarting = true;
    } else if (update?.status === "available" && update.canInstall) {
      send({ cmd: "downloadUpdate" });
    } else {
      send({ cmd: "checkUpdate" });
    }
  }

  function restartForUpdate() {
    restarting = false;
    if (update?.status === "ready") send({ cmd: "restartForUpdate" });
  }
</script>

<Tabs.Root value="appearance" {orientation} class="section-page settings-page">
  {#snippet child({ props })}
    <main {...props}>
      <header class="section-nav">
        <h1>Settings</h1>
        <Tabs.List class="section-tabs" aria-label="Settings categories">
          {#each categories as [id, label] (id)}
            <Tabs.Trigger id={id + "-tab"} value={id}>{label}</Tabs.Trigger>
          {/each}
        </Tabs.List>
      </header>
      <div class="section-content">
        <p id="storage-error" class="result" role="alert" hidden={!settings?.storageError}>{settings?.storageError && settings.storageError + " Browser will retry while it’s open."}</p>
        <p id="storage-issue" class="result" role="status" hidden={!settings?.storageIssue}>{settings?.storageIssue}</p>
        <Tabs.Content id="appearance" value="appearance">
          {#snippet child({ props })}
            <section {...props}>
              <h2>Appearance</h2>
              <div class="row">
                <div>
                  <h3>Space theme</h3>
                  <p>Choose colors, a background and materials for <strong>{settings?.spaceName || "this space"}</strong>.</p>
                </div>
                <button type="button" data-command="openAppearance" disabled={!settings}
                  onclick={() => send({ cmd: "openAppearance" })}>Customize appearance…</button>
              </div>
              <div class="row">
                <div>
                  <h3 id="sidebar-label">Show sidebar</h3>
                  <p id="sidebar-description">Keep your spaces and tabs visible beside the page.</p>
                </div>
                <Switch.Root id="sidebar" class="switch" aria-labelledby="sidebar-label"
                  aria-describedby="sidebar-description" data-command="toggleSidebar" disabled={!settings}
                  bind:checked={() => settings?.sidebarDocked ?? false, () => send({ cmd: "toggleSidebar" })} />
              </div>
              <div class="row">
                <div>
                  <h3><label id="interface-font-label" for="interface-font">Interface font size</label></h3>
                  <p id="interface-font-description">Changes text size in the browser interface.</p>
                </div>
                <Select.Root type="single" items={fontSizes} disabled={!settings}
                  bind:value={() => String(settings?.interfaceFontScale ?? 100), (value) => send({ cmd: "setInterfaceFont", scale: Number(value) })}>
                  <Select.Trigger id="interface-font" class="font-size-trigger"
                    aria-labelledby="interface-font-label" aria-describedby="interface-font-description">
                    <Select.Value />
                    <span class="font-size-chevron" aria-hidden="true"></span>
                  </Select.Trigger>
                  <Select.Content id="interface-font-options" class="font-size-menu" aria-labelledby="interface-font-label" align="end" sideOffset={5}>
                    <Select.Viewport>
                      {#each fontSizes as { value, label } (value)}
                        <Select.Item class="font-size-option" {value} {label}>{label}</Select.Item>
                      {/each}
                    </Select.Viewport>
                  </Select.Content>
                </Select.Root>
              </div>
            </section>
          {/snippet}
        </Tabs.Content>

        <Tabs.Content id="updates" value="updates">
          {#snippet child({ props })}
            <section {...props}>
              <h2>Browser updates</h2>
              <div class="row version">
                <div>
                  <h3>Installed version <span id="version" class="num">{update?.current}</span></h3>
                  <p id="update-state" role="status">{updateState}</p>
                  <p id="update-error" role="alert" hidden={!update?.error}>{update?.error}</p>
                </div>
                <div class="actions">
                  <button id="update-action" class="primary" type="button" disabled={updateDisabled} onclick={onUpdateAction}>{updateAction}</button>
                  <a id="releases" href="https://github.com/pandacover/browser/releases/latest" target="_blank" rel="noopener"
                      hidden={update?.status !== "available" || update.canInstall}>View release</a>
                </div>
              </div>
              <p id="update-note" class="detail" hidden={!updateNote}>{updateNote}</p>
              <p id="release-notes" class="detail notes" hidden={!update?.notes}>{update?.notes}</p>
            </section>
          {/snippet}
        </Tabs.Content>

        <Tabs.Content id="performance" value="performance">
          {#snippet child({ props })}
            <section {...props}>
              <Performance {settings} />
            </section>
          {/snippet}
        </Tabs.Content>

        <Tabs.Content id="import" value="import">
          {#snippet child({ props })}
            <section {...props}>
              <h2>Import from Arc</h2>
              <div class="row">
                <div>
                  <h3>Spaces and browsing data</h3>
                  <p>Bring over Spaces, pinned and open tabs, Favorites, bookmarks, recent history, and archived tabs from Arc on this computer or a backup.</p>
                </div>
                <button class="primary" type="button" data-import data-command="importInstalledArc" disabled={importDisabled}
                    onclick={() => send({ cmd: "importInstalledArc" })}>Import from this computer</button>
              </div>
              <div class="row">
                <div>
                  <h3>Arc backup</h3>
                  <p>Choose an Arc data folder, <code>StorableSidebar.json</code>, or <code>Arc Data Export.md</code> from Arc’s Advanced settings.</p>
                </div>
                <div class="actions">
                  <button type="button" data-import data-command="chooseArcFile" disabled={importDisabled}
                    onclick={() => send({ cmd: "chooseArcFile" })}>Choose file…</button>
                  <button type="button" data-import data-command="chooseArcFolder" disabled={importDisabled}
                    onclick={() => send({ cmd: "chooseArcFolder" })}>Choose folder…</button>
                </div>
              </div>
              <p class="detail">Pinned tabs stay in their original spaces. Arc Favorites become pins in each imported space that uses their profile, or bookmarks when that profile has no space. Folder contents and split views come over as individual tabs. Markdown exports bring links in as pinned tabs. Cookies, extensions, passkeys, and Arc-only content such as Easels and Boosts stay in Arc.</p>
              <p id="arc-status" class="result" role="status" hidden={!settings?.arcStatus}>{settings?.arcStatus}</p>
            </section>
          {/snippet}
        </Tabs.Content>

        <Tabs.Content id="passwords" value="passwords">
          {#snippet child({ props })}
            <section {...props}>
              <h2>Passwords</h2>
              <div class="row">
                <div>
                  <h3>Saved passwords</h3>
                  <p>In Arc, open <code>arc://password-manager/settings</code> and export your passwords. Import the CSV into <strong id="password-space">{settings?.spaceName || "this space"}</strong>, then delete the CSV from disk.</p>
                </div>
                <div class="actions">
                  <button type="button" data-import data-command="choosePasswords" disabled={importDisabled}
                    onclick={() => send({ cmd: "choosePasswords" })}>Import password CSV…</button>
                  <button type="button" data-command="managePasswords" disabled={!settings}
                    onclick={() => send({ cmd: "managePasswords" })}>Manage sign-ins</button>
                </div>
              </div>
              <p id="password-status" class="result" role="status" hidden={!settings?.passwordStatus}>{settings?.passwordStatus}</p>
            </section>
          {/snippet}
        </Tabs.Content>
      </div>
    </main>
  {/snippet}
</Tabs.Root>

<Modal id="restart" title="Restart to install the update?" bind:open={restarting}
  icon="update" description="Browser will reopen with your saved tabs. Running tasks will stop.">
  <div class="actions">
    <button type="button" onclick={() => { restarting = false; }}>Cancel</button>
    <button type="button" class="primary" onclick={restartForUpdate}>Restart</button>
  </div>
</Modal>
