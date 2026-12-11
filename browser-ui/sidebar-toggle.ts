import { flushSync, mount } from "svelte";
import SidebarToggle from "./SidebarToggle.svelte";

flushSync(() => mount(SidebarToggle, { target: document.body }));
