// End-to-end smoke test. Drives the real browser UI over the Chrome DevTools Protocol.
//
// 1. Start the browser with a debug port (and a throwaway profile, so it doesn't join a
//    browser window you already have open):
//      $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-port=9222"
//      $env:BROWSER_USER_DATA="$env:TEMP\browser-test"
//      cargo run -- https://example.com
// 2. node tests/e2e.mjs
//
// Optional: BROWSER_PID=<pid> enables the window-edge hover check;
// SKIP_FOCUS_STEALING=1 skips the maximize and fullscreen checks.
//
// Needs network access (loads example.com/.org/.net).

import { Cdp, targets as pageTargets } from "./cdp.mjs";

const PORT = process.env.CDP_PORT || 9222;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const targets = () => pageTargets(PORT);

let passed = 0;
let failed = 0;
async function check(name, fn) {
  try {
    await fn();
    passed++;
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${e.message}`);
  }
}

async function waitFor(what, fn, timeout = 15000) {
  const start = Date.now();
  let last;
  while (Date.now() - start < timeout) {
    try {
      last = await fn();
      if (last) return last;
    } catch (e) {
      last = e.message;
    }
    await sleep(150);
  }
  throw new Error(`timed out waiting for ${what} (last: ${JSON.stringify(last)})`);
}

const UI_PAGES = ["chrome.html", "command.html", "toolbar.html", "agent.html", "settings.html", "sidebar-toggle.html"].map((f) => `https://browser.ui/${f}`);
const uiTarget = (await targets()).find((t) => t.url.startsWith(UI_PAGES[0]));
const commandTarget = (await targets()).find((t) => t.url.startsWith(UI_PAGES[1]));
// One toolbar per page card: the first card's, and the second (split view) card's.
const toolbarTargets = (await targets()).filter((t) => t.url.startsWith(UI_PAGES[2]));
if (!uiTarget || !commandTarget || toolbarTargets.length !== 2) {
  throw new Error("UI pages not found; is the browser running with --remote-debugging-port?");
}
const ui = await Cdp.connect(uiTarget.webSocketDebuggerUrl);
const bar = await Cdp.connect(commandTarget.webSocketDebuggerUrl);
const state = () => ui.eval("JSON.parse(JSON.stringify(state))");
// With no split, only the first card's toolbar has a tab.
const toolbars = await Promise.all(toolbarTargets.map((t) => Cdp.connect(t.webSocketDebuggerUrl)));
const withTab = await Promise.all(toolbars.map((t) => t.eval("!!state.tab")));
if (withTab.filter(Boolean).length !== 1) throw new Error(`toolbars with a tab: ${withTab}`);
const toolbar = toolbars[withTab.indexOf(true)];
const splitToolbar = toolbars[withTab.indexOf(false)];
const toolbarState = (t = toolbar) => t.eval("JSON.parse(JSON.stringify(state))");
const active = async () => {
  const s = await state();
  return s.tabs.find((t) => t.id === s.active);
};
// The host reports whether the command bar is on screen in the sidebar's state.
const barOpen = async () => (await bar.eval("commandOpen")) && (await state()).commandBar;
const barClosed = async () => !(await bar.eval("commandOpen")) && !(await state()).commandBar;
/** Type into the command bar and press Enter. */
const submitCommand = (text) =>
  bar.eval(`query.value = ${JSON.stringify(text)}; query.dispatchEvent(new Event('input'));
            document.querySelector('#form').requestSubmit(); true`);
/** Ctrl+L: open the command bar on the current page's address. */
const editAddress = async () => {
  await toolbar.eval("address.click(); true");
  await waitFor("command bar open", barOpen);
};

const initial = await state();
const startCount = initial.tabs.length;
// Window-wide checks (maximize, fullscreen) take focus from whatever you're doing.
const skipFocusStealing = !!process.env.SKIP_FOCUS_STEALING;
// The hover check posts a mouse message to this process's window.
const pid = process.env.BROWSER_PID;

await check("UI received initial state", async () => {
  if (startCount < 1 || initial.active == null) throw new Error(JSON.stringify(initial));
});

await check("first tab loads and reports title + url", async () => {
  await waitFor("example.com title", async () => {
    const t = await active();
    return t.title === "Example Domain" && t.url === "https://example.com/" && !t.loading;
  });
});

await check("window title follows active tab", async () => {
  // The UI page can't see the native title, so check what we can: tab title rendered in DOM.
  const text = await ui.eval("document.querySelector('.tab.active .tab-title').textContent");
  if (text !== "Example Domain") throw new Error(text);
});

await check("new tab button opens an empty command bar; Escape closes it", async () => {
  await ui.eval("document.querySelector('#new-tab').click(); true");
  await waitFor("command bar open", barOpen);
  const info = await bar.eval("({ mode, value: query.value, focused: document.activeElement === query })");
  if (info.mode !== "newTab" || info.value !== "" || !info.focused) throw new Error(JSON.stringify(info));
  await bar.eval("query.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape'})); true");
  await waitFor("closed", barClosed);
  if ((await state()).tabs.length !== startCount) throw new Error("Escape still created a tab");
});

await check("Ctrl+L edits the current address and navigates the same tab", async () => {
  await editAddress();
  const info = await bar.eval("({ mode, value: query.value })");
  if (info.mode !== "current" || info.value !== "https://example.com/") throw new Error(JSON.stringify(info));
  await submitCommand("example.org");
  await waitFor("example.org", async () => {
    const t = await active();
    return t.url === "https://example.org/" && !t.loading && t.title ? t : null;
  });
  await waitFor("closed", barClosed);
  if ((await state()).tabs.length !== startCount) throw new Error("opened a new tab");
});

await check("the card's toolbar shows just the site", async () => {
  const v = await toolbar.eval("document.querySelector('#address-text').textContent");
  if (v !== "example.org") throw new Error(v);
});

await check("back and forward", async () => {
  await waitFor("canBack", async () => (await active()).canBack);
  await waitFor("back enabled", () => toolbar.eval("!document.querySelector('#back').disabled"));
  await toolbar.eval("document.querySelector('#back').click(); true");
  await waitFor("back to example.com", async () => (await active()).url === "https://example.com/");
  await waitFor("canForward", async () => (await active()).canForward);
  await waitFor("forward enabled", () => toolbar.eval("!document.querySelector('#forward').disabled"));
  await toolbar.eval("document.querySelector('#forward').click(); true");
  await waitFor("forward to example.org", async () => (await active()).url === "https://example.org/");
});

await check("search terms go to the search engine", async () => {
  await editAddress();
  await submitCommand("browser e2e test");
  // Decode repeatedly: after many automated searches Google may redirect to its captcha page,
  // which carries the original query double-encoded in `continue=`.
  const decoded = (url) => {
    for (let i = 0; i < 3; i++) url = decodeURIComponent(url.replace(/\+/g, " "));
    return url;
  };
  await waitFor("search url", async () => {
    const { url, loading } = await active();
    return !loading && url.includes("google.") && decoded(url).includes("browser e2e test");
  });
  await toolbar.eval("document.querySelector('#back').click(); true");
  await waitFor("back to example.org", async () => {
    const tab = await active();
    return tab.url === "https://example.org/" && !tab.loading;
  });
});

await check("Ctrl+T opens what you type in a new tab", async () => {
  await ui.eval("send('newTab'); true");
  await waitFor("command bar open", barOpen);
  await submitCommand("example.net");
  await waitFor("new tab with example.net", async () => {
    const s = await state();
    const t = s.tabs.find((x) => x.id === s.active);
    return s.tabs.length === startCount + 1 && t.url === "https://example.net/" && !t.loading;
  });
});

await check("command bar finds open tabs and switches to them", async () => {
  await editAddress();
  await bar.eval("query.value = 'example.org'; query.dispatchEvent(new Event('input')); true");
  const items = await bar.eval("items.map(i => i.kind)");
  if (JSON.stringify(items) !== '["go","tab"]') throw new Error(JSON.stringify(items));
  const tabCount = (await state()).tabs.length;
  await bar.eval("query.dispatchEvent(new KeyboardEvent('keydown', {key: 'ArrowDown'})); document.querySelector('#form').requestSubmit(); true");
  await waitFor("switched", async () => (await active()).url === "https://example.org/");
  if ((await state()).tabs.length !== tabCount) throw new Error("tab count changed");
  await waitFor("closed", barClosed);
});

await check("clicking a tab activates it", async () => {
  const s = await state();
  const other = s.tabs.find((t) => t.id !== s.active);
  await ui.eval(`document.querySelector('.tab[data-id="${other.id}"]')
    .dispatchEvent(new PointerEvent('pointerdown', {button: 0, bubbles: true, pointerId: 1})); true`);
  await ui.eval(`document.querySelector('.tab[data-id="${other.id}"]')
    .dispatchEvent(new PointerEvent('pointerup', {button: 0, bubbles: true, pointerId: 1})); true`);
  await waitFor("tab active", async () => (await state()).active === other.id);
  // Back to the first tab for the next check.
  await ui.eval(`send('activate', {id: state.tabs[0].id}); true`);
  await waitFor("first tab active", async () => (await state()).active === (await state()).tabs[0].id);
});

await check("window.open from a page opens a new tab next to it", async () => {
  const before = await state();
  const page = (await targets()).find((t) => t.url === before.tabs[0].url);
  const cdp = await Cdp.connect(page.webSocketDebuggerUrl);
  await cdp.eval("window.open('https://example.com/?popup'); true", true);
  cdp.close();
  const after = await waitFor("popup tab", async () => {
    const s = await state();
    return s.tabs.length === before.tabs.length + 1 ? s : null;
  });
  const idx = after.tabs.findIndex((t) => t.id === after.active);
  if (idx !== 1) throw new Error(`popup inserted at ${idx}, expected 1`);
  await waitFor("popup loads", async () => (await active()).url === "https://example.com/?popup");
});

await check("close tab via its close button, then reopen it", async () => {
  const before = await state();
  const victim = before.tabs.find((t) => t.id === before.active);
  await ui.eval(`document.querySelector('.tab[data-id="${victim.id}"] .tab-close').click(); true`);
  await waitFor("tab closed", async () => (await state()).tabs.length === before.tabs.length - 1);
  const s = await state();
  if (s.tabs.some((t) => t.id === victim.id)) throw new Error("still present");
  if (s.active == null) throw new Error("no active tab after close");
  await ui.eval("send('reopenTab'); true");
  await waitFor("reopened", async () => {
    const t = await active();
    return (await state()).tabs.length === before.tabs.length && t.url === victim.url;
  });
});

await check("drag-reorder sends moveTab and host reorders", async () => {
  const s = await state();
  const last = s.tabs[s.tabs.length - 1];
  await ui.eval(`send('moveTab', {id: ${last.id}, to: 0}); true`);
  await waitFor("moved", async () => (await state()).tabs[0].id === last.id);
});

await check("a pinned tab sits above the line, and closing it only unloads it", async () => {
  const s = await state();
  const id = s.tabs[s.tabs.length - 1].id;
  await ui.eval(`send('pin', {id: ${id}}); true`);
  await waitFor("pinned first", async () => {
    const t = (await state()).tabs[0];
    return t.id === id && t.pinned;
  });
  const order = await ui.eval("[...document.querySelector('#tabs').children].map(e => e.dataset.id || e.id)");
  if (order[0] !== String(id) || order[1] !== "tab-actions") throw new Error(JSON.stringify(order));
  await ui.eval(`send('activate', {id: ${id}}); send('closeTab', {id: ${id}}); true`);
  await waitFor("unloaded, still listed", async () => {
    const t = (await state()).tabs.find((t) => t.id === id);
    return t && t.unloaded && (await state()).active !== id;
  });
  await ui.eval(`send('activate', {id: ${id}}); true`);
  await waitFor("loads again", async () => {
    const t = (await state()).tabs.find((t) => t.id === id);
    return !t.unloaded && !t.loading && t.title;
  });
  await ui.eval(`send('unpin', {id: ${id}}); true`);
  await waitFor("unpinned", async () => !(await state()).tabs.some((t) => t.pinned));
});

await check("the toolbar's bookmark button saves the page and shows it", async () => {
  if ((await toolbarState()).bookmarked) throw new Error("already bookmarked");
  await toolbar.eval("document.querySelector('#bookmark').click(); true");
  await waitFor("bookmarked", async () => (await toolbarState()).bookmarked);
  if (!(await toolbar.eval("document.querySelector('#bookmark').classList.contains('on')"))) throw new Error("bookmark not shown");
  await toolbar.eval("document.querySelector('#bookmark').click(); true");
  await waitFor("not bookmarked", async () => !(await toolbarState()).bookmarked);
});

await check("the command bar finds pages from history", async () => {
  const url = "https://example.com/?browserhistorycheck";
  const before = (await state()).tabs.length;
  await ui.eval("send('newTab'); true");
  await waitFor("command bar open for a history visit", barOpen);
  await submitCommand(url);
  const visit = await waitFor("completed history visit", async () => {
    const t = await active();
    return t.url === url && !t.loading && t;
  });
  await ui.eval(`send('closeTab', { id: ${visit.id} }); true`);
  await waitFor("history tab closed", async () => (await state()).tabs.length === before);
  await ui.eval("send('newTab'); true");
  await waitFor("command bar open", barOpen);
  await bar.eval("query.value = 'browserhistorycheck'; query.dispatchEvent(new Event('input')); true");
  await waitFor("history result", () => bar.eval(`items.some(i => i.kind === 'history' && i.url === ${JSON.stringify(url)})`));
  await bar.eval("query.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape'})); true");
  await waitFor("closed", barClosed);
});

await check("closed tabs go to the archive and come back from it", async () => {
  const before = await state();
  const victim = before.tabs.find((t) => t.id === before.active);
  await ui.eval(`send('closeTab', {id: ${victim.id}}); true`);
  await waitFor("closed", async () => (await state()).tabs.length === before.tabs.length - 1);
  await ui.eval("document.querySelector('#archive').click(); true");
  await waitFor("archive open", barOpen);
  const info = await bar.eval("({ mode, first: items[0] && items[0].url })");
  if (info.mode !== "archive" || info.first !== victim.url) throw new Error(JSON.stringify(info));
  await bar.eval("document.querySelector('#form').requestSubmit(); true");
  await waitFor("restored", async () => {
    const t = await active();
    return (await state()).tabs.length === before.tabs.length && t.url === victim.url;
  });
});

await check("toolbar Split previews either side, restores the layout on cancel, and pairs existing tabs", async () => {
  const before = await state();
  const tabLayout = (s) => JSON.stringify([s.active, s.tabs.map(({ id, split }) => [id, split])]);
  const pageOf = async (tab) => {
    const target = (await targets()).find((t) => t.url === tab.url);
    return Cdp.connect(target.webSocketDebuggerUrl);
  };
  const source = await pageOf(before.tabs.find((t) => t.id === before.active));
  const fullWidth = await source.eval("innerWidth");
  const clickSplit = (toolbar) => toolbar.eval("document.querySelector('#split').dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 })); true");
  const openSplitMenu = async (toolbar) => {
    await clickSplit(toolbar);
    await waitFor("split direction popover", async () => (await barOpen()) && (await bar.eval("mode")) === "splitSide");
    await waitFor("expanded split button", async () => (await toolbarState(toolbar)).splitMenu);
    if (await bar.eval("document.activeElement.matches('#split-side [role=menuitem]')")) throw new Error("A direction received focus on mouse open");
  };
  const preview = async (toolbar, side, sourceId) => {
    await openSplitMenu(toolbar);
    await waitFor("compact anchored menu", async () => await bar.eval("innerWidth <= 176 && document.querySelector('#split-side').role === 'menu'"));
    if ((await bar.eval("activeId")) !== sourceId) throw new Error("Wrong source tab");
    await bar.eval(`document.querySelector('[data-split-side=${side}]').click(); true`);
    await waitFor("split placeholder", async () => (await barOpen()) && (await bar.eval("box.classList.contains('split-preview')")));
    if (await bar.eval("document.querySelector('#split-preview-heading').hidden")) throw new Error("Missing tab picker heading");
    await waitFor("empty pane toolbar", async () => (await Promise.all(toolbars.map(toolbarState))).some((t) => t.placeholder && !t.tab));
  };
  await openSplitMenu(toolbar);
  await clickSplit(toolbar);
  await waitFor("second click closes split menu", async () => (await barClosed()) && !(await toolbarState()).splitMenu);
  await preview(toolbar, "left", before.active);
  await waitFor("source narrows for placeholder", async () => (await source.eval("innerWidth")) < fullWidth * 0.6);
  if (tabLayout(await state()) !== tabLayout(before)) throw new Error("The preview changed the sidebar tabs");
  await bar.eval("document.querySelector('#split-cancel').click(); true");
  await waitFor("cancel restores full width", async () => (await barClosed()) && (await source.eval("innerWidth")) === fullWidth);
  if (tabLayout(await state()) !== tabLayout(before)) throw new Error("Cancel changed the original layout");

  const background = before.tabs.find((t) => t.id !== before.active && !t.newTab && !t.unloaded);
  if (!background) throw new Error("No background tab for the sidebar preview");
  await ui.eval(`(() => {
    document.querySelector('.tab[data-id="${background.id}"]').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, clientX: 24, clientY: 80 }));
    const left = [...document.querySelectorAll('#menu .menu-item')].find((item) => item.querySelector('.menu-label').textContent === 'Split left');
    if (!left) throw new Error('Split left is absent from the sidebar menu');
    left.click();
  })(); true`);
  await waitFor("sidebar previews the chosen background tab", async () => (await barOpen())
    && (await bar.eval("activeId")) === background.id && (await toolbarState()).tab?.url === background.url);
  await bar.eval("document.querySelector('#split-cancel').click(); true");
  await waitFor("cancel restores the original tab", async () => (await barClosed()) && (await toolbarState()).tab?.url === before.tabs.find((t) => t.id === before.active).url);
  if (tabLayout(await state()) !== tabLayout(before)) throw new Error("The sidebar preview changed the original layout");

  await preview(toolbar, "right", before.active);
  const ids = await bar.eval("items.filter(item => item.id != null).map(item => item.id)");
  if (ids.includes(before.active) || ids.length !== before.tabs.length - 1) throw new Error(JSON.stringify(ids));
  const target = before.tabs.find((t) => !t.newTab && !t.unloaded && ids.includes(t.id));
  if (!target) throw new Error("No second page for the split");
  await bar.eval(`document.querySelectorAll(".result")[items.findIndex(item => item.id === ${target.id})].dispatchEvent(new MouseEvent("mousedown", { bubbles: true })); true`);
  await waitFor("split shown", async () => (await state()).splitShown);
  const split = await state();
  if (split.tabs.find((t) => t.id === target.id)?.split !== "right") throw new Error("The tab was not added on the right");
  const other = await pageOf(target);
  await waitFor("both narrower", async () => (await source.eval("innerWidth")) < fullWidth * 0.6 && (await other.eval("innerWidth")) < fullWidth * 0.6);
  await waitFor("second card's toolbar", async () => {
    const t = await toolbarState(splitToolbar);
    return t.tab?.url === target.url && t.inactive;
  });

  await preview(splitToolbar, "right", target.id);
  await bar.eval("query.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape'})); true");
  await waitFor("split picker closed", barClosed);
  if (tabLayout(await state()) !== tabLayout(split)) throw new Error("Cancel changed the existing split");

  await preview(toolbar, "left", before.active);
  await bar.eval(`document.querySelectorAll(".result")[items.findIndex(item => item.id === ${target.id})].dispatchEvent(new MouseEvent("mousedown", { bubbles: true })); true`);
  await waitFor("tabs reordered by splitting left", async () => {
    const s = await state();
    return s.active === before.active && s.tabs.find((t) => t.id === target.id)?.split === "left";
  });
  await toolbar.eval("address.click(); true");
  await waitFor("left card's address", barOpen);
  if ((await state()).active !== target.id || (await bar.eval("query.value")) !== target.url) throw new Error("The toolbar did not edit its own tab");
  await bar.eval("query.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape'})); true");
  await waitFor("closed", barClosed);
  await ui.eval(`send('activate', {id: ${before.active}}); true`);
  await waitFor("source active", async () => (await state()).active === before.active);
  await ui.eval("send('separate'); true");
  await waitFor("separated", async () => !(await state()).splitShown && !(await state()).tabs.some((t) => t.split));
  await waitFor("full width again", async () => (await source.eval("innerWidth")) === fullWidth);
  source.close();
  other.close();
});

await check("the same sidebar button opens and closes the sidebar", async () => {
  const target = (await targets()).find((t) => t.url === "https://browser.ui/sidebar-toggle.html");
  if (!target) throw new Error("Sidebar button missing");
  const toggle = await Cdp.connect(target.webSocketDebuggerUrl);
  const click = () => toggle.eval("document.querySelector('#sidebar-toggle').click(); true");
  const geometry = () => toggle.eval("[screenX, screenY, innerWidth, innerHeight]");
  const before = await geometry();
  if (before[2] !== 32 || before[3] !== 26) throw new Error(`Unexpected toggle size ${before.slice(2)}`);
  if ((await toolbar.eval("innerHeight")) !== 40) throw new Error("Unexpected toolbar height");
  const dockedWidth = await toolbar.eval("innerWidth");
  // With the sidebar hidden the card has a left gutter too (PAGE_GUTTER_DIP).
  const fullWidth = dockedWidth + (await ui.eval("sidebar.clientWidth")) - 8;
  const cssColor = (cdp) => cdp.eval("getComputedStyle(document.body).backgroundColor");
  const sameTint = async () => {
    const color = await cssColor(ui);
    return color === (await cssColor(toolbar)) && color === (await cssColor(toggle));
  };
  const initialColor = await cssColor(ui);
  if (!(await sameTint())) throw new Error("The sidebar tint does not match the toolbar and toggle");
  const snapshot = await state();
  const original = snapshot.spaces.find((space) => space.id === snapshot.space).color;
  const changeColor = (color) => ui.eval(`send('spaceColor', {space: state.space, color: ${JSON.stringify(color)}}); true`);
  await changeColor(snapshot.colors.find((color) => color !== original));
  await waitFor("space color updates the sidebar and toolbar", async () => (await cssColor(ui)) !== initialColor && (await sameTint()));
  await changeColor(original);
  await waitFor("original color restored", async () => (await cssColor(ui)) === initialColor && (await sameTint()));
  const expanded = () => toggle.eval("document.querySelector('#sidebar-toggle').getAttribute('aria-expanded') === 'true'");
  try {
    await toolbar.eval(`window.dockWidths = [];
      window.recordDockWidth = () => dockWidths.push(innerWidth);
      addEventListener('resize', recordDockWidth); true`);
    await click();
    await waitFor("sidebar hidden", async () => (await state()).sidebar === "hidden" && !(await expanded()));
    await waitFor("toolbar expands up to the page gutter", async () => (await toolbar.eval("innerWidth")) === fullWidth);
    if (JSON.stringify(await geometry()) !== JSON.stringify(before)) throw new Error("The sidebar button moved when closed");
    await click();
    await waitFor("sidebar open", async () => (await state()).sidebar === "docked" && (await expanded()));
    await waitFor("toolbar resized exactly once per sidebar toggle", async () => {
      const widths = await toolbar.eval("dockWidths.filter((width, i) => width !== dockWidths[i - 1])");
      if (widths.some((width) => width !== fullWidth && width !== dockedWidth)) throw new Error(`Intermediate toolbar widths: ${widths}`);
      return widths.length === 2 && widths[0] === fullWidth && widths[1] === dockedWidth;
    });
    if (JSON.stringify(await geometry()) !== JSON.stringify(before)) throw new Error("The sidebar button moved when opened");
  } finally {
    await toolbar.eval("removeEventListener('resize', recordDockWidth); true");
    if ((await state()).sidebar !== "docked") {
      await click();
      await waitFor("sidebar restored", async () => (await state()).sidebar === "docked");
    }
    toggle.close();
  }
});

await check("Settings renders the native snapshot and applies the interface font across the window", async () => {
  const current = (await state()).active;
  await ui.eval("send('openBrowserSettings'); true");
  const target = await waitFor("Settings tab", async () => (await targets()).find((t) => t.url === "https://browser.ui/settings.html"));
  const settings = await Cdp.connect(target.webSocketDebuggerUrl);
  try {
    const trigger = "document.querySelector('#interface-font')";
    const choose = async (value) => {
      await settings.eval(`${trigger}.click(); true`);
      const point = await waitFor("font-size option positioned", () => settings.eval(`
        (() => {
          const option = document.querySelector('#interface-font-options [data-value="${value}"]');
          if (!option) return null;
          const { left, width, top, height } = option.getBoundingClientRect();
          const x = left + width / 2;
          const y = top + height / 2;
          return option.contains(document.elementFromPoint(x, y)) ? { x, y } : null;
        })()
      `));
      await settings.send("Input.dispatchMouseEvent", { type: "mousePressed", ...point, button: "left", clickCount: 1 });
      await settings.send("Input.dispatchMouseEvent", { type: "mouseReleased", ...point, button: "left", clickCount: 1 });
    };
    const font = (cdp) => cdp.eval("getComputedStyle(document.body).fontSize");
    await waitFor("interface settings ready", async () => settings.eval(`!${trigger}.disabled`));
    await settings.eval(`
      chrome.webview.addEventListener("message", ({ data }) => {
        if (data?.type === "browserSettings") window.lastSettingsSnapshot = data;
      });
      chrome.webview.postMessage(JSON.stringify({ cmd: "ready" }));
      true
    `);
    const snapshot = await waitFor("Rust Settings snapshot", () => settings.eval("window.lastSettingsSnapshot"));
    if (typeof snapshot.update?.current !== "string" || typeof snapshot.sidebarDocked !== "boolean"
        || ![90, 100, 110, 125].includes(snapshot.interfaceFontScale) || typeof snapshot.importBusy !== "boolean") {
      throw new Error(`Unexpected Settings snapshot: ${JSON.stringify(snapshot)}`);
    }
    await waitFor("Settings renders the Rust payload", () => settings.eval(`
      document.querySelector('#version').textContent === window.lastSettingsSnapshot.update.current
        && document.querySelector('#sidebar').getAttribute('aria-checked') === String(window.lastSettingsSnapshot.sidebarDocked)
        && ${trigger}.textContent.trim() === window.lastSettingsSnapshot.interfaceFontScale + '%'
    `));
    await waitFor("Settings uses the space's lighter tint", async () => {
      const { chromeColor, surfaceColor } = await state();
      return surfaceColor && surfaceColor !== chromeColor
        && (await settings.eval("getComputedStyle(document.body).backgroundColor")) === surfaceColor;
    });
    const nextScale = snapshot.interfaceFontScale === 125 ? 110 : 125;
    const matchesScale = async (scale) => {
      const size = `${14 * scale / 100}px`;
      return (await font(ui)) === size && (await font(toolbar)) === size && (await font(settings)) === size
        && (await settings.eval(`window.lastSettingsSnapshot.interfaceFontScale === ${scale}
          && ${trigger}.textContent.trim() === '${scale}%'`));
    };
    await choose(nextScale);
    await waitFor("updated interface font", () => matchesScale(nextScale));
    await choose(snapshot.interfaceFontScale);
    await waitFor("original font restored", () => matchesScale(snapshot.interfaceFontScale));
  } finally {
    settings.close();
    const settingsTab = (await state()).tabs.find((t) => t.url === "https://browser.ui/settings.html");
    if (settingsTab) await ui.eval(`send('closeTab', {id: ${settingsTab.id}}); true`);
    await ui.eval(`send('activate', {id: ${current}}); true`);
    await waitFor("original tab active", async () => (await state()).active === current);
  }
});

await check("Library and tab search use the current space's menu color", async () => {
  const original = await state();
  const current = original.active;
  const originalColor = original.spaces.find((space) => space.id === original.space).color;
  const setColor = (color) => ui.eval(`send('spaceColor', {space: ${original.space}, color: ${JSON.stringify(color)}}); true`);
  const background = (page) => page.eval("getComputedStyle(document.body).backgroundColor");
  await ui.eval("send('openLibrary'); true");
  const target = await waitFor("Library tab", async () => (await targets()).find((t) => t.url === "https://browser.ui/library.html"));
  const library = await Cdp.connect(target.webSocketDebuggerUrl);
  try {
    const { surfaceColor } = await state();
    await waitFor("Library uses the space's lighter tint", async () => surfaceColor
      && (await background(library)) === surfaceColor);
    await ui.eval("document.querySelector('#search').click(); true");
    await waitFor("tab search open", barOpen);
    const color = await background(bar);
    if (surfaceColor !== color) throw new Error(`Search background: ${color}`);
    await setColor(original.colors.find((color) => color !== originalColor));
    await waitFor("the open Library and tab search follow a new space color", async () => {
      const updated = (await state()).surfaceColor;
      return updated !== surfaceColor && (await background(library)) === updated && (await background(bar)) === updated;
    });
  } finally {
    await setColor(originalColor);
    await bar.eval("send('close'); true");
    library.close();
    const tab = (await state()).tabs.find((t) => t.url === target.url);
    if (tab) await ui.eval(`send('closeTab', {id: ${tab.id}}); true`);
    await ui.eval(`send('activate', {id: ${current}}); true`);
    await waitFor("original tab active", async () => (await state()).active === current);
  }
});

await check("a sidebar swipe previews another space and restores its own tabs when released", async () => {
  const home = await state();
  await ui.eval("send('newSpace'); true");
  await waitFor("new space", async () => {
    const s = await state();
    return s.spaces.length === home.spaces.length + 1 && s.space !== home.space && s.tabs.length === 1 && s.tabs[0].newTab;
  });
  const created = (await state()).space;
  await ui.eval(`send('renameSpace', {space: ${created}, name: 'E2E'}); true`);
  await waitFor("renamed", async () => (await state()).spaces.some((sp) => sp.name === "E2E"));
  const offset = await ui.eval(`(() => {
    document.querySelector('#sidebar').dispatchEvent(new WheelEvent('wheel', {deltaX: -115, bubbles: true, cancelable: true}));
    return { x: new DOMMatrix(getComputedStyle(document.querySelector('#space-track')).transform).m41,
      tab: document.querySelector('#space-preview .tab.active')?.dataset.id };
  })()`);
  if (offset.x !== 115 || Number(offset.tab) !== home.active) throw new Error(`Preview: ${JSON.stringify(offset)}`);
  await waitFor("back home", async () => {
    const s = await state();
    return s.space === home.space && s.active === home.active && s.tabs.length === home.tabs.length;
  });
  await ui.eval(`send('requestDeleteSpace', {space: ${created}}); true`);
  await waitFor("delete confirmation", async () => (await barOpen()) && await bar.eval("!!document.querySelector('#delete-space')"));
  await bar.eval("document.querySelector('#delete-space button[value=delete]').click(); true");
  await waitFor("deleted", async () => (await state()).spaces.length === home.spaces.length);
});

if (pid) await check("touching the left edge with the sidebar hidden slides it out, and it slides back", async () => {
  await ui.eval("send('toggleSidebar'); true");
  await waitFor("hidden", async () => (await state()).sidebar === "hidden");
  // A peek lasts only 300 ms if the actual cursor is elsewhere. Record its
  // arrival even when the PowerShell process takes longer than that to exit.
  await ui.eval(`window.sawPeek = false;
    window.onPeek = ({ data }) => { if (data.sidebar === "peek") window.sawPeek = true; };
    chrome.webview.addEventListener("message", onPeek); true`);
  try {
    // Simulate the mouse in the window's left margin without moving the real cursor.
    const { execFileSync } = await import("node:child_process");
    execFileSync("powershell", ["-NoProfile", "-Command", `
      Add-Type 'using System; using System.Runtime.InteropServices; public class M { [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l); }';
      $h = (Get-Process -Id ${Number(pid)}).MainWindowHandle;
      [M]::PostMessage($h, 0x200, 0, (300 -shl 16) -bor 2) | Out-Null`]);
    await waitFor("peek", () => ui.eval("sawPeek"));
    // The real cursor isn't over the sidebar, so it slides back by itself, once.
    await waitFor("slides back", async () => (await state()).sidebar === "hidden", 4000);
    await sleep(800);
    if ((await state()).sidebar !== "hidden") throw new Error("slid out again on its own");
  } finally {
    await ui.eval("chrome.webview.removeEventListener('message', onPeek); true");
    await ui.eval("send('toggleSidebar'); true");
    await waitFor("docked", async () => (await state()).sidebar === "docked");
  }
});

await check("with the sidebar hidden, Ctrl+T opens the command bar without sliding it out", async () => {
  await ui.eval("send('toggleSidebar'); true");
  await waitFor("hidden", async () => (await state()).sidebar === "hidden");
  await ui.eval("send('newTab'); true");
  await waitFor("command bar open", barOpen);
  if ((await state()).sidebar !== "hidden") throw new Error((await state()).sidebar);
  await bar.eval("query.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape'})); true");
  await waitFor("closed", barClosed);
  await ui.eval("send('toggleSidebar'); true");
  await waitFor("docked again", async () => (await state()).sidebar === "docked");
});

if (!skipFocusStealing) await check("maximize and restore update the window button", async () => {
  const buttonLabel = () => toolbar.eval("document.querySelector('#win-max')?.getAttribute('aria-label')");
  await ui.eval("send('maximize'); true");
  await waitFor("maximized", async () => (await state()).maximized);
  try {
    await waitFor("Restore button", async () => (await buttonLabel()) === "Restore");
  } finally {
    // Moving focus into a page used to swallow the restore command.
    await ui.eval("send('focusContent'); send('maximize'); true");
    await waitFor("restored", async () => !(await state()).maximized);
  }
  await waitFor("Maximize button", async () => (await buttonLabel()) === "Maximize");
});

// Briefly covers the whole screen.
if (!skipFocusStealing) await check("page fullscreen fills the screen and hides the sidebar", async () => {
  const page = (await targets()).find((t) => t.url === "https://example.org/" || t.url === "https://example.com/");
  const cdp = await Cdp.connect(page.webSocketDebuggerUrl);
  await ui.eval(`send('activate', {id: state.tabs.find(t => t.url === ${JSON.stringify(page.url)}).id}); true`);
  // Fullscreen needs a focused page (the test may run with the window in the background).
  await ui.eval("send('focusContent'); true");
  await waitFor("page focus", () => cdp.eval("document.hasFocus()"));
  await cdp.eval("document.documentElement.requestFullscreen().then(() => true)", true);
  await waitFor("full screen size", () => cdp.eval("innerWidth === screen.width && innerHeight === screen.height"));
  await waitFor("fullscreen state", async () => (await state()).fullscreen);
  await cdp.eval("document.exitFullscreen().then(() => true)");
  await waitFor("card again", () => cdp.eval("innerWidth < screen.width"));
  await waitFor("windowed state", async () => !(await state()).fullscreen);
  const other = await ui.eval("state.tabs.find(t => t.id !== state.active)?.id");
  if (!other) throw new Error("A second tab is needed to test switching away from fullscreen");
  await cdp.eval('document.body.appendChild(document.createElement("video")).requestFullscreen().then(() => true)', true);
  await waitFor("fullscreen video", async () => (await state()).fullscreen);
  await ui.eval(`send("activate", {id: ${other}}); true`);
  await waitFor("the video to leave fullscreen", () => cdp.eval("!document.fullscreenElement"));
  await waitFor("the other tab to stay active", () => ui.eval(`!state.fullscreen && state.active === ${other}`));
  await cdp.eval('document.querySelector("video").remove()');
  cdp.close();
});

await check("sidebar width can be dragged within limits", async () => {
  const backingWidth = await ui.eval("innerWidth");
  await ui.eval("send('sidebarWidth', {width: 1000}); true");
  await waitFor("clamped to max", () => ui.eval("sidebar.clientWidth === 420"));
  await ui.eval("send('sidebarWidth', {width: 10}); true");
  await waitFor("clamped to min", () => ui.eval("sidebar.clientWidth === 200"));
  await ui.eval("send('sidebarWidth', {width: 252}); true");
  await waitFor("back to default", () => ui.eval("sidebar.clientWidth === 252"));
  if (await ui.eval("innerWidth") !== backingWidth) throw new Error("Resizing the sidebar changed its WebView width");
});

// Leaves the page thinking the pointer is over the tab list, so it runs after the hover tests.
await check("dragging a tab with the mouse reorders it", async () => {
  // Synthetic input goes straight to the page; the real mouse isn't touched.
  const before = (await state()).tabs.map((t) => t.id);
  const rects = await ui.eval("[...document.querySelectorAll('.tab')].map(e => { const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })");
  const [x, y] = rects[rects.length - 1];
  const targetY = rects[0][1] - 5;
  const mouse = (type, y, buttons) =>
    ui.send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons, clickCount: 1 });
  await mouse("mousePressed", y, 1);
  for (let i = 1; i <= 10; i++) await mouse("mouseMoved", y + ((targetY - y) * i) / 10, 1);
  await mouse("mouseReleased", targetY, 0);
  const moved = before[before.length - 1];
  await waitFor("moved to the top", async () => (await state()).tabs[0].id === moved);
});

// Profiles (16): only real webviews can show cookies stay apart, so this is checked here.
await check("profiles keep cookies apart, and a temporary profile's are gone with its tabs", async () => {
  const s0 = await state();
  if (!s0.profileSupport?.on) throw new Error("this WebView2 runtime has no profiles");
  // A page in the main tab opens one (a main-profile popup), which then moves profile.
  const opener = (await targets()).find((t) => t.url === s0.tabs[0].url);
  const openFrom = async (target, url) => {
    const before = (await state()).tabs.map((t) => t.id);
    const cdp = await Cdp.connect(target.webSocketDebuggerUrl);
    await cdp.eval(`window.open('${url}'); true`, true);
    cdp.close();
    return waitFor(`tab for ${url}`, async () => (await state()).tabs.find((t) => !before.includes(t.id) && t.url === url && !t.loading));
  };
  const page = async (url, previous = []) => {
    const t = await waitFor(`page ${url}`, async () => (await targets()).find((t) => t.url === url && !previous.includes(t.id)));
    const cdp = await Cdp.connect(t.webSocketDebuggerUrl);
    // A newly created target can still be showing its initial document.
    await waitFor(`${url} loaded`, () => cdp.eval(`location.href === ${JSON.stringify(url)}
      && document.readyState === "complete" && window.origin === location.origin`));
    return cdp;
  };
  const move = async (tab, profile, name) => {
    const previous = (await targets()).filter((t) => t.url === tab.url).map((t) => t.id);
    await ui.eval(`send('activate', { id: ${tab.id} }); true`);
    await waitFor("profile tab visible", async () => (await state()).active === tab.id);
    await ui.eval(`send('openInProfile', { id: ${tab.id}, profile: ${JSON.stringify(profile)} }); true`);
    const moved = await waitFor("profile badge", async () => (await state()).tabs.find((t) => t.id === tab.id && t.profile && (!name || t.profile.name === name)));
    return { profile: moved.profile, view: await page(tab.url, previous) };
  };
  await ui.eval("send('newProfile', {name: 'E2E A'}); true");
  const a = await waitFor("profile made", async () => (await state()).profiles.find((p) => p.name === "E2E A"));
  const inA = await openFrom(opener, "https://example.org/?profileA");
  const { view: pageA } = await move(inA, a.id, "E2E A");
  await pageA.eval("document.cookie = 'who=A; max-age=600'; true");
  const inMain = await openFrom(opener, "https://example.org/?main");
  const pageMain = await page("https://example.org/?main");
  if ((await pageMain.eval("document.cookie")).includes("who=A")) throw new Error("main sees profile A's cookie");
  await pageMain.eval("document.cookie = 'who=main; max-age=600'; true");
  await pageA.eval("location.reload(); true");
  await sleep(1500);
  const pageA2 = await page("https://example.org/?profileA");
  if (!(await pageA2.eval("document.cookie")).includes("who=A") || (await pageA2.eval("document.cookie")).includes("who=main")) throw new Error("profile A's cookies mixed");
  // A popup from profile A's page stays in profile A.
  const pop = await openFrom(await waitFor("A target", async () => (await targets()).find((t) => t.url === "https://example.org/?profileA")), "https://example.org/?fromA");
  if (pop.profile?.name !== "E2E A") throw new Error("popup left its profile");
  // Temporary: its tabs share it; closing the last one drops it and its cookies.
  const temp = await openFrom(opener, "https://example.org/?temp");
  const { profile: tp, view: pageT } = await move(temp, "temporary");
  if ((await pageT.eval("document.cookie")).includes("who=")) throw new Error("a temporary profile starts signed out");
  await pageT.eval("document.cookie = 'who=T; max-age=600'; true");
  for (const c of [pageA, pageA2, pageMain, pageT]) c.close();
  for (const t of [temp, pop, inA, inMain]) await ui.eval(`send('closeTab', {id: ${t.id}}); true`);
  await waitFor("temporary profile gone", async () => !(await state()).profiles.some((p) => p.id === tp.id));
  const again = await openFrom(opener, "https://example.org/?temp2");
  const { view: pageT2 } = await move(again, "temporary");
  if ((await pageT2.eval("document.cookie")).includes("who=T")) throw new Error("the closed temporary profile's cookie survived");
  pageT2.close();
  await ui.eval(`send('closeTab', {id: ${again.id}}); send('deleteProfile', {profile: ${a.id}}); true`);
  await waitFor("profile deleted", async () => !(await state()).profiles.some((p) => p.id === a.id));
});

await check("closed webviews are gone from the process (targets)", async () => {
  await waitFor("one webview per open tab", async () => {
    const s = await state();
    const pages = (await targets()).filter((t) => !UI_PAGES.some((p) => t.url.startsWith(p)));
    if (pages.length !== s.tabs.filter((t) => !t.unloaded).length) {
      throw new Error(`${pages.length} page targets for ${s.tabs.length} tabs`);
    }
    return true;
  });
});

ui.close();
bar.close();
toolbars.forEach((t) => t.close());
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
