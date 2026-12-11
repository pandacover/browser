import { mount } from "svelte";
import ComposerContents from "./ComposerContents.svelte";

export function attachComposer(input, options) {
  return Composer.attach(input, {
    ...options,
    createView(menu, backdrop) {
      const suggestions = mount(ComposerContents, { target: menu, props: { menuTarget: true } });
      const chips = mount(ComposerContents, { target: backdrop });
      return { renderMenu: suggestions.renderMenu, renderChips: chips.renderChips };
    },
  });
}
