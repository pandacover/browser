<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import ArrowLeft from "@lucide/svelte/icons/arrow-left";
  import Check from "@lucide/svelte/icons/check";
  import ImagePlus from "@lucide/svelte/icons/image-plus";
  import Minus from "@lucide/svelte/icons/minus";
  import PenLine from "@lucide/svelte/icons/pen-line";
  import Plus from "@lucide/svelte/icons/plus";
  import RotateCcw from "@lucide/svelte/icons/rotate-ccw";
  import SwatchBook from "@lucide/svelte/icons/swatch-book";
  import Trash2 from "@lucide/svelte/icons/trash-2";
  import { assetId, clamp, colorPoint, fieldColor, gradient, imageColors, importImage, materials, plain } from "./Appearance";
  import { editAppearance, type Appearance, type AppearanceSession, type ThemePreset } from "./bridge";

  let { session }: { session: AppearanceSession } = $props();
  // The command surface mounts a new component for every native editor session.
  const initial = untrack(() => session);
  const defaults = plain(initial.space.color || initial.colors[0]);
  const sections = ["Color", "Background", "Materials"] as const;
  const scenes = ["Reverie", "Afterglow", "Solitude", "Celestial", "Eden", "Drift"];
  const surfaceNames = { sidebar: "Sidebar", toolbar: "Toolbar", tabs: "Tab list", agent: "Agent panel" };
  const materialKeys = Object.keys(materials) as Appearance["material"][];
  const surfaceKeys = Object.keys(surfaceNames) as (keyof Appearance["opacity"])[];
  const send = (message: Parameters<typeof editAppearance>[1]) => editAppearance(initial.token, message);

  let draft = $state.raw<Appearance>(initial.appearance ?? defaults);
  let unchangedDefault = $state(!initial.appearance);
  let section = $state<typeof sections[number]>("Color");
  let point = $state(0);
  let current = $derived(draft.points[point]);
  let hex = $state((initial.appearance ?? defaults).points[0].color);
  let presets = $state.raw(initial.presets);
  let assets = $state.raw(initial.assets);
  let saved = $state(false);
  let rename = $state("");
  let name = $state("");
  let removing = $state("");
  let note = $state("");
  let pending = $state(false);
  let errorText = $state("");
  let loading = $state("");

  export function reportError(message: { token?: number; text: string; presets?: ThemePreset[] }) {
    if (message.token !== undefined && message.token !== initial.token) return;
    active = true;
    pending = false;
    note = "";
    errorText = message.text;
    if (message.presets) presets = message.presets;
  }

  export function receiveImage(message: { token: number; id: string; data: string | null }) {
    if (message.token !== initial.token || message.id !== loading) return;
    loading = "";
    if (message.data) assets = { [message.id]: message.data };
  }

  let importing = $state(false);
  let imageError = $state("");
  let palette = $state<string[]>([]);
  let reducedTransparency = $state(false);
  let crop = $derived(source(draft.wallpaper));
  let content: HTMLDivElement;
  let editor: HTMLDivElement;
  let nameField = $state<HTMLInputElement>(null!);
  let fileInput = $state<HTMLInputElement>(null!);
  let field = $state<HTMLDivElement>(null!);
  let frame = 0;
  let active = true;

  function source(id: string, thumbnail = false) {
    if (!id) return "";
    if (scenes.some(scene => scene.toLowerCase() === id)) return `wallpapers/${id}${thumbnail ? "-thumb" : ""}.webp`;
    return assets[id] ?? "";
  }

  function preview(change: Partial<Appearance>, reset = false) {
    errorText = "";
    draft = { ...draft, ...change };
    unchangedDefault = reset;
    if (!frame) frame = requestAnimationFrame(() => {
      frame = 0;
      if (active) send({ cmd: "previewAppearance", appearance: unchangedDefault ? null : draft });
    });
  }

  function finish(apply: boolean) {
    if (pending) return;
    pending = true;
    cancelAnimationFrame(frame);
    frame = 0;
    active = false;
    if (apply) send({ cmd: "applyAppearance", appearance: unchangedDefault ? null : draft });
    else send({ cmd: "close" });
  }

  function replace(next: Appearance, reset = false) {
    loading = "";
    if (next.wallpaper && !source(next.wallpaper)) {
      loading = next.wallpaper;
      send({ cmd: "loadWallpaper", id: next.wallpaper });
    }
    preview(next, reset);
    point = 0;
    hex = next.points[0].color;
    palette = [];
    imageError = "";
    content.scrollTop = 0;
  }

  function keyboard(event: KeyboardEvent) {
    if (event.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      finish(false);
    } else if (event.key === "Tab") {
      const buttons = editor.querySelectorAll<HTMLElement>("button:enabled, input:enabled:not([hidden]), summary");
      const first = buttons[0], last = buttons[buttons.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last?.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first?.focus();
      }
    }
  }

  onMount(() => {
    editor.querySelector<HTMLButtonElement>(".ae-sections button")?.focus({ preventScroll: true });
    const transparency = matchMedia("(prefers-reduced-transparency: reduce)");
    const syncPreference = () => { reducedTransparency = transparency.matches; };
    syncPreference();
    transparency.addEventListener("change", syncPreference);
    window.addEventListener("keydown", keyboard);
    return () => {
      active = false;
      cancelAnimationFrame(frame);
      transparency.removeEventListener("change", syncPreference);
      window.removeEventListener("keydown", keyboard);
    };
  });

  function selectPoint(index: number) {
    point = index;
    hex = draft.points[index].color;
  }

  function setPoint(next: Appearance["points"][number]) {
    preview({ points: draft.points.map((p, i) => i === point ? next : p) });
    hex = next.color;
  }

  function addPoint() {
    const x = (current.x + .28) % 1;
    const y = clamp(current.y + (current.y > .4 ? -.12 : .12));
    preview({ points: [...draft.points, { color: fieldColor(x, y), x, y }] });
    selectPoint(draft.points.length - 1);
    tick().then(() => field.querySelectorAll("button")[point]?.focus());
  }

  function removePoint() {
    preview({ points: draft.points.filter((_, i) => i !== point) });
    selectPoint(Math.max(0, point - 1));
    tick().then(() => field.querySelectorAll("button")[point]?.focus());
  }

  function move(x: number, y: number) {
    x = clamp(x);
    y = clamp(y);
    setPoint({ x, y, color: fieldColor(x, y) });
  }

  function dragColor(event: PointerEvent) {
    if (!field.hasPointerCapture(event.pointerId)) return;
    const rect = field.getBoundingClientRect();
    move((event.clientX - rect.left) / rect.width, (event.clientY - rect.top) / rect.height);
  }

  function startColor(event: PointerEvent) {
    if (event.button !== 0 || !event.isPrimary) return;
    const target = (event.target as Element).closest("button");
    if (target) selectPoint(Number(target.dataset.index));
    field.setPointerCapture(event.pointerId);
    if (!target) dragColor(event);
    field.querySelectorAll("button")[point]?.focus({ preventScroll: true });
  }

  function direction(event: KeyboardEvent, update: (dx: number, dy: number) => void) {
    const dx = Number(event.key === "ArrowRight") - Number(event.key === "ArrowLeft");
    const dy = Number(event.key === "ArrowDown") - Number(event.key === "ArrowUp");
    if (!dx && !dy) return;
    event.preventDefault();
    const step = event.shiftKey ? 10 : 1;
    update(dx * step, dy * step);
  }

  function typeColor(value: string) {
    hex = value;
    if (/^#?[\da-f]{6}$/i.test(value)) setPoint(colorPoint("#" + value.replace("#", "").toLowerCase()));
  }

  function material(key: Appearance["material"]) {
    return { material: key, opacity: { ...materials[key] } };
  }

  function wallpaper(id: string) {
    loading = "";
    imageError = "";
    palette = [];
    const solid = draft.material === "solid" && draft.opacity.sidebar === 100 &&
      draft.opacity.agent === 100 && draft.opacity.toolbar === 100 && !draft.opacity.tabs;
    preview({ wallpaper: id, x: 50, y: 50, zoom: 100, ...(id && solid ? material("frosted") : {}) });
    tick().then(() => { content.scrollTop = 0; });
  }

  function suggest(image: HTMLImageElement) {
    try {
      palette = imageColors(image);
    } catch {
      // A packaged UI may disallow canvas reads from its local asset scheme.
      const fallback: Record<string, string[]> = {
        reverie: ["#c1afe9", "#efb9b5"], afterglow: ["#edb799", "#9392bd"],
        solitude: ["#719692", "#c7cebc"], celestial: ["#6a70b8", "#bf8ac1"],
        eden: ["#86af85", "#e8ca93"], drift: ["#88bbce", "#c79acf"],
      };
      palette = fallback[draft.wallpaper] ?? [];
    }
  }

  function usePalette() {
    preview({ points: palette.map(colorPoint) });
    selectPoint(0);
    section = "Color";
    content.scrollTop = 0;
  }

  function chooseImage() {
    send({ cmd: "choosingWallpaper", active: true });
    fileInput.click();
  }

  async function onFile() {
    send({ cmd: "choosingWallpaper", active: false });
    const file = fileInput.files?.[0];
    if (!file) return;
    fileInput.value = "";
    importing = true;
    imageError = "";
    try {
      const data = await importImage(file);
      if (!active) return;
      const id = assetId();
      assets = { [id]: data };
      send({ cmd: "importWallpaper", id, data });
      wallpaper(id);
    } catch (error) {
      imageError = error instanceof Error && !(error instanceof DOMException)
        ? error.message : "Couldn’t open that image. Try another JPEG, PNG or WebP.";
    } finally {
      importing = false;
    }
  }

  let drag = { clientX: 0, clientY: 0, x: 50, y: 50 };
  function startCrop(event: PointerEvent & { currentTarget: HTMLButtonElement }) {
    if (event.button !== 0 || !event.isPrimary) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    drag = { clientX: event.clientX, clientY: event.clientY, x: draft.x, y: draft.y };
  }

  function dragCrop(event: PointerEvent & { currentTarget: HTMLButtonElement }) {
    const box = event.currentTarget;
    if (!box.hasPointerCapture(event.pointerId)) return;
    const image = box.querySelector("img");
    if (!image?.naturalWidth) return;
    const scale = Math.max(box.clientWidth / image.naturalWidth, box.clientHeight / image.naturalHeight) * draft.zoom / 100;
    const x = drag.x + 100 * (drag.clientX - event.clientX) / Math.max(1, scale * image.naturalWidth - box.clientWidth);
    const y = drag.y + 100 * (drag.clientY - event.clientY) / Math.max(1, scale * image.naturalHeight - box.clientHeight);
    preview({ x: Math.round(clamp(x, 100)), y: Math.round(clamp(y, 100)) });
  }

  function savedView(open: boolean) {
    saved = open;
    name = rename = removing = note = "";
    content.scrollTop = 0;
    tick().then(() => open ? nameField?.focus() : editor.querySelector<HTMLButtonElement>(".ae-sections [aria-pressed=true]")?.focus());
  }

  function saveTheme(event: SubmitEvent) {
    event.preventDefault();
    if (!name.trim()) return;
    const old = presets.find(p => p.id === rename);
    const item = { id: old?.id ?? assetId(), name: name.trim(), appearance: old?.appearance ?? draft };
    errorText = "";
    send({ cmd: "savePreset", ...item });
    presets = old ? presets.map(p => p.id === item.id ? item : p) : [item, ...presets];
    name = rename = removing = "";
    note = old ? "Theme renamed." : "Theme saved.";
    nameField.focus();
  }

  function deleteTheme(item: ThemePreset) {
    errorText = "";
    send({ cmd: "deletePreset", id: item.id });
    presets = presets.filter(p => p.id !== item.id);
    name = rename = removing = "";
    note = "Theme deleted.";
    nameField.focus();
  }
</script>

{#snippet slider(label: string, value: number, update: (v: number) => void, reset: number, max = 100, min = 0, unit = "%")}
  <div class="ae-slider">
    <label>{label}
      <input type="range" {min} {max} {value} aria-valuetext={value + unit}
        style:--progress={((value - min) / (max - min)) * 100 + "%"}
        oninput={e => update(e.currentTarget.valueAsNumber)} />
    </label>
    <span class="num">{value}{unit}</span>
    <button type="button" class="ae-icon" aria-label={"Reset " + label.toLowerCase()} title={"Reset " + label.toLowerCase()}
      disabled={value === reset} onclick={() => update(reset)}><RotateCcw /></button>
  </div>
{/snippet}

<div id="appearance-editor" bind:this={editor} role="dialog" aria-labelledby="ae-title">
  <header>
    <div>
      <h1 id="ae-title">{saved ? "Saved themes" : "Customize appearance"}</h1>
      <p class="ae-space" title={session.space.name}><span style:background={gradient(draft)}></span>{session.space.name}</p>
    </div>
    <button class="ae-button" type="button" aria-label={saved ? "Back to appearance" : "Saved themes"} onclick={() => savedView(!saved)}>
      {#if saved}<ArrowLeft /> Back{:else}<SwatchBook /> Themes{/if}
    </button>
  </header>

  {#if !saved}
    <div class="ae-sections" role="group" aria-label="Appearance">
      {#each sections as tab}
        <button type="button" aria-pressed={tab === section} onclick={() => { section = tab; content.scrollTop = 0; }}>{tab}</button>
      {/each}
    </div>
  {/if}

  <div class="ae-content" bind:this={content}>
    {#if saved}
      <form class="ae-row" onsubmit={saveTheme}>
        <input type="text" aria-label="Theme name" required maxlength="40" placeholder="Name this theme" bind:value={name} bind:this={nameField} />
        <button type="submit" class="ae-button" disabled={!name.trim()}>{rename ? "Rename" : "Save theme"}</button>
      </form>
      {#if rename}
        <button type="button" class="ae-link" onclick={() => { name = rename = ""; }}>Cancel rename</button>
      {/if}
      <p class="ae-note" role="status">{note || "Theme changes are saved immediately. Choose a theme to preview a copy in this space."}</p>
      {#each presets as preset (preset.id)}
        <div class="ae-preset">
          <button type="button" class="ae-preview" onclick={() => { replace(preset.appearance); savedView(false); }}>
            <span style:background={gradient(preset.appearance)}>
              {#if source(preset.appearance.wallpaper, true)}<img src={source(preset.appearance.wallpaper, true)} alt="" />{/if}
            </span>
            {preset.name}
          </button>
          <button type="button" class="ae-icon" aria-label={"Rename " + preset.name} title="Rename"
            onclick={() => { name = preset.name; rename = preset.id; removing = note = ""; nameField.select(); }}><PenLine /></button>
          <button type="button" class="ae-icon" aria-label={"Delete " + preset.name} title="Delete"
            onclick={() => { removing = preset.id; note = ""; }}><Trash2 /></button>
        </div>
        {#if removing === preset.id}
          <div class="ae-confirm">
            <p>Delete “{preset.name}”? Spaces using it will keep their appearance.</p>
            <div class="ae-row">
              <button type="button" class="ae-button" onclick={() => { removing = ""; }}>Keep</button>
              <button type="button" class="ae-button ae-danger" onclick={() => deleteTheme(preset)}>Delete theme</button>
            </div>
          </div>
        {/if}
      {:else}
        <div class="ae-placeholder">
          <SwatchBook /><strong>No saved themes yet</strong>
          <p>Save this look to reuse it in your other spaces.</p>
        </div>
      {/each}
    {:else if section === "Color"}
      <div class="ae-field" bind:this={field} role="group" aria-label="Color field"
        onpointerdown={startColor} onpointermove={dragColor}>
        {#each draft.points as p, index}
          <button type="button" class="ae-handle" data-index={index} aria-pressed={point === index}
            aria-label={`Color ${index + 1} of ${draft.points.length}, ${p.color}. Use arrow keys to adjust.`}
            style:left={`clamp(16px, ${p.x * 100}%, 100% - 16px)`} style:top={`clamp(16px, ${p.y * 100}%, 100% - 16px)`}
            style:background={p.color} onfocus={() => selectPoint(index)} onclick={() => selectPoint(index)}
            onkeydown={e => direction(e, (dx, dy) => move(p.x + dx / 100, p.y + dy / 100))}></button>
        {/each}
      </div>
      <div class="ae-row ae-point-row">
        <div class="ae-row">
          {#each draft.points as p, i}
            <button type="button" class="ae-swatch" title={"Edit color " + (i + 1)} style:background={p.color}
              aria-label={"Edit color " + (i + 1)} aria-pressed={point === i} onclick={() => selectPoint(i)}></button>
          {/each}
          <button type="button" class="ae-icon" title="Add gradient point" aria-label="Add gradient point" disabled={draft.points.length === 3} onclick={addPoint}><Plus /></button>
          <button type="button" class="ae-icon" title="Remove color" aria-label="Remove color" disabled={draft.points.length === 1} onclick={removePoint}><Minus /></button>
        </div>
        <input class="ae-hex" type="text" aria-label="Hex color" spellcheck="false" maxlength="7" value={hex}
          oninput={e => typeColor(e.currentTarget.value)} onblur={() => { hex = current.color; }} />
      </div>
      <div class="ae-swatches" role="group" aria-label="Space colors">
        {#each session.colors as color}
          <button type="button" class="ae-swatch" style:background={color} aria-label={color}
            aria-pressed={current.color === color} onclick={() => setPoint(colorPoint(color))}></button>
        {/each}
      </div>
      <div class="ae-controls">
        {@render slider("Intensity", draft.intensity, intensity => preview({ intensity }), defaults.intensity)}
        {@render slider("Grain", draft.grain, grain => preview({ grain }), defaults.grain)}
      </div>
      <p class="ae-note">Drag to pick a color. Add points to blend a gradient.</p>
    {:else if section === "Background"}
      {#if crop}
        <button type="button" class="ae-crop" aria-label="Drag to position the image or use the arrow keys." onpointerdown={startCrop} onpointermove={dragCrop}
          onkeydown={e => direction(e, (dx,dy) => preview({x:clamp(draft.x - dx, 100),y:clamp(draft.y - dy, 100)}))}>
          {#key crop}
            <img src={crop} alt="" draggable="false" onload={e => suggest(e.currentTarget as HTMLImageElement)}
              onerror={() => { imageError = "Image unavailable. Choose another background."; }}
              style:object-position={`${draft.x}% ${draft.y}%`} style:transform-origin={`${draft.x}% ${draft.y}%`}
              style:transform={`scale(${draft.zoom / 100})`} style:filter={`blur(${draft.blur / 4}px) brightness(${100 - draft.dim * .8}%)`} />
          {/key}
          <span>Drag to position</span>
        </button>
        <div class="ae-row ae-between">
          <button type="button" class="ae-link" disabled={!palette.length} onclick={usePalette}>
            {#each palette as color}<span class="ae-sample" style:background={color}></span>{/each}
            Use image colors
          </button>
          <button type="button" class="ae-link" onclick={() => preview({ x: 50, y: 50, zoom: 100 })}>Reset crop</button>
        </div>
        <div class="ae-controls ae-crop-controls">
          {@render slider("Zoom", draft.zoom, zoom => preview({ zoom }), 100, 250, 100)}
          {@render slider("Dim", draft.dim, dim => preview({ dim }), 0)}
          {@render slider("Blur", draft.blur, blur => preview({ blur }), 0, 32, 0, "px")}
        </div>
      {/if}
      <div class="ae-row ae-choices">
        <button type="button" class="ae-button" aria-pressed={!draft.wallpaper} onclick={() => wallpaper("")}>
          {#if !draft.wallpaper}<Check />{/if} None
        </button>
        <button type="button" class="ae-button" disabled={importing} onclick={chooseImage}>
          <ImagePlus />{importing ? "Preparing…" : "Choose image…"}
        </button>
        <input type="file" accept="image/jpeg,image/webp,image/png" hidden bind:this={fileInput}
          onchange={onFile} oncancel={() => send({ cmd: "choosingWallpaper", active: false })} />
      </div>
      {#if loading}<p role="status" class="ae-note">Loading image…</p>
      {:else if imageError || (draft.wallpaper && !crop)}<p role="alert" class="ae-error">{imageError || "Image unavailable. Choose a new background."}</p>{/if}
      <div class="ae-grid">
        {#each scenes as scene}
          {@const id = scene.toLowerCase()}
          <button type="button" class="ae-scene" aria-pressed={draft.wallpaper === id} onclick={() => wallpaper(id)}>
            <img src={source(id, true)} alt="" />
            {#if draft.wallpaper === id}<span class="ae-check"><Check /></span>{/if}
            {scene}
          </button>
        {/each}
      </div>
      {#if !crop}<p class="ae-note">Choose a scene or add a JPEG, PNG or WebP. Photos stay on this device.</p>{/if}
    {:else}
      <div class="ae-grid">
        {#each materialKeys as key}
          <button type="button" class="ae-material" aria-pressed={draft.material === key} onclick={() => preview(material(key))}>
            <span class="ae-window" style:background={gradient(draft)}>
              {#if crop}<img src={crop} alt="" />{/if}
              <span class="ae-glaze" style:--alpha={materials[key].sidebar + "%"}><span></span></span>
              {#if draft.material === key}<span class="ae-check"><Check /></span>{/if}
            </span>
            {key[0].toUpperCase() + key.slice(1)}
          </button>
        {/each}
      </div>
      <p class="ae-note">{draft.material === "solid" ? "An opaque surface keeps the browser quiet and focused."
        : draft.material === "frosted" ? "Soft blur lets the colors of your background show through."
        : "A lighter tint reveals more of your background."}</p>
      <details>
        <summary>Surface opacity</summary>
        <div class="ae-controls">
          {#each surfaceKeys as key}
            {@render slider(surfaceNames[key], draft.opacity[key], value => preview({ opacity: { ...draft.opacity, [key]: value } }), materials[draft.material][key])}
          {/each}
        </div>
        <p class="ae-note">{reducedTransparency
          ? "Your system’s reduced transparency setting keeps these surfaces opaque."
          : "The tab list layers over the sidebar. A minimum tint keeps text legible."}</p>
      </details>
    {/if}
  </div>

  {#if errorText}<p class="ae-error" role="alert">{errorText}</p>{/if}
  <footer class="ae-row">
    <button type="button" class="ae-link" onclick={() => { replace(defaults, true); if (saved) savedView(false); }}><RotateCcw />Reset space</button>
    <button type="button" class="ae-button" disabled={pending} onclick={() => finish(false)}>Cancel</button>
    <button type="button" class="ae-button ae-apply" disabled={pending || importing} onclick={() => finish(true)}>Apply</button>
  </footer>
</div>
