import { flushSync, mount } from "svelte";
import Sidebar from "./Sidebar.svelte";

flushSync(() => mount(Sidebar, { target: document.body }));
