// Checks the sidebar, card toolbar and command bar pages in a headless Chromium (no window), with a fake
// host: `chrome.webview` is replaced by a stub that records what the page sends and lets the
// test deliver the host's messages. Covers rendering, menus, dragging and the command bar's
// query protocol; the Rust side is covered by `cargo test` and the live browser by e2e.mjs.
//
//   node tests/ui.mjs
//
// Needs playwright-core and its headless shell (`npx playwright install chromium-headless-shell`).
// Set PLAYWRIGHT_CORE to the module folder and CHROME_PATH to the executable if they aren't found.

import { createRequire } from "node:module";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
const require = createRequire(import.meta.url);

function loadPlaywright() {
  const npm = join(process.env.APPDATA || "", "npm", "node_modules");
  const candidates = [process.env.PLAYWRIGHT_CORE, "playwright-core", join(npm, "playwright-core"),
    join(npm, "playwright", "node_modules", "playwright-core"), join(npm, "@playwright", "mcp", "node_modules", "playwright-core")];
  for (const c of candidates.filter(Boolean)) {
    try {
      return require(c);
    } catch {}
  }
  throw new Error("playwright-core not found; set PLAYWRIGHT_CORE");
}

/** The newest headless shell Playwright has downloaded. */
function headlessShell() {
  if (process.env.CHROME_PATH) return process.env.CHROME_PATH;
  const root = join(process.env.LOCALAPPDATA || "", "ms-playwright");
  const dirs = existsSync(root) ? readdirSync(root).filter((d) => d.startsWith("chromium_headless_shell-")) : [];
  dirs.sort((a, b) => Number(b.split("-")[1]) - Number(a.split("-")[1]));
  for (const d of dirs) {
    const exe = join(root, d, "chrome-headless-shell-win64", "chrome-headless-shell.exe");
    if (existsSync(exe)) return exe;
  }
  return undefined; // let Playwright look for its own
}

// BROWSER_ENGINE=webkit runs the same checks in WebKit, the engine the macOS build uses
// (`npx playwright install webkit` first).
const { chromium, webkit } = loadPlaywright();
const WEBKIT = process.env.BROWSER_ENGINE === "webkit";
const UI = new URL("../ui/", import.meta.url).href;
let passed = 0, failed = 0;
const check = async (name, fn) => {
  try { await fn(); passed++; console.log("ok  ", name); }
  catch (e) { failed++; console.log("FAIL", name, "-", e.message); }
};
const eq = (a, b, what = "") => {
  if (JSON.stringify(a) !== JSON.stringify(b)) throw new Error(`${what} expected ${JSON.stringify(b)}, got ${JSON.stringify(a)}`);
};

const fakeHost = () => {
  window.__sent = [];
  const listeners = [];
  window.chrome = { webview: {
    postMessage: (m) => window.__sent.push(JSON.parse(m)),
    addEventListener: (_, fn) => listeners.push(fn),
  } };
  window.__deliver = (data) => listeners.forEach((fn) => fn({ data }));
};

const browser = WEBKIT
  ? await webkit.launch({ headless: true })
  : await chromium.launch({ headless: true, executablePath: headlessShell() });
console.log(`engine: ${WEBKIT ? "webkit" : "chromium"} ${browser.version()}`);
const errors = [];
const newPage = async (file, width, height) => {
  const page = await browser.newPage({ viewport: { width, height } });
  page.on("pageerror", (e) => errors.push(`${file}: ${e.message}`));
  await page.addInitScript(fakeHost);
  await page.goto(UI + file);
  return page;
};
const sent = (page) => page.evaluate(() => window.__sent);
const deliver = (page, data) => page.evaluate((d) => window.__deliver(d), data);
const lastSent = async (page, cmd) => (await sent(page)).filter((m) => m.cmd === cmd).pop();

// ------------------------------------------------------------------ command bar
const bar = await newPage("command.html", 680, 520);
const kinds = () => bar.evaluate(() => items.map((i) => i.kind));
const type = (text) => bar.evaluate((t) => { query.value = t; query.dispatchEvent(new Event("input")); }, text);
const tabs = [
  { id: 1, title: "Example Domain", url: "https://example.com/", favicon: "" },
  { id: 2, title: "Example Org", url: "https://example.org/", favicon: "" },
  { id: 3, title: "Work mail", url: "https://mail.example/", favicon: "", space: "Work" },
];

await check("bar says ready", async () => eq((await sent(bar))[0].cmd, "ready"));

await check("Ctrl+L on the current page lists nothing but the address", async () => {
  await deliver(bar, { type: "open", mode: "current", text: "https://example.com/", active: 1, tabs, suggestions: [] });
  eq(await kinds(), ["go"]);
  eq((await sent(bar)).filter((m) => m.cmd === "query").length, 0, "no query on open");
  await bar.waitForFunction(() => window.__sent.some((m) => m.cmd === "present"));
});

await check("typing lists the go item and matching tabs, and asks the host (e2e expects go,tab)", async () => {
  await type("example.org");
  eq(await kinds(), ["go", "tab"]);
  const q = await lastSent(bar, "query");
  eq(q.text, "example.org");
});

await check("host suggestions are added; ones already open as tabs are dropped", async () => {
  const q = await lastSent(bar, "query");
  await deliver(bar, { type: "suggestions", seq: q.seq, items: [
    { kind: "history", url: "https://example.org/", title: "Example Org", favicon: "", at: Date.now() / 1000 },
    { kind: "bookmark", url: "https://example.org/docs", title: "Org docs", favicon: "", at: 0 },
    { kind: "history", url: "https://other.example/", title: "Unrelated", favicon: "", at: 0 },
  ] });
  eq(await kinds(), ["go", "tab", "bookmark"]);
});

await check("an answer to an older query is ignored", async () => {
  const q = await lastSent(bar, "query");
  await deliver(bar, { type: "suggestions", seq: q.seq - 1, items: [] });
  eq(await kinds(), ["go", "tab", "bookmark"]);
});

await check("stale suggestions are filtered by the new text right away", async () => {
  await type("example.org docs");
  eq(await kinds(), ["go", "bookmark"]);
});

await check("picking a history/bookmark row navigates (submit)", async () => {
  await bar.evaluate(() => { query.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown" })); document.querySelector("#form").requestSubmit(); });
  const s = await lastSent(bar, "submit");
  eq([s.url, s.newTab], ["https://example.org/docs", false]);
  await deliver(bar, { type: "closed" });
});

await check("tabs in other spaces show the space name", async () => {
  await deliver(bar, { type: "open", mode: "newTab", text: "", active: 1, tabs, suggestions: [] });
  const detail = await bar.evaluate(() => items.find((i) => i.id === 3).detail);
  eq(detail, "mail.example · Work");
  await deliver(bar, { type: "closed" });
});

await check("archive mode lists archived tabs, filters, and restores", async () => {
  const now = Date.now() / 1000;
  await deliver(bar, { type: "open", mode: "archive", text: "", active: 1, tabs, suggestions: [
    { kind: "archived", url: "https://a.example/", title: "Alpha", favicon: "", at: now - 7200 },
    { kind: "archived", url: "https://b.example/", title: "Beta", favicon: "", at: now - 60 },
  ] });
  eq(await kinds(), ["archived", "archived"]);
  eq(await bar.evaluate(() => query.placeholder), "Search archived tabs");
  eq(await bar.evaluate(() => items[0].hint), "Archived 2 h ago");
  await type("beta");
  eq(await kinds(), ["archived"]);
  eq((await lastSent(bar, "query")).text, "beta");
  await bar.evaluate(() => document.querySelector("#form").requestSubmit());
  eq((await lastSent(bar, "restore")).url, "https://b.example/");
  await deliver(bar, { type: "closed" });
});

await check("an empty archive says so", async () => {
  await deliver(bar, { type: "open", mode: "archive", text: "", active: 1, tabs, suggestions: [] });
  eq(await bar.evaluate(() => document.querySelectorAll("#results .empty").length), 1);
  await deliver(bar, { type: "closed" });
});

// ------------------------------------------------------------------ sidebar
const ui = await newPage("chrome.html", 252, 700);
const tab = (id, extra = {}) => ({ id, title: `Tab ${id}`, url: `https://t${id}.example/`, favicon: "", loading: false,
  canBack: false, canForward: false, suspended: false, crashed: false, audible: false, muted: false, newTab: false,
  pinned: false, unloaded: false, awayFromPin: false, split: null, ...extra });
const baseState = {
  type: "state", active: 3, space: 1, bookmarked: true, splitShown: true,
  spaces: [{ id: 1, name: "Home", color: "#5b6cf0" }, { id: 2, name: "Work", color: "#e5484d" }],
  tabs: [tab(1, { pinned: true, unloaded: true }), tab(2, { pinned: true, awayFromPin: true }),
         tab(3, { split: "left" }), tab(4, { split: "right" }), tab(5)],
  sidebar: "docked", maximized: false, commandBar: false, fullscreen: false,
};
const order = () => ui.evaluate(() => [...document.querySelector("#tabs").children].map((e) => e.dataset.id || e.id));

await check("sidebar says ready", async () => eq((await sent(ui))[0].cmd, "ready"));

await check("pinned tabs sit above the today line, today tabs below", async () => {
  await deliver(ui, baseState);
  eq(await order(), ["1", "2", "today", "3", "4", "5"]);
});

await check("tab classes: unloaded, away from pin, split partner, active", async () => {
  const cls = (id) => ui.evaluate((id) => [...document.querySelector(`.tab[data-id="${id}"]`).classList], id);
  const c1 = await cls(1), c2 = await cls(2), c3 = await cls(3), c4 = await cls(4);
  if (!c1.includes("unloaded") || !c1.includes("pinned")) throw new Error("tab 1: " + c1);
  if (!c2.includes("away")) throw new Error("tab 2: " + c2);
  if (!c3.includes("active") || !c3.includes("in-split")) throw new Error("tab 3: " + c3);
  if (!c4.includes("split-partner") || c4.includes("active")) throw new Error("tab 4: " + c4);
});

await check("space name, color and switcher", async () => {
  eq(await ui.evaluate(() => document.querySelector("#space-name").textContent), "Home");
  eq(await ui.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--space").trim()), "#5b6cf0");
  eq(await ui.evaluate(() => [...document.querySelectorAll(".space-button")].map((b) => b.classList.contains("current"))), [true, false]);
  await ui.click(".space-button:nth-child(2)");
  eq((await lastSent(ui, "switchSpace")).space, 2);
});

await check("switching spaces neither rebuilds the dots nor fades the list in", async () => {
  await ui.evaluate(() => document.querySelectorAll(".space-button").forEach((b) => (b.__kept = true)));
  // Another space: all of its tabs are new to the list.
  await deliver(ui, { ...baseState, space: 2, active: 7, splitShown: false, tabs: [tab(6, { pinned: true }), tab(7)] });
  eq(await ui.evaluate(() => [...document.querySelectorAll(".space-button")].map((b) => [!!b.__kept, b.classList.contains("current")])),
    [[true, false], [true, true]], "dots kept, current moved");
  eq(await ui.evaluate(() => document.querySelectorAll(".tab.entering").length), 0, "tabs fading in");
  // A tab opened within the same space still animates in.
  await deliver(ui, { ...baseState, space: 2, active: 8, splitShown: false, tabs: [tab(6, { pinned: true }), tab(8), tab(7)] });
  eq(await ui.evaluate(() => [...document.querySelectorAll(".tab.entering")].map((e) => e.dataset.id)), ["8"]);
  await deliver(ui, baseState);
});

await check("the sidebar no longer has the page, sidebar or window buttons (they're in the card toolbars)", async () => {
  eq(await ui.evaluate(() => ["#back", "#forward", "#reload", "#address", "#copy-link", "#bookmark", "#toggle-sidebar",
    "#window-controls", "#win-close", "#space-header"].filter((s) => document.querySelector(s))), []);
});

await check("the space selector sits centered in the title row and switches spaces", async () => {
  const [sel, top] = await ui.evaluate(() => ["#space-selector", "#topbar"].map((s) => {
    const r = document.querySelector(s).getBoundingClientRect();
    return { left: r.left, right: r.right, top: r.top, bottom: r.bottom };
  }));
  const middle = (sel.left + sel.right) / 2;
  if (Math.abs(middle - 126) > 1) throw new Error(`not centered in the 252 px sidebar: ${middle}`);
  if (sel.top < top.top || sel.bottom > top.bottom) throw new Error("outside the title row");
  // Lined up with the card toolbar's 30 px row (the card starts 4 px below the sidebar's top).
  await deliver(ui, { ...baseState, cardLeft: 8, cardTop: 4 });
  eq(await ui.evaluate(() => { const r = document.querySelector("#space-selector").getBoundingClientRect(); return [r.top, r.height]; }), [4, 30]);
  await ui.click("#space-selector");
  const items = await ui.evaluate(() => [...document.querySelectorAll("#menu .menu-item")].map((b) => [b.querySelector(".menu-label").textContent, b.getAttribute("aria-checked")]));
  eq(items, [["Home", "true"], ["Work", "false"], ["Rename space", null], ["New space", null]]);
  eq(await ui.evaluate(() => document.querySelector("#space-selector").getAttribute("aria-expanded")), "true");
  const menu = await ui.evaluate(() => { const r = document.querySelector("#menu").getBoundingClientRect(); return [r.left, r.right, r.top]; });
  if (menu[0] < 0 || menu[1] > 252 || menu[2] < sel.bottom) throw new Error("menu misplaced: " + menu);
  await ui.evaluate(() => [...document.querySelectorAll("#menu .menu-item")].find((b) => b.textContent.startsWith("Work")).click());
  eq((await lastSent(ui, "switchSpace")).space, 2);
  // Clicking the selector again closes its own menu.
  await ui.click("#space-selector");
  await ui.click("#space-selector");
  eq(await ui.evaluate(() => document.querySelector("#menu").hidden), true, "second click closes");
  // Rename from the menu edits the name in place.
  await ui.click("#space-selector");
  await ui.evaluate(() => [...document.querySelectorAll("#menu .menu-item")].find((b) => b.textContent === "Rename space").click());
  eq(await ui.evaluate(() => [document.querySelector("#space-selector").hidden, document.activeElement.id]), [true, "space-rename"]);
  await ui.keyboard.press("Escape");
  eq(await ui.evaluate(() => document.querySelector("#space-selector").hidden), false);
});

await check("the slid-out sidebar shows the card toolbar's sidebar button in the same spot", async () => {
  await deliver(ui, { ...baseState, cardLeft: 8, cardTop: 4 });
  eq(await ui.evaluate(() => getComputedStyle(document.querySelector("#peek-toggle")).display), "none", "docked");
  await deliver(ui, { ...baseState, sidebar: "peek", cardLeft: 8, cardTop: 4 });
  // The toolbar's button is 4 px in and 3 px down from the card's corner (see the toolbar check).
  eq(await ui.evaluate(() => { const r = document.querySelector("#peek-toggle").getBoundingClientRect(); return [r.left, r.top, r.width, r.height]; }), [12, 7, 28, 24]);
  await ui.evaluate(() => (window.__sent.length = 0));
  await ui.click("#peek-toggle");
  eq((await sent(ui)).map((m) => m.cmd), ["toggleSidebar"]);
  await deliver(ui, baseState);
});

await check("hovering a tab shows pin, unsplit (in split view) and close", async () => {
  await deliver(ui, baseState);
  const shown = (id) => ui.evaluate((id) => [".tab-unsplit", ".tab-pin", ".tab-close", ".tab-split"]
    .filter((s) => getComputedStyle(document.querySelector(`.tab[data-id="${id}"] ${s}`)).display !== "none"), id);
  eq(await shown(3), [".tab-split"], "not hovered: only the split mark");
  await ui.hover('.tab[data-id="3"] .tab-title');
  eq(await shown(3), [".tab-unsplit", ".tab-pin", ".tab-close"]);
  await ui.evaluate(() => (window.__sent.length = 0));
  await ui.click('.tab[data-id="3"] .tab-pin');
  await ui.click('.tab[data-id="3"] .tab-unsplit');
  eq(await sent(ui), [{ cmd: "pin", id: 3 }, { cmd: "separate" }], "no activate either");
  await ui.hover('.tab[data-id="2"] .tab-title');
  eq(await shown(2), [".tab-pin", ".tab-close"]);
  eq(await ui.evaluate(() => document.querySelector('.tab[data-id="2"] .tab-pin').title), "Unpin tab");
  await ui.click('.tab[data-id="2"] .tab-pin');
  eq((await sent(ui)).pop(), { cmd: "unpin", id: 2 });
  // A new tab can't be pinned.
  await deliver(ui, { ...baseState, tabs: [...baseState.tabs, tab(9, { newTab: true, url: "" })] });
  await ui.hover('.tab[data-id="9"] .tab-title');
  eq(await shown(9), [".tab-close"]);
  await deliver(ui, baseState);
  await ui.mouse.move(0, 0);
});

await check("tab menu: pin a today tab, move it to another space, split with it", async () => {
  await ui.click('.tab[data-id="5"]', { button: "right" });
  const labels = await ui.evaluate(() => [...document.querySelectorAll("#menu .menu-item")].map((b) => b.textContent));
  for (const l of ["Pin", "Open in split view", "Move to Work", "Copy link", "Close tab"]) {
    if (!labels.includes(l)) throw new Error(`missing "${l}" in ${JSON.stringify(labels)}`);
  }
  const box = await ui.evaluate(() => { const r = document.querySelector("#menu").getBoundingClientRect(); return [r.left, r.right, r.bottom]; });
  if (box[0] < 0 || box[1] > 252 || box[2] > 700) throw new Error("menu outside the sidebar: " + box);
  await ui.evaluate(() => [...document.querySelectorAll("#menu .menu-item")].find((b) => b.textContent === "Pin").click());
  eq((await lastSent(ui, "pin")).id, 5);
  eq(await ui.evaluate(() => document.querySelector("#menu").hidden), true, "menu closes");
  await ui.click('.tab[data-id="5"]', { button: "right" });
  await ui.evaluate(() => [...document.querySelectorAll("#menu .menu-item")].find((b) => b.textContent === "Open in split view").click());
  eq((await lastSent(ui, "splitWith")).id, 5);
});

await check("pinned tab menu offers going back to its page and removing it", async () => {
  await ui.click('.tab[data-id="2"]', { button: "right" });
  const labels = await ui.evaluate(() => [...document.querySelectorAll("#menu .menu-item")].map((b) => b.textContent));
  for (const l of ["Unpin", "Back to the pinned page", "Pin this page instead", "Unload", "Remove pinned tab"]) {
    if (!labels.includes(l)) throw new Error(`missing "${l}" in ${JSON.stringify(labels)}`);
  }
  await ui.keyboard.press("Escape");
  eq(await ui.evaluate(() => document.querySelector("#menu").hidden), true, "Escape closes it");
});

await check("dragging a today tab above the line pins it", async () => {
  await deliver(ui, { ...baseState, tabs: [tab(1, { pinned: true }), tab(3), tab(5)], splitShown: false });
  eq(await order(), ["1", "today", "3", "5"]);
  const r = await ui.evaluate(() => [...document.querySelectorAll(".tab")].map((e) => { const b = e.getBoundingClientRect(); return [b.x + b.width / 2, b.y + b.height / 2]; }));
  const [x, y] = r[2]; // tab 5
  await ui.mouse.move(x, y);
  await ui.mouse.down();
  for (let i = 1; i <= 15; i++) await ui.mouse.move(x, y + ((r[0][1] + 4 - y) * i) / 15);
  await ui.mouse.up();
  const m = await lastSent(ui, "moveTab");
  eq([m.id, m.pinned, m.to], [5, true, 1]);
});

await check("dragging within today keeps it unpinned (the e2e drag)", async () => {
  await deliver(ui, { ...baseState, tabs: [tab(3), tab(4), tab(5)], splitShown: false, active: 3 });
  const r = await ui.evaluate(() => [...document.querySelectorAll(".tab")].map((e) => { const b = e.getBoundingClientRect(); return [b.x + b.width / 2, b.y + b.height / 2]; }));
  const [x, y] = r[2];
  const targetY = r[0][1] - 5;
  await ui.mouse.move(x, y);
  await ui.mouse.down();
  for (let i = 1; i <= 10; i++) await ui.mouse.move(x, y + ((targetY - y) * i) / 10);
  await ui.mouse.up();
  const m = await lastSent(ui, "moveTab");
  eq([m.id, m.pinned, m.to], [5, false, 0]);
});

await check("new space: the + button asks for one, then its name is edited", async () => {
  await ui.click("#new-space");
  if (!(await lastSent(ui, "newSpace"))) throw new Error("not sent");
  await deliver(ui, { ...baseState, space: 3, spaces: [...baseState.spaces, { id: 3, name: "Space 3", color: "#30a46c" }] });
  eq(await ui.evaluate(() => !document.querySelector("#space-rename").hidden && document.activeElement.id), "space-rename");
  await ui.keyboard.type("Reading");
  await ui.keyboard.press("Enter");
  const m = await lastSent(ui, "renameSpace");
  eq([m.space, m.name], [3, "Reading"]);
  eq(await ui.evaluate(() => document.querySelector("#space-name").textContent), "Reading");
});

await check("space menu: colors and delete (with confirm)", async () => {
  ui.once("dialog", (d) => d.accept());
  await ui.click(".space-button:nth-child(1)", { button: "right" });
  eq(await ui.evaluate(() => document.querySelectorAll("#menu .swatch").length), 8);
  await ui.click("#menu .swatch:nth-child(2)");
  eq((await lastSent(ui, "spaceColor")).color, "#e5484d");
  await ui.click(".space-button:nth-child(1)", { button: "right" });
  await ui.evaluate(() => [...document.querySelectorAll("#menu .menu-item")].find((b) => b.textContent === "Delete space").click());
  eq((await lastSent(ui, "deleteSpace")).space, 1);
});

await check("Clear and Archive buttons", async () => {
  await ui.evaluate(() => { document.querySelector("#clear-today").click(); document.querySelector("#archive").click(); });
  if (!(await lastSent(ui, "clearToday")) || !(await lastSent(ui, "openArchive"))) throw new Error("not sent");
});

// ------------------------------------------------------------------ card toolbar
const bar1 = await newPage("toolbar.html", 760, 30);
const toolbarState = {
  type: "state", bookmarked: true, inactive: false, color: "#e5484d",
  sidebarButton: true, windowButtons: true, sidebar: "docked", maximized: false,
  tab: { url: "https://www.example.com/path?q=1", loading: false, canBack: true, canForward: false, newTab: false },
};
const box = (page, sel) => page.evaluate((s) => {
  const r = document.querySelector(s).getBoundingClientRect();
  return { left: r.left, right: r.right, top: r.top, bottom: r.bottom };
}, sel);

await check("toolbar says ready", async () => eq((await sent(bar1))[0].cmd, "ready"));

await check("toolbar shows its tab: site, history buttons, bookmark star", async () => {
  await deliver(bar1, toolbarState);
  eq(await bar1.evaluate(() => document.querySelector("#address-text").textContent), "example.com");
  eq(await bar1.evaluate(() => document.querySelector("#address").title), "https://www.example.com/path?q=1 (Ctrl+L)");
  eq(await bar1.evaluate(() => [document.querySelector("#back").disabled, document.querySelector("#forward").disabled]), [false, true]);
  eq(await bar1.evaluate(() => document.querySelector("#site-icon").dataset.icon), "lock");
  eq(await bar1.evaluate(() => document.querySelector("#bookmark").classList.contains("on")), true);
  eq(await bar1.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--space").trim()), "#e5484d");
});

await check("toolbar layout: sidebar button, nav buttons, omnibox with copy link inside, bookmark beside it, extensions, window buttons", async () => {
  const [toggle, back, fwd, reload, omni, copy, star, ext, min, max, close] = await Promise.all(
    ["#toggle-sidebar", "#back", "#forward", "#reload", "#omnibox", "#copy-link", "#bookmark", "#extensions-button",
      "#win-min", "#win-max", "#win-close"].map((s) => box(bar1, s)));
  // #peek-toggle in the sidebar copies this spot.
  eq([toggle.left, toggle.top, toggle.right - toggle.left, toggle.bottom - toggle.top], [4, 3, 28, 24], "sidebar button");
  if (!(toggle.right <= back.left && back.right <= fwd.left && fwd.right <= reload.left && reload.right <= omni.left)) throw new Error("nav buttons out of order");
  if (!(copy.left >= omni.left && copy.right <= omni.right && copy.top >= omni.top && copy.bottom <= omni.bottom)) {
    throw new Error(`copy link not inside the omnibox: ${JSON.stringify([copy, omni])}`);
  }
  if (!(omni.right <= star.left && star.left - omni.right < 12)) throw new Error(`bookmark not beside the omnibox: ${JSON.stringify([omni, star])}`);
  if (!(star.right <= ext.left && ext.right <= min.left && min.right <= max.left && max.right <= close.left)) {
    throw new Error(`window buttons not after extensions: ${JSON.stringify([ext, min, max, close])}`);
  }
  if (!(close.right <= 760 && 760 - close.right < 8)) throw new Error(`close not at the end: ${JSON.stringify(close)}`);
  for (const b of [toggle, back, omni, star, ext, close]) if (b.top < 0 || b.bottom > 30) throw new Error("taller than the toolbar");
});

await check("toolbar buttons send their commands; the extensions placeholder sends nothing", async () => {
  await bar1.evaluate(() => (window.__sent.length = 0));
  for (const sel of ["#toggle-sidebar", "#back", "#reload", "#address", "#bookmark", "#win-min", "#win-max", "#win-close"]) await bar1.click(sel);
  // aria-disabled, so Playwright won't click it unless forced.
  await bar1.click("#extensions-button", { force: true });
  eq((await sent(bar1)).map((m) => m.cmd),
    ["toggleSidebar", "back", "reload", "openCommandBar", "toggleBookmark", "minimize", "maximize", "close"]);
});

await check("toolbar: only the first card has the sidebar button, only the last the window buttons", async () => {
  const display = () => bar1.evaluate(() => ["#toggle-sidebar", "#window-controls"].map((s) => getComputedStyle(document.querySelector(s)).display));
  eq(await display(), ["grid", "flex"], "single card");
  await deliver(bar1, { ...toolbarState, windowButtons: false });
  eq(await display(), ["grid", "none"], "left card of a split");
  await deliver(bar1, { ...toolbarState, sidebarButton: false });
  eq(await display(), ["none", "flex"], "right card of a split");
  await deliver(bar1, { ...toolbarState, maximized: true, sidebar: "hidden" });
  eq(await bar1.evaluate(() => [document.querySelector("#win-max").title, document.querySelector("#toggle-sidebar").title]), ["Restore", "Show sidebar (Ctrl+S)"]);
  await deliver(bar1, toolbarState);
  eq(await bar1.evaluate(() => document.querySelector("#toggle-sidebar").title), "Hide sidebar (Ctrl+S)");
});

await check("toolbar: loading turns reload into stop", async () => {
  await deliver(bar1, { ...toolbarState, tab: { ...toolbarState.tab, loading: true } });
  eq(await bar1.evaluate(() => document.querySelector("#reload").title), "Stop");
  await bar1.click("#reload");
  eq((await sent(bar1)).pop().cmd, "stop");
});

await check("toolbar: a new tab page shows the placeholder, no star or copy link", async () => {
  await deliver(bar1, { ...toolbarState, bookmarked: false, tab: { url: "", loading: true, canBack: false, canForward: false, newTab: true } });
  eq(await bar1.evaluate(() => document.querySelector("#address-text").textContent), "");
  eq(await bar1.evaluate(() => document.querySelector("#reload").title), "Reload (F5)");
  eq(await bar1.evaluate(() => [document.querySelector("#bookmark").disabled, document.querySelector("#copy-link").disabled]), [true, true]);
});

await check("toolbar: the other card of a split is marked inactive", async () => {
  await deliver(bar1, { ...toolbarState, inactive: true });
  eq(await bar1.evaluate(() => document.body.classList.contains("inactive")), true);
  await deliver(bar1, toolbarState);
  eq(await bar1.evaluate(() => document.body.classList.contains("inactive")), false);
});

await check("toolbar fits a narrow split card without overflowing", async () => {
  await bar1.setViewportSize({ width: 300, height: 30 });
  for (const [side, extra] of [["left", { windowButtons: false }], ["right", { sidebarButton: false }]]) {
    await deliver(bar1, { ...toolbarState, ...extra });
    const last = await box(bar1, side === "left" ? "#bookmark" : "#win-close");
    eq(await bar1.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `${side}: no overflow`);
    if (last.right > 300) throw new Error(`${side}: cut off at ${last.right}`);
  }
  await deliver(bar1, toolbarState);
});

// ------------------------------------------------------------------ platforms
await check("Windows: our own window buttons and Ctrl shortcut hints", async () => {
  eq(await ui.evaluate(() => document.body.classList.contains("mac")), false);
  eq(await bar1.evaluate(() => getComputedStyle(document.querySelector("#window-controls")).display), "flex");
  eq(await bar1.evaluate(() => document.querySelector("#back").title), "Back (Alt+Left)");
  eq(await ui.evaluate(() => document.querySelector("#new-tab kbd").textContent), "Ctrl T");
});

await check("macOS: the traffic lights instead of our window buttons, ⌘ shortcut hints", async () => {
  const mac = await browser.newPage({ viewport: { width: 252, height: 700 } });
  mac.on("pageerror", (e) => errors.push(`chrome.html (macOS): ${e.message}`));
  await mac.addInitScript(() => Object.defineProperty(Navigator.prototype, "platform", { get: () => "MacIntel" }));
  await mac.addInitScript(fakeHost);
  await mac.goto(UI + "chrome.html");
  await mac.evaluate((d) => window.__deliver(d), baseState);
  const get = (fn, arg) => mac.evaluate(fn, arg);
  eq(await get(() => document.body.classList.contains("mac")), true);
  // Room for the traffic lights on the left, and as much on the right so the name stays centered.
  eq(await get(() => [getComputedStyle(document.querySelector("#topbar")).paddingLeft, getComputedStyle(document.querySelector("#topbar")).paddingRight]), ["72px", "72px"]);
  eq(await get(() => document.querySelector("#new-tab kbd").textContent), "⌘T");
  eq(await get(() => document.querySelector("#peek-toggle").title), "Keep sidebar open (⌘S)");
  eq(await get(() => document.querySelector(".space-button").title), "Home (⌃1)");
  eq(await get(() => document.querySelector('.tab[data-id="5"] .tab-close').title), "Close tab (⌘W)");
  eq(await get(() => document.querySelector('.tab[data-id="3"] .tab-split').title), "In split view (⌘\\)");
  eq((await get(() => window.__sent))[0].cmd, "ready");
  await mac.close();
});

await check("macOS: the card toolbar's hints use ⌘", async () => {
  const mac = await browser.newPage({ viewport: { width: 760, height: 30 } });
  mac.on("pageerror", (e) => errors.push(`toolbar.html (macOS): ${e.message}`));
  await mac.addInitScript(() => Object.defineProperty(Navigator.prototype, "platform", { get: () => "MacIntel" }));
  await mac.addInitScript(fakeHost);
  await mac.goto(UI + "toolbar.html");
  await mac.evaluate((d) => window.__deliver(d), { ...toolbarState, tab: { ...toolbarState.tab, url: "https://t3.example/" } });
  const get = (fn) => mac.evaluate(fn);
  eq(await get(() => document.querySelector("#back").title), "Back (⌘[)");
  eq(await get(() => document.querySelector("#forward").title), "Forward (⌘])");
  eq(await get(() => document.querySelector("#reload").title), "Reload (⌘R)");
  eq(await get(() => document.querySelector("#toggle-sidebar").title), "Hide sidebar (⌘S)");
  eq(await get(() => getComputedStyle(document.querySelector("#window-controls")).display), "none", "traffic lights instead");
  eq(await get(() => document.querySelector("#bookmark").title), "Remove bookmark (⌘D)");
  // Only the hints change, never a page's address.
  eq(await get(() => document.querySelector("#address").title), "https://t3.example/ (⌘L)");
  await mac.close();
});

// The real macOS bridge (ui/mac-host.js) over a stand-in for wry's `window.ipc`.
const macHost = readFileSync(new URL("../ui/mac-host.js", import.meta.url), "utf8");
const macHostPage = async (file, width, height) => {
  const page = await browser.newPage({ viewport: { width, height } });
  page.on("pageerror", (e) => errors.push(`${file} (mac host): ${e.message}`));
  await page.addInitScript(() => {
    window.__ipc = [];
    window.ipc = { postMessage: (m) => window.__ipc.push(m) };
  });
  await page.addInitScript({ content: macHost });
  await page.goto(UI + file);
  return page;
};
// What the host does in View::post_json.
const receive = (page, data) => page.evaluate((json) => eval(`window.__browserReceive(${json})`), JSON.stringify(data));
const ipc = (page) => page.evaluate(() => window.__ipc.map((m) => JSON.parse(m)));

await check("mac host bridge: the sidebar talks to the host through window.ipc", async () => {
  const page = await macHostPage("chrome.html", 252, 700);
  eq((await ipc(page))[0], { cmd: "ready" });
  await receive(page, baseState);
  eq(await page.evaluate(() => [...document.querySelector("#tabs").children].map((e) => e.dataset.id || e.id)),
    ["1", "2", "today", "3", "4", "5"]);
  await page.click('.tab[data-id="5"]');
  eq((await ipc(page)).filter((m) => m.cmd === "activate").pop(), { cmd: "activate", id: 5 });
  await page.close();
});

await check("mac host bridge: the toolbar talks to the host through window.ipc", async () => {
  const page = await macHostPage("toolbar.html", 760, 30);
  eq((await ipc(page))[0], { cmd: "ready" });
  await receive(page, toolbarState);
  eq(await page.evaluate(() => document.querySelector("#address-text").textContent), "example.com");
  await page.click("#address");
  eq((await ipc(page)).pop(), { cmd: "openCommandBar" });
  await page.close();
});

await check("mac host bridge: the command bar opens, presents and answers", async () => {
  const page = await macHostPage("command.html", 680, 520);
  eq((await ipc(page))[0], { cmd: "ready" });
  await receive(page, { type: "open", mode: "newTab", text: "", active: null, tabs, suggestions: [] });
  await page.waitForFunction(() => window.__ipc.some((m) => JSON.parse(m).cmd === "present"), null, { timeout: 2000 });
  await page.keyboard.type("example.com");
  await page.keyboard.press("Enter");
  const submit = (await ipc(page)).filter((m) => m.cmd === "submit").pop();
  eq([submit.url, submit.newTab], ["https://example.com", true]);
  await page.close();
});

await check("no script errors", async () => eq(errors, []));
await browser.close();
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
