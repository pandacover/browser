// Run against the staged UI directory as well as each installed app.
import { readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import assert from "node:assert/strict";

const directory = process.argv[2] || "ui";
for (const asset of ["scenery.js", "scenery.css", "dialog.css", "appearance-editor.css"]) {
  assert.ok(statSync(join(directory, asset)).size, "Empty file " + asset);
}
for (const id of ["reverie", "afterglow", "solitude", "celestial", "eden", "drift"]) {
  for (const suffix of [".webp", "-thumb.webp"]) {
    const bytes = readFileSync(join(directory, "wallpapers", id + suffix));
    assert.equal(bytes.toString("ascii", 8, 12), "WEBP", id + suffix);
    assert.equal(bytes.readUInt32LE(4) + 8, bytes.length, "Truncated " + id + suffix);
  }
}
