import { flushSync, mount } from "svelte";
import Agent from "./Agent.svelte";

flushSync(() => mount(Agent, { target: document.body }));
