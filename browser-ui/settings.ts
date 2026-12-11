import { flushSync, mount } from "svelte";
import Settings from "./Settings.svelte";

// Only the app's top-level Settings tab performs host actions.
if (window === window.top) {
  flushSync(() => mount(Settings, { target: document.body }));
}
