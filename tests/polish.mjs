// Browser-owned surfaces share the fixtures in ui.mjs. Set BROWSER_UI_CAPTURES
// for reproducible review images without committing engine-specific pixels.
import { mkdir } from "node:fs/promises";
import { join } from "node:path";

export async function checkPolish({ check, eq, newPage, deliver, baseState, toolbarState, agentState, lastSent, answerItems }) {
  async function capture(page, name) {
    if (!process.env.BROWSER_UI_CAPTURES) return;
    const folder = join(process.env.BROWSER_UI_CAPTURES, process.env.BROWSER_ENGINE || "chromium");
    await mkdir(folder, { recursive: true });
    await page.screenshot({ path: join(folder, name + ".png"), animations: "disabled" });
  }
  const fits = (page, selector) => page.locator(selector).evaluate((el) => {
    const r = el.getBoundingClientRect();
    return r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight && el.scrollWidth <= el.clientWidth;
  });
  const scale = page => page.evaluate(() => document.documentElement.style.setProperty("--interface-font-scale", "1.25"));

  await check("sidebar: inspect tabs with arrows, open their menu and return focus with Escape", async () => {
    const page = await newPage("chrome.html", 256, 600, { reducedMotion: "reduce" });
    try {
      await deliver(page, baseState);
      const active = page.locator("#tab-list .tab.active");
      eq(await active.getAttribute("tabindex"), "0");
      await active.focus();
      await page.keyboard.press("ArrowDown");
      eq(await page.locator(".tab:focus").getAttribute("data-id"), "4");
      eq(await lastSent(page, "activate"), undefined);
      await page.keyboard.press("Enter");
      eq(await lastSent(page, "activate"), { cmd: "activate", id: 4 });
      await page.keyboard.press("Shift+F10");
      eq(await page.locator("#menu").isVisible(), true);
      eq(await page.locator("#menu .menu-item:focus").count(), 1);
      await page.keyboard.press("ArrowDown");
      await page.keyboard.press("Escape");
      eq(await page.locator("#menu").isVisible(), false);
      eq(await page.locator(".tab:focus").getAttribute("data-id"), "4");
      await capture(page, "sidebar");
      await page.setViewportSize({ width: 200, height: 320 });
      await scale(page);
      await page.click("#space-selector");
      eq(await fits(page, "#menu"), true);
      await capture(page, "space-menu-compact");
    } finally { await page.close(); }
  });

  await check("toolbar: keyboard copy reports success, failure and clears on navigation", async () => {
    const page = await newPage("toolbar.html", 850, 40, { colorScheme: "dark", reducedMotion: "reduce" });
    try {
      await page.evaluate(() => Object.defineProperty(navigator, "clipboard", {
        value: { async writeText(text) { if (window.__copied) throw new Error("Denied"); window.__copied = text; } },
      }));
      await deliver(page, toolbarState);
      await page.focus("#address");
      await page.keyboard.press("Tab");
      // macOS WebKit can skip buttons with keyboard navigation disabled.
      // Option+Tab includes them. Still require real traversal from the address.
      if (process.platform === "darwin" && process.env.BROWSER_ENGINE === "webkit"
          && await page.evaluate(() => document.activeElement === document.body)) {
        await page.focus("#address");
        await page.keyboard.press("Alt+Tab");
      }
      eq(await page.evaluate(() => document.activeElement.id), "copy-link");
      await page.locator(".control-hint").waitFor({ state: "visible", timeout: 3000 });
      eq(await page.textContent(".control-hint"), "Copy link");
      eq(await fits(page, ".control-hint"), true);
      await page.keyboard.press("Enter");
      eq(await page.locator(".control-hint").isVisible(), false);
      eq(await page.evaluate(() => window.__copied), toolbarState.tab.url);
      eq(await page.textContent("#copy-status"), "Copied");
      await capture(page, "toolbar-copy");
      await page.keyboard.press("Enter");
      eq(await page.textContent("#copy-status"), "Copy failed");
      await deliver(page, { ...toolbarState, tab: { url: "https://next.example/" } });
      eq(await page.textContent("#copy-status"), "");
    } finally { await page.close(); }
  });

  await check("New Tab: large text, long tiles and suggestions stay inside short split panes", async () => {
    const page = await newPage("newtab.html", 200, 245, { reducedMotion: "reduce" });
    try {
      await scale(page);
      await deliver(page, { type: "ntp", tiles: Array.from({ length: 6 }, (_, i) => ({
        title: "A very long name for a favorite site", url: "https://example.test/" + i,
      })) });
      eq(await fits(page, "main"), true);
      eq(await fits(page, "#ask-box"), true);
      await page.keyboard.type("@");
      await answerItems(page);
      eq(await fits(page, ".cmenu"), true);
      await capture(page, "new-tab-compact");
      await page.keyboard.press("Escape");
      await page.setViewportSize({ width: 1000, height: 700 });
      await capture(page, "new-tab");
    } finally { await page.close(); }
  });

  await check("agent: long approval descriptions and actions wrap in compact panels", async () => {
    const page = await newPage("agent.html", 240, 640, { reducedMotion: "reduce", colorScheme: "dark" });
    try {
      await scale(page);
      const ask = { id: 5, title: "Open this address?", body: "A".repeat(80),
        url: "https://example.test/" + "a".repeat(120), warn: true, warning: "Review the destination first.",
        buttons: [{ answer: "once", label: "Open the selected address" }], no: "Cancel" };
      await deliver(page, agentState({ phase: "acting", ask }));
      eq(await page.locator(".ask").isVisible(), true);
      eq(await page.locator(".ask").evaluate(el => el.scrollWidth <= el.clientWidth), true);
      await page.locator(".ask .actions").scrollIntoViewIfNeeded();
      eq(await fits(page, ".ask .actions"), true);
      await capture(page, "agent-approval-compact");
    } finally { await page.close(); }
  });
}
