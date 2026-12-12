<script>
  import { Collapsible } from "bits-ui";

  let { toggle } = $props();
  let group = $state.raw({ tabs: [], working: 0 });
  let folded = $state(false);

  export function render(next, collapsed) { group = next; folded = collapsed; }
</script>

<Collapsible.Root open={!folded} onOpenChange={toggle}>
  {#snippet child({ props })}
    <div {...props} id="agent-group" class="agent-group" class:folded hidden={!group.tabs.length}>
      <div class="section">
        <Collapsible.Trigger id="agent-toggle" class="section-label agent-toggle" tabindex="-1"
          title={"Tabs the agent opened for tasks running in the background." +
            (group.canMute === false ? " This computer can't mute them." : " They start muted.") +
            " They close 15 minutes after their task ends. Keep this tab moves one to the regular tab list."}>
          <svg viewBox="0 0 16 16"><path d="M5.25 6.75L8 9.5l2.75-2.75"/></svg><span id="agent-label">{group.working ? `Agent · ${group.working} working` : "Agent"}</span>
        </Collapsible.Trigger>
      </div>
      <Collapsible.Content forceMount>
        {#snippet child({ props: content })}
          <div {...content} id="agent-tabs" class="agent-tabs" role="tablist" aria-orientation="vertical"></div>
        {/snippet}
      </Collapsible.Content>
    </div>
  {/snippet}
</Collapsible.Root>
