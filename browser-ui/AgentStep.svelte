<script>
  import { Collapsible } from "bits-ui";
  let { row, workersOpen, icons, toggleWorkers } = $props();
  let icon = $derived({ run: icons.spinner, done: icons.check, fail: icons.warn, unknown: icons.warn,
    declined: icons.x, skipped: icons.skip }[row.state] || icons.check);
</script>

<div class={"step " + (row.state || "")}>
  <span class="node">{@html icon}</span>
  <div class="what">
    <span>{row.text}</span>
    {#if row.detail}<small>{row.detail}</small>{/if}
    {#if row.fanout?.items}
      <Collapsible.Root class="fanout" open={workersOpen} onOpenChange={toggleWorkers}>
        <Collapsible.Trigger class="fan-toggle" data-fan-toggle={row.id}>{workersOpen ? "Hide workers" : "Show workers"}</Collapsible.Trigger>
        <Collapsible.Content>
          {#if workersOpen}
            <ul class="fan-list">
              {#each row.fanout.items as worker}
                <li class="fan-item" data-state={worker.state}>
                  <button type="button" class="fan-open" data-fan-open={worker.task ?? ""} disabled={worker.task == null}>
                    <span class="fan-dot"></span><span class="fan-title">{worker.title}</span><span class="fan-sum">{worker.summary}</span>
                  </button>
                  {#if worker.task != null && (worker.state === "run" || worker.state === "needs")}
                    <button type="button" class="fan-stop" data-fan-stop={worker.task} title="Stop this one" aria-label={"Stop " + worker.title}>
                      <span class="sq"></span>
                    </button>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
        </Collapsible.Content>
      </Collapsible.Root>
    {/if}
  </div>
  {#if row.undo}<button type="button" class="undo" data-undo={row.id}>Undo</button>{/if}
</div>
