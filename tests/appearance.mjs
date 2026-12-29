import { readFileSync } from "node:fs";

export async function checkAppearance({ newPage, deliver, lastSent, sent, eq, check }) {
  const colors = ["#b9c3f1", "#f2bfc6", "#b9dfce", "#f5d1b0", "#d9c2ef", "#b6dbe6", "#edc2de", "#ced3de"];
  const open = { type: "open", mode: "appearance", token: 4, space: { id: 2, name: "Research", color: colors[0] },
    appearance: null, colors, assets: {}, presets: [] };
  const button = (page, name) => page.getByRole("button", { name, exact: true });
  const capture = async (page, section) => {
    if (!process.env.BROWSER_UI_CAPTURES) return;
    await page.evaluate(async () => {
      await document.fonts.ready;
      await Promise.all(Array.from(document.images, image => image.decode()));
    });
    const engine = process.env.BROWSER_ENGINE || "chromium";
    await page.screenshot({ path: `${process.env.BROWSER_UI_CAPTURES}/${engine}-editor-${section}.png`, animations: "disabled" });
  };
  const frame = page => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  const preview = async page => {
    await frame(page);
    return (await lastSent(page, "previewAppearance")).appearance;
  };
  const popup = async () => {
    const page = await newPage("command.html", 440, 600);
    page.setDefaultTimeout(4000);
    await deliver(page, open);
    await page.waitForFunction(() => window.__sent.some(m => m.cmd === "present"));
    return page;
  };

  await check("appearance: edit points, coalesce previews, reset and cancel independently of the command bar", async () => {
    const page = await popup();
    try {
      eq(await page.getByRole("dialog", { name: "Customize appearance" }).count(), 1);
      eq(await page.locator("#form").isVisible(), false);
      eq(await page.evaluate(() => document.activeElement.innerText), "Color");
      eq((await lastSent(page, "present")).height, 600);
      eq(await lastSent(page, "previewAppearance"), undefined);
      const field = await page.locator(".ae-field").boundingBox();
      await page.mouse.move(field.x + 24, field.y + 30);
      await page.mouse.down();
      await page.mouse.move(field.x + field.width / 2, field.y + field.height / 2);
      await page.mouse.up();
      const picked = (await preview(page)).points[0];
      eq(Math.abs(picked.x - .5) < .01 && Math.abs(picked.y - .5) < .01, true);
      await button(page, "Add gradient point").click();
      await button(page, "Add gradient point").click();
      eq(await button(page, "Add gradient point").isDisabled(), true);
      const start = await preview(page);
      eq(start.points.length, 3);
      await capture(page, "color");
      await page.locator(".ae-handle").last().press("ArrowLeft");
      const moved = await preview(page);
      eq(moved.points[2].x < start.points[2].x, true);
      await button(page, "Remove color").click();
      await page.getByRole("textbox", { name: "Hex color" }).fill("#123456");
      eq((await preview(page)).points[1].color, "#123456");
      const before = (await sent(page)).filter(m => m.cmd === "previewAppearance").length;
      await page.getByRole("slider", { name: "Grain" }).evaluate(el => {
        for (let i = 1; i <= 50; i++) {
          el.value = String(i);
          el.dispatchEvent(new Event("input", { bubbles: true }));
        }
      });
      eq((await preview(page)).grain, 50);
      eq((await sent(page)).filter(m => m.cmd === "previewAppearance").length, before + 1);
      await button(page, "Reset space").click();
      eq(await preview(page), null);
      await page.keyboard.press("Escape");
      eq(await lastSent(page, "close"), { cmd: "close", token: 4 });
      eq(await lastSent(page, "applyAppearance"), undefined);
      await deliver(page, { type: "closed" });
      await deliver(page, { type: "open", mode: "current", text: "hello" });
      eq(await page.locator("#appearance-editor").count(), 0);
      eq(await page.locator("#query").inputValue(), "hello");
    } finally { await page.close(); }
  });

  await check("appearance: scenes, palette, materials, reusable snapshots and failed apply recovery", async () => {
    const page = await popup();
    try {
      await button(page, "Background").click();
      await button(page, "Reverie").click();
      eq((await preview(page)).material, "frosted");
      await page.getByRole("slider", { name: "Zoom" }).press("ArrowRight");
      eq((await preview(page)).zoom, 101);
      await capture(page, "background");
      await page.addScriptTag({content: readFileSync(new URL("../browser-ui/node_modules/axe-core/axe.min.js", import.meta.url), "utf8")});
      const violations = await page.evaluate(async () => {
        const checks = ["button-name", "label", "label-content-name-mismatch", "aria-valid-attr-value", "aria-dialog-name"];
        return (await window.axe.run({runOnly: checks})).violations.map(v => v.id);
      });
      eq(violations, []);
      await button(page, "Use image colors").click();
      eq((await preview(page)).points.length, 2);
      await button(page, "Materials").click();
      await button(page, "Glass").click();
      await page.locator("#appearance-editor summary").click();
      await page.getByRole("slider", { name: "Sidebar" }).press("Home");
      const draft = await preview(page);
      eq(draft.material, "glass");
      eq(draft.opacity.sidebar, 0);
      eq(draft.wallpaper, "reverie");
      await capture(page, "materials");
      await button(page, "Saved themes").click();
      await page.getByRole("textbox", { name: "Theme name" }).fill("Cloud");
      await button(page, "Save theme").click();
      eq((await lastSent(page, "savePreset")).appearance, draft);
      await button(page, "Rename Cloud").click();
      await page.getByRole("textbox", { name: "Theme name" }).fill("Summer");
      await button(page, "Rename").click();
      eq((await lastSent(page, "savePreset")).name, "Summer");
      await button(page, "Reset space").click();
      await button(page, "Saved themes").click();
      await button(page, "Summer").click();
      eq(await preview(page), draft);
      await button(page, "Saved themes").click();
      await button(page, "Delete Summer").click();
      await button(page, "Delete theme").click();
      eq((await lastSent(page, "deletePreset")).id, (await lastSent(page, "savePreset")).id);
      await button(page, "Apply").click();
      eq((await lastSent(page, "applyAppearance")).appearance, draft);
      await deliver(page, { type: "appearanceError", text: "Try again.", token: 4 });
      eq(await page.getByRole("alert").innerText(), "Try again.");
      eq(await button(page, "Apply").isEnabled(), true);
      await page.setViewportSize({width: 235, height: 240});
      await page.evaluate(() => document.documentElement.style.setProperty("--interface-font-scale", "1.25"));
      await button(page, "Back to appearance").click();
      for (const name of ["Color", "Background", "Materials"]) {
        await button(page, name).click();
        eq(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), true, name);
      }
      await button(page, "Cancel").click();
    } finally { await page.close(); }
  });

  await check("appearance: validate imports and keep normalized image data out of preview and apply", async () => {
    const page = await popup();
    try {
      await button(page, "Background").click();
      const file = page.locator("#appearance-editor input[type=file]");
      await file.setInputFiles({ name: "bad.png", mimeType: "image/png", buffer: Buffer.from("invalid") });
      // setInputFiles dispatches change before the async file header read finishes.
      const alert = page.getByRole("alert");
      await alert.waitFor({ state: "visible" });
      eq(await alert.innerText(), "Choose a JPEG, PNG or WebP image.");
      eq(await lastSent(page, "importWallpaper"), undefined);
      const buffer = readFileSync(new URL("../ui/wallpapers/eden-thumb.webp", import.meta.url));
      await file.setInputFiles({ name: "my-photo.webp", mimeType: "image/webp", buffer });
      await page.waitForFunction(() => window.__sent.some(m => m.cmd === "importWallpaper"));
      eq(await alert.count(), 0);
      const imported = await lastSent(page, "importWallpaper");
      eq(imported.data.startsWith("data:image/jpeg;base64,"), true);
      eq((await preview(page)).wallpaper, imported.id);
      await button(page, "Apply").click();
      const apply = await lastSent(page, "applyAppearance");
      eq(apply.appearance.wallpaper, imported.id);
      eq(JSON.stringify(apply).includes("data:image"), false);
      await deliver(page, { type: "closed" });
      await deliver(page, { ...open, token: 5, presets: [{ name: "Photo", id: "p", appearance: apply.appearance }] });
      await button(page, "Saved themes").click();
      await button(page, "Photo").click();
      eq((await lastSent(page, "loadWallpaper")).id, imported.id);
      await button(page, "Background").click();
      await deliver(page, { type: "wallpaper", token: 4, id: imported.id, data: imported.data });
      eq(await page.locator(".ae-crop").count(), 0);
      await deliver(page, { type: "wallpaper", token: 5, id: imported.id, data: imported.data });
      eq(await page.locator(".ae-crop").count(), 1);
    } finally { await page.close(); }
  });
}

// Browser-owned webviews get one crop in window coordinates, even when
// WebView2's sidebar backing store is wider than its current visible width.
export async function checkScenery({ newPage, deliver, eq, check, baseState }) {
  const appearance = {
    points: [{ x: .2, y: .5, color: "#b9c3f1" }, { x: .9, y: .15, color: "#ffd9c3" }],
    intensity: 65, grain: 24, wallpaper: "solitude", x: 20, y: 30, zoom: 115, dim: 10, blur: 0,
    material: "glass", opacity: { sidebar: 44, toolbar: 48, tabs: 25, agent: 56 },
  };
  const model = { revision: "42", appearance, preview: true, chrome: "rgb(221,225,240)",
    page: "rgb(215,222,239)", surface: "rgb(246,246,252)" };
  await check("scenery: align window crops, preserve foregrounds and discard stale pictures", async () => {
    const sidebar = await newPage("chrome.html", 256, 668, { reducedMotion: "reduce" });
    const page = await newPage("newtab.html", 828, 624, { reducedMotion: "reduce" });
    try {
      await deliver(sidebar, baseState);
      await deliver(page, { type: "ntp", tiles: [] });
      for (const [view, role, x, y] of [[sidebar, "sidebar", 0, 4], [page, "page", 256, 40]]) {
        await view.evaluate(([role,x,y,model]) => window.__setScenery(role, [1092,672,x,y], model), [role,x,y,model]);
        await view.waitForSelector("#window-scene img", {timeout: 3000});
        eq(await view.locator("#window-scene").evaluate(el => {
          const r = el.getBoundingClientRect();
          return [r.width, r.height, r.left, r.top, getComputedStyle(el).backgroundImage.includes("radial-gradient")];
        }), [1092,672,-x,-y,true]);
        if (process.env.BROWSER_UI_CAPTURES) {
          await view.screenshot({ path: process.env.BROWSER_UI_CAPTURES + "/" + (process.env.BROWSER_ENGINE || "chromium") + "-scenery-" + role + ".png" });
        }
      }
      eq(await sidebar.locator("#sidebar").evaluate(el => getComputedStyle(el).opacity), "1");
      // Even when grain is the only edit, the native gutters need the new revision.
      const frame = revision => sidebar.waitForFunction(rev => window.__sent.some(m =>
        m.cmd === "frameScene" && m.revision === rev && atob(m.pixels).length === 128 * 80 * 4
      ), revision, {timeout: 3000});
      await frame("42");
      await sidebar.evaluate(model => window.__setScenery("sidebar", [1092,672,0,4], {
        ...model, revision: "43", appearance: { ...model.appearance, grain: 33 }
      }), model);
      await frame("43");
      eq(await page.locator("#window-scene img").evaluate(el => getComputedStyle(el).objectPosition), "20% 30%");
      eq(await page.evaluate(model => {
        window.__setScenery("page", [1092,672,256,40], { ...model,
          appearance: { ...model.appearance, wallpaper: "ccf51ecb-b976-44ed-a288-dd7ef38303bf" } }, null);
        return [document.documentElement.hasAttribute("data-picture"), !!document.querySelector("#window-scene img")];
      }, model), [false, false], "A missing photo must also restore the normal heading contrast");
      await sidebar.emulateMedia({ colorScheme: "dark" });
      await sidebar.waitForFunction(() => window.__sent.some(m => m.cmd === "displayMode" && m.dark), null, { timeout: 3000 });
      const veil = await sidebar.evaluate(model => {
        const appearance = { ...model.appearance, intensity: 100, points: [{ color: "#ffffff", x: .5, y: .5 }],
          opacity: { ...model.appearance.opacity, sidebar: 0 } };
        window.__setScenery("sidebar", [1092,672,0,4], { ...model, appearance });
        return Number(document.documentElement.style.getPropertyValue("--scene-veil"));
      }, model);
      eq((1 - veil) * 255 + veil * (15 + .35 * 240) <= 105.01, true, "Dark chrome on a white background");
      await sidebar.evaluate(model => {
        const render = (wallpaper, opacity) => window.__setScenery("sidebar", [1092,672,0,4],
          { ...model, appearance: { ...model.appearance, wallpaper, opacity: { ...model.appearance.opacity, sidebar: opacity } } });
        render("reverie", 40);
        render("", 40);
        window.firstColor = getComputedStyle(document.querySelector("#window-scene")).backgroundImage;
        render("", 100);
      }, model);
      const reduced = await sidebar.evaluate(() => matchMedia("(prefers-reduced-transparency: reduce)").matches);
      eq(await sidebar.evaluate(() => window.firstColor !== getComputedStyle(document.querySelector("#window-scene")).backgroundImage),
        !reduced, "Only translucent surfaces respond to opacity changes");
      eq(await sidebar.locator("#window-scene img").count(), 0);
      await sidebar.evaluate(() => window.__setScenery("sidebar", [1092,672,0,4], {appearance:null}));
      eq(await sidebar.locator("#window-scene").count(), 0);
      eq(await sidebar.evaluate(() => document.documentElement.hasAttribute("data-scene")), false);
    } finally { await page.close(); await sidebar.close(); }
  });
}
