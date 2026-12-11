import { flushSync, mount } from "svelte";
import NewTab from "./NewTab.svelte";

flushSync(() => mount(NewTab, { target: document.body }));
