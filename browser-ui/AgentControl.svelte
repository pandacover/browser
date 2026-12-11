<script>
  import { Checkbox, Select, Switch } from "bits-ui";
  import Check from "@lucide/svelte/icons/check";
  import ChevronDown from "@lucide/svelte/icons/chevron-down";

  let { control, label, kind } = $props();
  let checked = $state(false);
  let disabled = $state(false);
  let value = $state("");
  let options = $state.raw([]);
  let signature;

  export function refresh() {
    checked = !!control.checked;
    disabled = control.disabled;
    if (kind !== "select") return;
    value = String(control.selectedIndex);
    const source = Array.from(control.options, (option, index) => ({
      value: String(index), label: option.text, disabled: option.disabled, sourceValue: option.value,
    }));
    const next = JSON.stringify(source);
    if (signature !== next) {
      options = source;
      signature = next;
    }
  }

  function change(next) {
    if (kind === "select") {
      if (next === "") return;
      control.selectedIndex = Number(next);
    } else {
      control.checked = next;
    }
    refresh();
    control.dispatchEvent(new Event("change", { bubbles: true }));
  }

  refresh();
</script>

{#if kind === "select"}
  <Select.Root type="single" items={options} {value} {disabled} onValueChange={change}>
    <Select.Trigger class="agent-select" aria-label={label}>
      <Select.Value /><ChevronDown size={12} />
    </Select.Trigger>
    <Select.Portal to={control.closest(".sheet") || undefined}>
      <Select.Content class="agent-select-options" sideOffset={4} aria-label={label}>
        <Select.Viewport>
          {#each options as option (option.value)}
            <Select.Item class="agent-select-option" value={option.value} label={option.label} disabled={option.disabled}
              data-option={option.sourceValue}>
              {option.label}
              {#if value === option.value}<Check size={13} />{/if}
            </Select.Item>
          {/each}
        </Select.Viewport>
      </Select.Content>
    </Select.Portal>
  </Select.Root>
{:else if kind === "switch"}
  <Switch.Root class="agent-switch" aria-label={label} {checked} {disabled} onCheckedChange={change}>
    <Switch.Thumb />
  </Switch.Root>
{:else}
  <Checkbox.Root class="agent-checkbox" aria-label={label} {checked} {disabled} onCheckedChange={change}>
    {#if checked}<Check size={12} />{/if}
  </Checkbox.Root>
{/if}
