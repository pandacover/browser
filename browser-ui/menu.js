import { flushSync, mount, unmount } from "svelte";
import BrowserMenu from "./BrowserMenu.svelte";

export function createMenu(target, variant, icons = {}) {
  let component;
  let close = null;
  function clear() {
    close = null;
    if (component) {
      unmount(component);
      component = undefined;
    }
  }
  return {
    show(items, dismiss) {
      clear();
      const dismissCurrent = () => { if (close === dismissCurrent) dismiss(); };
      close = dismissCurrent;
      component = mount(BrowserMenu, {
        target,
        props: {
          items,
          variant,
          ...icons,
          dismiss: dismissCurrent,
          select(item) {
            if (close !== dismissCurrent) return;
            dismissCurrent();
            item.run();
          },
        },
      });
      flushSync();
    },
    clear,
  };
}
