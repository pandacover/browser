// Native browser regression tests. Run with the path to a freshly built browser executable:
// node tests/browser-reliability.mjs <browser executable> [launches empty damaged spaces arc popups engine]
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, mkdtemp, readFile, readdir, realpath, rm, rmdir, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { Cdp, targets } from "./cdp.mjs";

const executable = process.argv[2] && resolve(process.argv[2]);
if (!executable) throw new Error("Pass the path to the browser executable.");
const checks = new Map([["launches", checkLaunches], ["empty", checkEmptySession], ["damaged", checkDamagedProfile]]);
if (process.platform === "win32") checks.set("spaces", checkSpaces).set("arc", checkArcImport).set("popups", checkPopups).set("engine", checkBrowserProcessRecovery);
const selected = process.argv.length > 3 ? process.argv.slice(3) : [...checks.keys()];
const unknown = selected.find((name) => !checks.has(name));
if (unknown) throw new Error(`Unknown test "${unknown}". Available tests: ${[...checks.keys()].join(", ")}.`);
const temporary = await realpath(tmpdir());
const root = await mkdtemp(join(temporary, "browser-reliability-"));
const children = new Set();
const fixture = createServer((request, response) => {
  response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
  response.end(`<!doctype html><title>${new URL(request.url, "http://localhost").pathname}</title>`);
});

async function listen(server) {
  await new Promise((accept, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", accept);
  });
  return server.address().port;
}

async function availablePort() {
  const probe = createServer();
  const port = await listen(probe);
  await new Promise((done) => probe.close(done));
  return port;
}

async function waitFor(description, predicate, timeout = 15_000) {
  const end = Date.now() + timeout;
  let lastError;
  do {
    try {
      const result = await predicate();
      if (result) return result;
    } catch (error) {
      lastError = error;
    }
    await sleep(100);
  } while (Date.now() < end);
  throw new Error(`Timed out waiting for ${description}`, { cause: lastError });
}

async function stop(child) {
  if (child.exitCode === null && child.signalCode === null && child.pid) child.kill();
  await child.finished;
}

function launch(profile, urls = [], debugPort, environment = {}) {
  const env = { ...process.env, ...environment, BROWSER_USER_DATA: profile };
  delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS;
  delete env.WEBVIEW2_USER_DATA_FOLDER;
  if (debugPort) env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = `--remote-debugging-port=${debugPort}`;
  const child = spawn(executable, urls, { cwd: dirname(executable), env, stdio: ["ignore", "ignore", "pipe"] });
  child.diagnostics = "";
  child.stderr.on("data", (data) => { child.diagnostics = (child.diagnostics + data).slice(-4000); });
  child.finished = new Promise((accept) => {
    child.once("exit", (code) => accept(code));
    child.once("error", (error) => {
      child.diagnostics += error.message;
      accept(1);
    });
  });
  children.add(child);
  return child;
}

const sessionPath = (profile) => join(profile, "session.json");
const readSession = async (profile) => JSON.parse(await readFile(sessionPath(profile), "utf8"));
const containsUrl = (session, url) => session.tabs.some((tab) => tab.url === url);
const savedProfile = { id: 7, name: "Work", store: "ba1390e11a3a4f30b01f6ecc510156af" };
function seedSession(tabs) {
  return {
    version: 2,
    space: 0,
    spaces: [{ name: "Research", profile: 7, active: tabs.length ? 0 : null }, { name: "Reading" }],
    profiles: [savedProfile],
    nextProfile: 7,
    tabs,
  };
}

async function profileWith(name, session) {
  const directory = join(root, name);
  await mkdir(directory);
  if (session !== undefined) {
    const raw = typeof session === "string" ? session : JSON.stringify(session);
    await writeFile(sessionPath(directory), raw);
  }
  return directory;
}

async function checkLaunches(base) {
  const kept = base + "/kept";
  const first = base + "/initial";
  const forwarded = base + "/forwarded";
  const profile = await profileWith("launches", seedSession([
    { url: kept, title: "Pinned", space: 0, profile: 7, pin: { url: kept, title: "Pinned" } },
  ]));
  const primary = launch(profile, [first]);
  try {
    const opened = await waitFor("the first URL in the saved session", async () => {
      const session = await readSession(profile);
      return containsUrl(session, first) && session;
    });
    assert.deepEqual(opened.spaces.map((space) => space.name), ["Research", "Reading"]);
    assert.equal(opened.profiles[0]?.id, savedProfile.id);
    if (process.platform === "win32") assert.equal(opened.tabs.find((tab) => tab.url === first)?.profile, savedProfile.id);
    assert.equal(opened.tabs.find((tab) => tab.url === kept)?.pin?.url, kept);

    const secondary = launch(profile, [forwarded]);
    const exit = await waitFor("the second browser to finish forwarding", async () =>
      secondary.exitCode !== null ? { code: secondary.exitCode } : null);
    assert.equal(exit.code, 0, secondary.diagnostics);
    const merged = await waitFor("the forwarded URL in the primary session", async () => {
      const session = await readSession(profile);
      return containsUrl(session, forwarded) && session;
    });
    assert.equal(primary.exitCode, null);
    assert.ok(containsUrl(merged, kept) && containsUrl(merged, first));
    console.log("ok   URL launch restores the session and forwards further launches");
  } finally {
    await stop(primary);
  }

  // There have been multiple successful writes. Damage the latest snapshot and
  // check that restarting restores a usable older one.
  const resumedUrl = base + "/resumed";
  await writeFile(sessionPath(profile), '{"version":2,"tabs":[');
  const resumed = launch(profile, [resumedUrl]);
  try {
    const recovered = await waitFor("the recovered browser session", async () => {
      const session = await readSession(profile);
      return containsUrl(session, resumedUrl) && session;
    });
    assert.ok(containsUrl(recovered, kept), "the last-known-good snapshot retains the pinned tab");
    assert.equal(recovered.profiles[0]?.id, savedProfile.id);
    console.log("ok   a corrupt latest snapshot falls back to the last good session");
  } finally {
    await stop(resumed);
  }
}

async function checkEmptySession() {
  const profile = await profileWith("empty", seedSession([]));
  const browser = launch(profile);
  try {
    const restored = await waitFor("a default tab in the restored session", async () => {
      const session = await readSession(profile);
      return session.tabs.length && session;
    });
    assert.deepEqual(restored.spaces.map((space) => space.name), ["Research", "Reading"]);
    assert.equal(restored.profiles[0]?.id, savedProfile.id);
    console.log("ok   restoring an empty session retains spaces and profiles");
  } finally {
    await stop(browser);
  }
}

async function preserved(profile, filename, contents) {
  const files = await readdir(profile, { withFileTypes: true });
  for (const file of files) {
    if (!file.isFile() || !file.name.startsWith(filename + ".")) continue;
    if (await readFile(join(profile, file.name), "utf8") === contents) return true;
  }
  return false;
}

async function checkDamagedProfile(base) {
  const session = '{"version":2,"spaces":[{"name":"Recover this space"}],"tabs":';
  const library = '{"version":1,"history":[';
  const profile = await profileWith("damaged", session);
  await writeFile(join(profile, "library.json"), library);
  const browser = launch(profile, [base + "/new-history"]);
  try {
    await waitFor("a preserved copy of the damaged session", () => preserved(profile, "session.json", session));
    await waitFor("a preserved copy of the damaged library", () => preserved(profile, "library.json", library));
    console.log("ok   damaged session and library files are preserved for recovery");
  } finally {
    await stop(browser);
  }
}

async function checkSpaces(base) {
  const port = await availablePort();
  const url = base + "/space";
  const seed = seedSession([{ url, space: 0, profile: 7 }, { url, space: 1, profile: 7 }]);
  seed.spaces[1].profile = 7; // A pre-isolation Arc import.
  const profile = await profileWith("spaces", seed);
  const login = { kind: "login", site: "example.test", origins: ["https://example.test"] };
  await writeFile(join(profile, "vault.json"), JSON.stringify([
    { ...login, id: "work", username: "work", profile: 7 },
    { ...login, id: "legacy", username: "older" },
  ]));
  const browser = launch(profile, [], port);
  const clients = [];
  const connect = async (url, exclude = []) => {
    const target = await waitFor(url, async () => (await targets(port)).find(t => t.url === url && !exclude.includes(t.id)));
    const page = await Cdp.connect(target.webSocketDebuggerUrl);
    clients.push(page);
    await waitFor("loaded " + url, () => page.eval(`location.href === ${JSON.stringify(url)} && document.readyState === "complete"`));
    return Object.assign(page, { targetId: target.id });
  };
  try {
    const ui = await connect("https://browser.ui/chrome.html");
    const send = (cmd, detail = {}) => ui.eval(`send(${JSON.stringify(cmd)}, ${JSON.stringify(detail)}); true`);
    const state = () => ui.eval("state");
    const home = await waitFor("two migrated spaces", async () => (await state()).spaces.length === 2 && state());
    const other = home.spaces[1];
    assert.ok(other.profile && other.profile !== 7);
    const first = await connect(url);
    await first.eval('document.cookie = "account=first; Path=/"; localStorage.account = "first"');
    await send("switchSpace", { space: other.id });
    const second = await connect(url, [first.targetId]);
    assert.deepEqual(await second.eval('[document.cookie, localStorage.getItem("account")]'), ["", null]);
    await second.eval('document.cookie = "account=second; Path=/"; localStorage.account = "second"');
    assert.deepEqual(await first.eval('[document.cookie, localStorage.account]'), ["account=first", "first"]);
    await send("search");
    const bar = await connect("https://browser.ui/command.html");
    await waitFor("space-local tab list", () => bar.eval("commandOpen && !items.some(item => item.kind === 'tab')"));
    assert.equal(await bar.eval("activeId"), (await state()).active);
    await bar.eval(`send("switchTab", {id: ${home.active}}); true`);
    await waitFor("closed picker", () => bar.eval("!commandOpen"));
    assert.equal((await state()).space, other.id);
    const moved = (await state()).active;
    await send("moveToSpace", { id: moved, space: home.space });
    await waitFor("replacement tab", async () => (await state()).tabs[0]?.newTab);
    const newTab = await connect("https://browser.ui/newtab.html");
    const pageTint = async () => {
      const [background, box] = await newTab.eval(`[document.body, document.querySelector("#ask-box")]
        .map(el => getComputedStyle(el).backgroundColor)`);
      const { surfaceColor, chromeColor } = await state();
      if (box !== surfaceColor || !background.startsWith("rgb(")) return;
      const channels = value => value.match(/\d+/g).map(Number);
      const rgb = channels(background);
      if (new Set(rgb).size > 1 && rgb.every((value, i) => value < channels(chromeColor)[i])) return background;
    };
    const originalTint = await waitFor("new tab darker than the toolbar and search box", pageTint);
    await send("spaceColor", { space: other.id, color: home.colors.find(color => !home.spaces.some(space => space.color === color)) });
    const changedTint = await waitFor("new tab recolors in place", async () => {
      const color = await pageTint();
      return color !== originalTint && color;
    });
    await send("openBrowserSettings");
    const settings = await connect("https://browser.ui/settings.html");
    await settings.eval('document.querySelector("#passwords-tab").click()');
    await waitFor("password import destination", () => settings.eval('document.querySelector("#password-space").textContent === "Reading"'));
    await settings.eval('document.querySelector("[data-command=managePasswords]").click()');
    const library = await connect("https://browser.ui/library.html");
    await waitFor("space password list", () => library.eval('document.querySelector("#empty").innerText.includes("No passwords saved")'));
    await library.eval('document.querySelector("#unassigned").click()');
    await waitFor("legacy login", () => library.eval('document.querySelector(".username")?.textContent === "older"'));
    assert.equal(await library.eval('document.querySelectorAll(".entry").length'), 1);
    await library.eval('document.querySelector("[data-control=assign]").click()');
    await waitFor("assigned login", async () => {
      const logins = JSON.parse(await readFile(join(profile, "vault.json"), "utf8"));
      return logins.find(entry => entry.id === "legacy")?.profile === other.profile;
    });
    await library.eval('document.querySelector("#this-space").click()');
    await waitFor("login in the destination", () => library.eval('document.querySelector(".username")?.textContent === "older"'));
    await send("switchSpace", { space: home.space });
    await waitFor("original space", async () => (await state()).space === home.space);
    assert.equal(await newTab.eval("getComputedStyle(document.body).backgroundColor"), changedTint);
    await send("activate", { id: moved });
    const reloaded = await connect(url, [first.targetId, second.targetId]);
    assert.deepEqual(await reloaded.eval('[document.cookie, localStorage.account]'), ["account=first", "first"]);
    await send("openLibrary");
    const homeLibrary = await connect("https://browser.ui/library.html", [library.targetId]);
    await homeLibrary.eval('document.querySelector("[data-section=passwords]").click()');
    await waitFor("original login", () => homeLibrary.eval('document.querySelector(".username")?.textContent === "work"'));
    assert.equal(await homeLibrary.eval('document.querySelectorAll(".entry").length'), 1);
    assert.equal((await state()).space, home.space);
    await send("newSpace");
    const added = await waitFor("new space", async () => (await state()).spaces[2]);
    assert.ok(added.profile && !home.spaces.some(s => s.profile === added.profile));
    await ui.eval('document.querySelector("#space-selector").click(); document.querySelector(".space-choice:has(.checked) .space-delete").click()');
    await waitFor("space dialog in the floating window", async () => (await state()).commandBar
      && bar.eval('!!document.querySelector("#delete-space button[value=delete]")'));
    assert.equal(await ui.eval('!!document.querySelector("#delete-space")'), false);
    assert.equal((await state()).spaces.length, 3);
    await bar.eval(`send("confirmDeleteSpace", { space: ${home.space} }); true`);
    await bar.eval('document.querySelector("#delete-space button[value=delete]").click()');
    await waitFor("confirmed deletion", async () => (await state()).spaces.length === 2);
    const saved = await waitFor("persistent isolation", async () => {
      const s = await readSession(profile);
      return s.spaces.length === 2 && s.tabs.filter(t => t.url === url && t.space === 0).length === 2 && s;
    });
    assert.equal(saved.spaces[1].profile, other.profile);
    assert.ok(saved.tabs.every(t => t.profile === saved.spaces[t.space].profile));
    console.log("ok   space cookies, storage, moved tabs, Library, search and deletion stay isolated");
  } catch (error) {
    if (browser.diagnostics) console.error(browser.diagnostics);
    throw error;
  } finally {
    for (const client of clients) client.close();
    await stop(browser);
  }
}

async function checkArcImport() {
  const appData = join(root, "arc-data");
  const arc = join(appData, "Arc");
  const defaultArc = join(arc, "User Data", "Default");
  const favorite = "https://pin.example/pin-0";
  const previous = seedSession([{ url: favorite, space: 2, pin: { url: favorite } }]);
  previous.spaces[0].active = null;
  previous.spaces.push(
    { name: "Arc Favorites", arcSource: "favorites:Default:favorites", active: 0 },
    { name: "Arc personal", arcSource: "space:personal" },
  );
  const profile = await profileWith("arc-import", previous);
  const library = join(profile, "library.json");
  // An existing directory at the snapshot path fails writes without changing
  // permissions or modifying any real profile.
  await mkdir(library);
  await mkdir(defaultArc, { recursive: true });
  const pinned = Array.from({ length: 520 }, (_, i) => `pin-${i}`);
  const sidebar = { sidebar: { containers: [{ global: {} }, {
    topAppsContainerIDs: [{ default: {} }, "favorites"],
    spaces: ["fixture", { title: "Arc fixture", newContainerIDs: [{ pinned: {} }, "pins"] }, "personal", { title: "Arc personal" }],
    items: ["favorites", { childrenIds: ["pin-0"] }, "pins", { childrenIds: pinned }, ...pinned.flatMap((id) => [
      id, { data: { tab: { savedURL: `https://pin.example/${id}` } } },
    ])],
  }] } };
  const bookmark = { name: "Saved", url: "https://saved.example/" };
  await writeFile(join(arc, "StorableSidebar.json"), JSON.stringify(sidebar));
  await writeFile(join(defaultArc, "Bookmarks"), JSON.stringify({ roots: { bookmark_bar: { children: [bookmark] } } }));
  const port = await availablePort();
  const settingsUrl = "https://browser.ui/settings.html";
  const browser = launch(profile, [settingsUrl], port, { LOCALAPPDATA: appData });
  let settings;
  try {
    const target = await waitFor("the Settings tab", async () => (await targets(port)).find((page) => page.url === settingsUrl));
    settings = await Cdp.connect(target.webSocketDebuggerUrl);
    await waitFor("Settings categories", () => settings.eval('!!document.querySelector("#import-tab")'));
    await settings.eval('document.querySelector("#import-tab").click()');
    const button = 'document.querySelector("[data-command=importInstalledArc]")';
    await waitFor("the Arc import control", () => settings.eval(`!!${button} && !${button}.disabled`));
    await settings.eval(`${button}.click()`, true);
    await waitFor("the Arc import summary", () => settings.eval('document.querySelector("#arc-status").textContent.includes("521 tabs")'));
    const imported = await waitFor("all imported pins to save", async () => {
      const session = await readSession(profile);
      return session.tabs.filter((tab) => tab.pin).length === pinned.length + 1
        && !session.spaces.some((space) => space.name === "Arc Favorites") && session;
    });
    assert.equal(imported.spaces.filter((space) => space.name === "Arc fixture").length, 1);
    assert.equal(new Set(imported.spaces.map(space => space.profile)).size, imported.spaces.length);
    assert.ok(imported.tabs.every(tab => tab.profile === imported.spaces[tab.space].profile));
    assert.deepEqual(imported.tabs.filter((tab) => tab.pin?.url === favorite).map((tab) => imported.spaces[tab.space].name).sort(),
      ["Arc fixture", "Arc personal"]);
    await waitFor("a visible library save error", () => settings.eval(`
      !document.querySelector("#storage-error").hidden &&
      document.querySelector("#storage-error").textContent.includes("library.json")
    `));
    await rmdir(library);
    await waitFor("the library writer to retry", async () =>
      JSON.parse(await readFile(library, "utf8")).bookmarks.some((page) => page.url === bookmark.url));
    await waitFor("the storage error to clear", () => settings.eval('document.querySelector("#storage-error").hidden'));
    await settings.eval(`${button}.click()`, true);
    await waitFor("the reimport to keep the previous space", () =>
      settings.eval('document.querySelector("#arc-status").textContent.includes("Kept 2 previously imported spaces.")'));
    assert.equal((await readSession(profile)).tabs.filter((tab) => tab.pin).length, pinned.length + 1);
    console.log("ok   Arc import saves in batches, reports and retries failures, and keeps reimports idempotent");
  } finally {
    settings?.close();
    await stop(browser);
  }
}

async function checkPopups(base) {
  const port = await availablePort();
  const profile = await profileWith("popups", seedSession([]));
  const url = base + "/opener";
  const childUrl = base + "/popup";
  const browser = launch(profile, [url], port);
  let opener;
  let popup;
  try {
    const openerTarget = await waitFor("the opener page", async () => (await targets(port)).find((target) => target.url === url));
    opener = await Cdp.connect(openerTarget.webSocketDebuggerUrl);
    await waitFor("the opener document to load", () => opener.eval('document.title === "/opener"'));
    assert.equal(await opener.eval(`
      document.cookie = "popup_profile=work; Path=/";
      window.addEventListener("message", (event) => { window.popupMessage = event.data; });
      window.popup = window.open(${JSON.stringify(childUrl)}, "browser-test-popup", "width=420,height=320");
      !!window.popup;
    `, true), true, "window.open must return a window handle");

    const popupTarget = await waitFor("the popup page", async () => (await targets(port)).find((target) => target.url === childUrl));
    popup = await Cdp.connect(popupTarget.webSocketDebuggerUrl);
    await waitFor("the popup document to load", () => popup.eval('document.title === "/popup"'));
    assert.equal(await popup.eval('document.cookie.includes("popup_profile=work")'), true);
    assert.equal(await popup.eval(`!!window.opener && (window.opener.postMessage("popup-ready", location.origin), true)`), true);
    await waitFor("the popup's postMessage", () => opener.eval('window.popupMessage === "popup-ready"'));
    const opened = await waitFor("the popup to be kept as a browser tab", async () =>
      (await readSession(profile)).tabs.find((tab) => tab.url === childUrl));
    assert.equal(opened.profile, savedProfile.id);
    await popup.eval("window.close()").catch(() => {});
    await waitFor("window.close to remove the popup", async () =>
      !(await targets(port)).some((target) => target.id === popupTarget.id));

    assert.equal(await opener.eval(`
      (() => {
        const blank = window.open("about:blank", "_blank", "popup");
        if (!blank) return false;
        blank.document.title = "Synchronous access";
        const ok = blank.opener === window && blank.document.title === "Synchronous access";
        blank.close();
        return ok;
      })()
    `, true), true, "a same-origin blank popup must be accessible immediately");

    const ordinary = base + "/ordinary-tab";
    await opener.eval(`
      (() => {
        const link = document.createElement("a");
        link.href = ${JSON.stringify(ordinary)};
        link.target = "_blank";
        link.rel = "noopener";
        document.body.append(link);
        link.click();
      })()
    `, true);
    const ordinaryTarget = await waitFor("a normal target=_blank tab", async () =>
      (await targets(port)).find((target) => target.url === ordinary));
    const tab = await Cdp.connect(ordinaryTarget.webSocketDebuggerUrl);
    try {
      assert.equal(await tab.eval("window.opener === null"), true);
    } finally {
      tab.close();
    }
    console.log("ok   native popups retain their opener, close, and preserve noopener links");
  } catch (error) {
    if (browser.diagnostics) console.error(browser.diagnostics);
    throw error;
  } finally {
    popup?.close();
    opener?.close();
    await stop(browser);
  }
}

async function checkBrowserProcessRecovery(base) {
  const port = await availablePort();
  const profile = await profileWith("engine-recovery");
  const url = base + "/after-engine-restart";
  const browser = launch(profile, [url], port);
  const debugSocket = async () => {
    const response = await fetch(`http://127.0.0.1:${port}/json/version`, { signal: AbortSignal.timeout(1000) });
    return (await response.json()).webSocketDebuggerUrl;
  };
  try {
    await waitFor("the page before engine restart", async () => (await targets(port)).some((target) => target.url === url));
    const original = await debugSocket();
    const engine = await Cdp.connect(original);
    try {
      engine.send("Browser.crash").catch(() => {});
      await waitFor("a replacement engine", async () => {
        const socket = await debugSocket();
        return socket && socket !== original;
      }, 25_000);
    } finally {
      engine.close();
    }

    const restored = await waitFor("the visible tab in the replacement engine", async () =>
      (await targets(port)).find((target) => target.url === url));
    const page = await Cdp.connect(restored.webSocketDebuggerUrl);
    try {
      await waitFor("the recovered page to load", () => page.eval('document.title === "/after-engine-restart"'));
      page.send("Page.crash").catch(() => {});
      await waitFor("a toolbar Retry action after renderer exit", async () => {
        for (const target of await targets(port)) {
          if (target.url !== "https://browser.ui/toolbar.html") continue;
          const toolbar = await Cdp.connect(target.webSocketDebuggerUrl);
          try {
            const clicked = await toolbar.eval(`
              (() => {
                const retry = document.querySelector("#retry-page");
                if (!retry || retry.hidden) return false;
                retry.click();
                return true;
              })()
            `);
            if (clicked) return true;
          } finally {
            toolbar.close();
          }
        }
        return false;
      });
    } finally {
      page.close();
    }
    await waitFor("the page to load after Retry", async () => {
      const retried = (await targets(port)).find((target) => target.url === url);
      if (!retried) return false;
      const tab = await Cdp.connect(retried.webSocketDebuggerUrl);
      try {
        return await tab.eval('document.title === "/after-engine-restart"');
      } finally {
        tab.close();
      }
    });
    assert.equal(browser.exitCode, null);
    console.log("ok   WebView2 recovers the active page after shared-process exit and renderer Retry");
  } catch (error) {
    if (browser.diagnostics) console.error(browser.diagnostics);
    throw error;
  } finally {
    await stop(browser);
  }
}

try {
  const port = await listen(fixture);
  const base = `http://127.0.0.1:${port}`;
  for (const name of selected) {
    try {
      await checks.get(name)(base);
    } catch (error) {
      process.exitCode = 1;
      console.error(error);
    }
  }
} finally {
  fixture.closeAllConnections();
  await new Promise((done) => fixture.close(done));
  await Promise.all([...children].map(stop));
  if (dirname(await realpath(root)) === temporary) await rm(root, { force: true, recursive: true, maxRetries: 8 });
}
