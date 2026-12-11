<script>
  import { RadioGroup } from "bits-ui";
  import { flushSync } from "svelte";

  let value = $state("changes");
  const choices = {
    changes: "Only when something's new",
    every: "Every run",
  };

  export function update(next) { flushSync(() => { value = next; }); }
  export function selected() { return value; }
</script>

<fieldset class="rreport">
  <legend id="report-label">Report</legend>
  <RadioGroup.Root bind:value aria-labelledby="report-label">
    {#each Object.entries(choices) as [item, label] (item)}
      <RadioGroup.Item value={item} class="radio" aria-label={label} data-report={item}>
        <span class="report-dot" aria-hidden="true"></span>{label}
      </RadioGroup.Item>
    {/each}
  </RadioGroup.Root>
</fieldset>
