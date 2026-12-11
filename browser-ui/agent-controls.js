import { flushSync, mount, unmount } from "svelte";
import AgentControl from "./AgentControl.svelte";

const controls = "#sites select, #sites input[type=checkbox], #outside-on, #tools input[type=checkbox], "
  + "#vault select, #rform select, #rform input[type=checkbox]";

export function createAgentControls(root) {
  const components = new Map();
  function sync() {
    for (const [input, component] of components) {
      if (input.isConnected) continue;
      unmount(component);
      components.delete(input);
    }
    flushSync(() => {
      for (const control of root.querySelectorAll(controls)) {
        const existing = components.get(control);
        if (existing) {
          existing.refresh();
          continue;
        }
        const kind = control.matches("select") ? "select" : control.closest("#rform") ? "checkbox" : "switch";
        const parentLabel = control.closest("label");
        const labelText = parentLabel && [...parentLabel.childNodes].filter((node) => node !== control)
          .map((node) => node.textContent).join("").trim();
        const label = control.getAttribute("aria-label") || labelText
          || control.closest(".mcp-row")?.querySelector(".site-name")?.textContent
          || control.name || "Enabled";
        const target = document.createElement("span");
        target.className = "agent-control";
        control.dataset.bitsControlSource = "";
        control.after(target);
        components.set(control, mount(AgentControl, { target, props: { control, label, kind } }));
      }
    });
  }

  root.addEventListener("change", (event) => {
    if (event.target.hasAttribute("data-bits-control-source")) sync();
  });
  return sync;
}
