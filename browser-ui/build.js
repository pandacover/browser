import { build } from "vite";
import { surfaceConfig, surfaces } from "./vite.config.js";

const watch = process.argv.includes("--watch");
for (const surface of surfaces) {
  const config = surfaceConfig(surface);
  await build({
    ...config,
    configFile: false,
    build: { ...config.build, watch: watch ? {} : null },
  });
}
