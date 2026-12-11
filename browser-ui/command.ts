import { flushSync, mount } from "svelte";
import CommandBar from "./CommandBar.svelte";

flushSync(() => mount(CommandBar, { target: document.body }));
