<script>
  import { DropdownMenu, ToggleGroup } from "bits-ui";
  import { onMount } from "svelte";

  let { items, variant, select, dismiss, checkIcon, deleteIcon } = $props();
  const noFocus = (event) => event.preventDefault();

  // Sidebar menus are mounted independently from their trigger. Keep keyboard
  // focus anchored to the original control, including when a submenu replaces it.
  onMount(() => {
    if (variant !== "sidebar") return;
    const menu = document.getElementById("menu");
    const trigger = document.activeElement;
    if (trigger?.matches(":focus-visible") && !menu.querySelector(".menu-input")) {
      menu.querySelector(".menu-item:enabled, .swatch")?.focus({ preventScroll: true });
    }
    function escape(event) {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      const owner = document.querySelector("#sidebar [aria-haspopup=menu][aria-expanded=true]");
      const target = owner?.closest(".tab") || owner || trigger;
      dismiss();
      if (target?.isConnected && !menu.contains(target)) target.focus({ preventScroll: true });
    }
    window.addEventListener("keydown", escape, true);
    return () => window.removeEventListener("keydown", escape, true);
  });

  function onSelect(event, item) {
    event.preventDefault();
    select(item);
  }
</script>

{#snippet sidebarBody(item)}
  {#if item.color}
    <span class="menu-dot"><i style:--color={item.color}></i></span>
  {:else if item.icon}
    {@html item.icon}
  {:else if item.icon !== false}
    <span class="menu-icon-space"></span>
  {/if}
  <span class="menu-label">{item.label}</span>
  {#if item.hint}<span class="menu-hint">{item.hint}</span>{/if}
{/snippet}

{#snippet agentBody(item)}
  <span class="tick">{@html (item.sub ? item.icon : item.on ? checkIcon : item.icon) || ""}</span>{#if item.sub}<span class="l"><span class="t">{item.label}</span><small>{item.sub}</small></span>{:else}<span class="l">{item.label}</span>{/if}{#if item.keys}<kbd>{item.keys}</kbd>{/if}
{/snippet}

{#snippet action(item)}
  {@const radio = variant === "sidebar" ? item.checked != null : item.radio}
  {@const checked = variant === "sidebar" ? !!item.checked : !!item.on}
  {@const classes = variant === "sidebar"
    ? "menu-item" + (item.danger ? " danger" : "") + (checked ? " checked" : "")
    : "mi " + (item.cls || "") + (item.sub ? " two" : "") + (item.sub && checked ? " on" : "")}
  {#snippet button(props)}
    <button {...props} type="button" class={classes} disabled={item.disabled}
      aria-label={item.accessibleLabel} aria-current={item.sub && checked ? "true" : undefined}
      onkeydown={(event) => {
        if (item.del && event.key === "Delete") {
          event.preventDefault();
          event.stopPropagation();
          select({ run: item.del });
        } else props.onkeydown?.(event);
      }}
      onpointerup={(event) => { if (event.button === 0) props.onpointerup?.(event); }}
      onclick={(event) => { event.stopPropagation(); props.onclick?.(event); }}>{#if variant === "sidebar"}{@render sidebarBody(item)}{:else}{@render agentBody(item)}{/if}</button>
  {/snippet}
  {#if radio}
    <DropdownMenu.RadioGroup value={checked ? "selected" : ""}>
      <DropdownMenu.RadioItem value="selected" textValue={item.label} disabled={!!item.disabled} onSelect={(event) => onSelect(event, item)}>
        {#snippet child({ props })}{@render button(props)}{/snippet}
      </DropdownMenu.RadioItem>
    </DropdownMenu.RadioGroup>
  {:else}
    <DropdownMenu.Item textValue={item.label} disabled={!!item.disabled} onSelect={(event) => onSelect(event, item)}>
      {#snippet child({ props })}{@render button(props)}{/snippet}
    </DropdownMenu.Item>
  {/if}
{/snippet}

<DropdownMenu.Root open onOpenChange={(open) => { if (!open) dismiss(); }}>
  <DropdownMenu.ContentStatic aria-label={variant === "sidebar" ? "Sidebar actions" : "Agent actions"}
    loop preventScroll={false} onInteractOutside={noFocus} onOpenAutoFocus={noFocus} onCloseAutoFocus={noFocus}>
    {#each items as item}
      {#if item === "-"}
        <DropdownMenu.Separator class={variant === "sidebar" ? "menu-sep" : "ms"} />
      {:else if item.heading}
        <div class={variant === "sidebar" ? "menu-heading" : "mlabel"}>{item.heading}</div>
      {:else if item.field}
        {@render field(item.field)}
      {:else if item.swatches}
        <ToggleGroup.Root class="menu-swatches" type="single" value={item.selected || ""}
          aria-label="Colour" onValueChange={(color) => { if (color) select({ run: () => item.pick(color) }); }}>
          {#each item.swatches as color (color)}
            <ToggleGroup.Item value={color} class={"swatch" + (color === item.selected ? " selected" : "")}
              style={"--color:" + color}>
              {#snippet child({ props })}
                <button {...props} type="button" aria-label={"Colour " + color}></button>
              {/snippet}
            </ToggleGroup.Item>
          {/each}
        </ToggleGroup.Root>
      {:else if item.removeSpace}
        <div class="space-choice">
          {@render action(item)}
          <DropdownMenu.Item disabled={item.onlySpace} textValue={"Delete " + item.label}
            onSelect={(event) => onSelect(event, { run: item.removeSpace })}>
            {#snippet child({ props })}
              <button {...props} type="button" class="space-delete icon-button" disabled={item.onlySpace}
                aria-label={"Delete " + item.label} title={item.onlySpace ? "Keep at least one space" : "Delete " + item.label}>
                {@html item.trashIcon}
              </button>
            {/snippet}
          </DropdownMenu.Item>
        </div>
      {:else if item.stop || item.del}
        <div class="mi-row">
          {@render action(item)}
          {#if item.stop}
            <button type="button" class="mi-stop" title="Stop" aria-label={"Stop " + item.label}
              onclick={(event) => { event.stopPropagation(); item.stop(); }}><span class="sq"></span></button>
          {/if}
          {#if item.del}
            <button type="button" class="mi-del" data-del={item.delId} title="Delete" aria-label={"Delete " + item.label}
              disabled={item.disabled} onclick={(event) => { event.stopPropagation(); select({ run: item.del }); }}>
              {@html deleteIcon}
            </button>
          {/if}
        </div>
      {:else}
        {@render action(item)}
      {/if}
    {/each}
  </DropdownMenu.ContentStatic>
</DropdownMenu.Root>

{#snippet field(field)}
  <div class="menu-field">
    <input class="menu-input" value={field.value || ""} placeholder={field.placeholder || ""}
      aria-label={field.placeholder || "Name"} maxlength="40" spellcheck="false"
      oninput={(event) => { event.currentTarget.nextElementSibling.textContent = ""; }}
      onkeydown={(event) => {
        if (event.key === "Escape") return;
        event.stopPropagation();
        if (event.key !== "Enter" || event.isComposing) return;
        event.preventDefault();
        const problem = field.submit(event.currentTarget.value);
        if (problem) event.currentTarget.nextElementSibling.textContent = problem;
        else dismiss();
      }}>
    <div class="menu-error" role="status"></div>
  </div>
{/snippet}
