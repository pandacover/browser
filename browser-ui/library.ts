import { flushSync, mount } from "svelte";
import Library from "./Library.svelte";

flushSync(() => mount(Library, { target: document.body }));
