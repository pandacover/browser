<script>
  import { Collapsible } from "bits-ui";

  let { ask, icons, mac } = $props();
  let handoff = $derived(ask.kind === "handoff");
  let plan = $derived(ask.kind === "plan");
  let answers = $derived(handoff ? [ask.buttons?.[0] || { answer: "once", label: "Done" }] : (ask.buttons || []));
</script>

<div class="ask" class:warn={ask.warn} class:handoff class:plan data-ask={ask.id}>
  {#if ask.item}<p class="ask-item">For {ask.item}</p>{/if}
  <div class="ask-head">
    <span class="ico">{@html plan ? icons.read : ask.warn ? icons.warn : icons.hand}</span>
    <div><h3>{ask.title}</h3>{#if !plan}<p>{ask.body}</p>{/if}</div>
  </div>
  {#if plan}
    <dl class="plan-lines">
      <dt>Questions</dt><dd>{ask.questions}</dd><dt>Sources</dt><dd>{ask.sources}</dd><dt>Output</dt><dd>{ask.output}</dd>
    </dl>
  {/if}
  {#if ask.context}<p class="context">{ask.context}</p>{/if}
  {#if ask.url}<div class="url">{ask.url}</div>{/if}
  {#if ask.items?.length}<ul class="items">{#each ask.items as item}<li>{item}</li>{/each}</ul>{/if}
  {#if plan}<p class="plan-est">{ask.estimate}</p>{/if}
  {#if ask.preview}<div class="preview">{ask.preview}</div>{/if}
  {#if ask.warning}<p class="warning">{@html icons.warn}<span>{ask.warning}</span></p>{/if}
  {#if ask.note}<p class="ask-note" role="status">{ask.note}</p>{/if}
  {#if ask.verifying}<p class="verifying"><span class="spin">{@html icons.spinner}</span>Confirm it's you with {ask.verifying}…</p>{/if}
  <div class="actions">
    {#if handoff}<button type="button" class="btn-quiet solo" data-act="showMe">Show me</button>{/if}
    {#each answers as answer, index}
      <button type="button" class={index === 0 ? "btn-primary" : "btn-quiet"}
        data-answer={answer.answer} disabled={!!ask.verifying}>{answer.label}{#if index === 0}<kbd>{mac ? "↵" : "Enter"}</kbd>{/if}</button>
    {/each}
    {#if handoff}<button type="button" class="btn-quiet" data-act="stop">Stop<kbd>Esc</kbd></button>
    {:else}<button type="button" class="btn-quiet" data-answer="no">{ask.no}<kbd>Esc</kbd></button>{/if}
  </div>
  {#if ask.more}
    <Collapsible.Root class="more">
      <Collapsible.Trigger>More</Collapsible.Trigger>
      <Collapsible.Content>
        <button type="button" class="btn-quiet danger" data-answer={ask.more.answer}>{ask.more.label}</button>
      </Collapsible.Content>
    </Collapsible.Root>
  {/if}
</div>
