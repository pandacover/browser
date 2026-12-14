<script lang="ts">
  import { onMount } from "svelte";

  // Native titles already provide pointer hints. Give keyboard users the same
  // information inside the webview without changing focus or measured layout.
  let element: HTMLSpanElement;
  onMount(() => {
    // Focus can leave while Svelte is tearing down a focused subtree.
    // Keep DOM writes local so they cannot invalidate the component binding.
    const hint = element;
    let timer: number;
    const listeners = new AbortController();
    const options = { signal: listeners.signal, capture: true };
    function hide() {
      clearTimeout(timer);
      hint.hidden = true;
    }
    function focus(event: FocusEvent) {
      hide();
      const owner = event.target;
      if (!(owner instanceof HTMLElement) || !owner.matches("button[title]:focus-visible, .tab[title]:focus-visible")) return;
      timer = window.setTimeout(() => {
        if (!owner.title || owner !== document.activeElement || owner.matches('[aria-expanded=true]') || !owner.getClientRects().length) return;
        const r = owner.getBoundingClientRect();
        hint.textContent = owner.title;
        hint.hidden = false;
        const { width, height } = hint.getBoundingClientRect();
        let x = (r.left + r.right - width) / 2;
        let y = r.bottom + 6;
        if (y + height > innerHeight - 4) {
          y = r.top - 6 - height;
          if (y < 4) {
            // Toolbars get only 40 px. Move to the side or leave the button clear.
            x = r.right + width + 10 <= innerWidth ? r.right + 6 : r.left - width - 6;
            if (x < 4) return hide();
            y = (innerHeight - height) / 2;
          }
        }
        hint.style.left = Math.max(4, Math.min(x, innerWidth - width - 4)) + "px";
        hint.style.top = y + "px";
      }, 400);
    }
    document.addEventListener("focusin", focus, options);
    for (const type of ["focusout", "scroll", "keydown", "pointerdown", "pointermove"]) {
      document.addEventListener(type, hide, options);
    }
    window.addEventListener("resize", hide, options);
    window.addEventListener("blur", hide, options);
    return () => { clearTimeout(timer); listeners.abort(); };
  });
</script>

<span bind:this={element} class="control-hint" aria-hidden="true" hidden></span>
