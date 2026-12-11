import { flushSync, mount } from "svelte";
import Toolbar from "./Toolbar.svelte";

flushSync(() => mount(Toolbar, { target: document.body }));
