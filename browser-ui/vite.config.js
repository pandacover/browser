import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vite";

export const surfaces = ["settings", "library", "newtab", "sidebar-toggle", "toolbar", "command", "chrome", "agent"];

export function surfaceConfig(surface) {
  return defineConfig({
    plugins: [svelte()],
    publicDir: false,
    build: {
      outDir: "../ui",
      emptyOutDir: false,
      target: ["chrome105", "safari16.4"],
      // The macOS custom UI scheme serves classic scripts. Bundle each entry so it can load independently.
      lib: {
        entry: surface + ".ts",
        name: "BrowserUI",
        formats: ["iife"],
        fileName: () => surface + ".bundle.js",
        cssFileName: surface + ".bundle",
      },
    },
  });
}

export default surfaceConfig("settings");
