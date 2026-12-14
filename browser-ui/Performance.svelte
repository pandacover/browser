<script lang="ts">
  import { Switch } from "bits-ui";
  import { send, type SettingsSnapshot } from "./bridge";

  let { settings }: { settings?: SettingsSnapshot } = $props();
  let prefs = $derived(settings?.performance);
  let hostname = $state("");
  let submitted = $state("");
  const controls = [
    ["dataSaver", "Data Saver", "Enable all nine options, including Google preconnection. Turn off to restore your choices, or edit an option to customize."],
    ["blockAds", "Block ads", "Skip requests to known advertising networks."],
    ["blockTrackers", "Block trackers", "Skip requests to known analytics and tracking services."],
    ["preventAutoplay", "Prevent autoplay", "Pause audio and video until you interact with the page."],
    ["deferMedia", "Defer offscreen media", "Ask pages to load distant images and frames later and limit media preloading."],
    ["prioritizeForeground", "Prioritize visible tabs", "Give the page you’re using a head start over background tabs and research."],
    ["adaptiveResources", "Adapt to device resources", "Limit parallel tasks on slower devices. On Windows, put idle tabs to sleep sooner."],
    ["progressiveReads", "Read pages early", "Let the agent start reading useful text while the rest of the page loads."],
    ["lightweightFetch", "Lightweight research", "Try reading research pages without external scripts or heavy media. Retry with the full page when needed."],
    ["prewarm", "Preconnect to Google", "When a search looks likely, the browser may contact Google before you submit. Your search terms stay on this device until you submit."],
  ] as const;

  function addException(e: SubmitEvent) {
    e.preventDefault();
    submitted = hostname;
    send({ cmd: "setPerformance", key: "exception", host: hostname.trim(), enabled: true });
  }

  $effect(() => {
    if (submitted && prefs?.exceptions.includes(submitted.trim().toLowerCase().replace(/\.$/, ""))) {
      if (hostname === submitted && !settings?.performanceError) hostname = "";
      submitted = "";
    }
  });
</script>

<h2>Performance</h2>
<p class="detail">Changes apply across spaces. Reload open pages to apply all changes.</p>
{#each controls as [key, label, description] (key)}
  <div class="row" class:version={key === "dataSaver"}>
    <div>
      <h3 id={key + "-label"}>{label}</h3>
      <p id={key + "-description"}>{description}</p>
    </div>
    <Switch.Root id={key} class="switch" aria-labelledby={key + "-label"} aria-describedby={key + "-description"}
      disabled={!prefs} bind:checked={() => !!(prefs?.dataSaver || prefs?.[key]),
      (enabled) => send({ cmd: "setPerformance", key, enabled })} />
  </div>
{/each}
<h3><label for="site-exception">Site exceptions</label></h3>
<p class="detail" id="site-help">Allow a site to load normally. Enter its exact hostname, including www if needed.</p>
<form class="actions" onsubmit={addException}>
  <input id="site-exception" aria-describedby="site-help" placeholder="www.example.com" bind:value={hostname}
    maxlength="253" autocomplete="off" spellcheck="false" disabled={!prefs} />
  <button type="submit" disabled={!prefs || !hostname.trim()}>Add site</button>
</form>
{#if settings?.performanceError}<p role="alert" class="result">{settings.performanceError}</p>{/if}
{#each prefs?.exceptions ?? [] as host (host)}
  <div class="row">
    <span>{host}</span>
    <button type="button" aria-label={"Remove " + host}
      onclick={() => send({ cmd: "setPerformance", key: "exception", host, enabled: false })}>Remove</button>
  </div>
{/each}
