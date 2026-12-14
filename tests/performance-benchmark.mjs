// Windows only. Run with Node 22+ and a release build, see docs/performance-benchmark.md.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { parseArgs } from "node:util";
import { Cdp, targets } from "./cdp.mjs";

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    runs: { type: "string", default: "5" },
    modes: { type: "string", default: "control,saver" },
    scenarios: { type: "string", default: "normal,network,cpu,combined" },
    history: { type: "boolean" },
    out: { type: "string" },
  },
});
const modes = values.history ? ["control"] : values.modes.split(",");
const scenarios = values.history ? ["history"] : values.scenarios.split(",");
const runs = Number(values.runs);
const settings = {
  control: {},
  saver: { dataSaver: true },
  ads: { blockAds: true },
  trackers: { blockTrackers: true },
  media: { deferMedia: true },
  autoplay: { preventAutoplay: true },
  exception: { dataSaver: true, exceptions: ["127.0.0.1"] },
};
const profiles = {
  normal: { cpu: 1, latency: 0 },
  network: { cpu: 1, latency: 150 },
  cpu: { cpu: 4, latency: 0 },
  combined: { cpu: 4, latency: 150 },
};
assert.equal(process.platform, "win32", "Run with Windows Node and WebView2");
assert.equal(positionals.length, 1, "Pass the path to browser.exe");
assert.ok(Number.isSafeInteger(runs) && runs > 0, "--runs must be a positive integer");
for (const mode of modes) assert.ok(Object.hasOwn(settings, mode), "Unknown mode " + mode);
if (!values.history) for (const scenario of scenarios) assert.ok(Object.hasOwn(profiles, scenario), "Unknown scenario " + scenario);
const executable = resolve(positionals[0]);
const round = n => Math.round(n * 10) / 10;
const results = [];
const launches = [];

async function waitFor(name, poll) {
  const end = Date.now() + 25_000;
  let cause;
  do {
    try {
      const value = await poll();
      if (value) return value;
    } catch (e) {
      cause = e; // A navigation temporarily destroys the execution context.
    }
    await sleep(25);
  } while (Date.now() < end);
  throw new Error("Timed out waiting for " + name, { cause });
}

async function listen(server) {
  await new Promise((ok, fail) => server.once("error", fail).listen(0, "127.0.0.1", ok));
  return server.address().port;
}

// Identical article for all modes. The hero, a result list and a real interaction
// are essential. The third-party fixtures and below-the-fold photos are optional.
function article(id, port) {
  return `<!doctype html><meta charset="utf-8"><title>Results</title><link rel=icon href="data:,">
  <style>body{font:18px system-ui} button{font:inherit} #photos{margin-top:9000px}</style>
  <script>
    window.metrics = {lcpMs:0, blockingMs:0, eventMs:null};
    function observe(type, consume) {
      new PerformanceObserver(list => list.getEntries().forEach(consume))
        .observe({type, buffered:true, ...(type === "event" ? {durationThreshold:16} : {})});
    }
    observe("largest-contentful-paint", e => metrics.lcpMs = e.startTime);
    observe("longtask", e => metrics.blockingMs += Math.max(0,e.duration-50));
    observe("event", e => {
      if (e.interactionId) metrics.eventMs = Math.max(metrics.eventMs || 0, e.duration);
    });
  </script>
  <h1>Search results for mountain trails</h1>
  <button>Show more results</button>
  <p><img fetchpriority=high id="hero" width=460 height=140 src="/${id}/hero.svg" alt="Landscape"></p>
  <section></section><div id="photos"></div><video muted autoplay preload="auto"></video>
  <script>
    const list = document.querySelector("section");
    function render(start, count) {
      const fragment = document.createDocumentFragment();
      for (let i = start; i < start + count; i++) {
        const p = document.createElement("p");
        p.textContent = "Result " + i + " — Trail conditions and route details for the national park.";
        fragment.append(p);
      }
      list.append(fragment);
    }
    render(0, 220);
    metrics.resultsMs = performance.now();
    document.querySelector("button").onclick = e => {
      render(220, 200);
      e.target.textContent = "All results";
      requestAnimationFrame(() => requestAnimationFrame(() => metrics.clickFrameMs = performance.now()-e.timeStamp));
    };
    for (let i=0; i<7; i++) {
      const img = document.createElement("img");
      img.width = 460;
      img.height = 140;
      photos.append(img);
      // The gallery populates the sources after mounting the image slots.
      queueMicrotask(() => { img.src = "/${id}/photo-" + i + ".svg"; });
    }
  </script>
  <img loading=eager width=1 height=1 src="http://ads.doubleclick.net:${port}/${id}/ad.svg">
  <img loading=eager width=1 height=1 src="http://stats.scorecardresearch.com:${port}/${id}/tracker.svg">`;
}

const image = '<svg xmlns="http://www.w3.org/2000/svg" width="460" height="140"><path fill="#294" d="M0 0h460v140H0z"/></svg>';
const payload = (kilobytes) => image.padEnd(1024 * kilobytes, " ");
const bodies = { hero: payload(32), photo: payload(42), ad: payload(96), tracker: payload(24) };
const served = new Map();
const server = createServer((req, res) => {
  // Also acts as a closed loopback HTTP proxy for the two synthetic third-party
  // requests. It only ever serves fixture content and never forwards requests.
  const path = new URL(req.url, "http://localhost").pathname;
  const [, id, name] = path.split("/");
  if (!name) return res.end('<!doctype html><title>Ready</title><link rel=icon href="data:,">Ready');
  const asset = name.split(/[.-]/)[0];
  const page = asset === "results";
  const body = page ? article(id, server.address().port) : bodies[asset];
  if (typeof body !== "string" || !served.has(id)) return res.writeHead(404).end();
  const data = served.get(id);
  data[asset]++;
  data.bodyBytes += Buffer.byteLength(body);
  res.writeHead(200, {
    "Content-Type": page ? "text/html;charset=utf-8" : "image/svg+xml",
    "Cache-Control": page ? "no-store" : "public, max-age=3600",
    "Timing-Allow-Origin": "*",
  });
  res.end(body);
});
server.on("connect", (_, socket) => socket.destroy());

async function throttle(cdp, { cpu, latency }) {
  await cdp.send("Emulation.setCPUThrottlingRate", { rate: cpu });
  await cdp.send("Network.emulateNetworkConditions", {
    offline: false, latency,
    downloadThroughput: latency ? 200_000 : -1,
    uploadThroughput: latency ? 96_000 : -1,
  });
}

async function switchTo(sidebar, incoming, outgoing, id) {
  await waitFor("outgoing tab visible and incoming tab hidden", async () =>
    await outgoing.eval("!document.hidden") && await incoming.eval("document.hidden"));
  await incoming.eval(`window.readyAt = 0;
    document.addEventListener("visibilitychange", () => {
      requestAnimationFrame(() => requestAnimationFrame(() => readyAt = performance.timeOrigin + performance.now()));
    }, {once:true}); true`);
  const start = await sidebar.eval(`(() => {
    const start = performance.timeOrigin + performance.now();
    send("activate", {id:${id}});
    return start;
  })()`);
  const end = await waitFor("incoming tab painted", () => incoming.eval("readyAt"));
  await waitFor("outgoing tab hidden", () => outgoing.eval("document.hidden"));
  return round(end - start);
}

async function rendererMetrics(page) {
  const { metrics } = await page.send("Performance.getMetrics");
  return Object.fromEntries(metrics.map(({ name, value }) => [name, value]));
}

async function measure({ page, sidebar, second, activeId, secondId, base }, mode, scenario, run, cache) {
  const id = String(Math.floor(results.length / 2)).padStart(6, "0");
  const url = base + "/" + id + "/results?visit=" + cache;
  const requests = { results: 0, hero: 0, photo: 0, ad: 0, tracker: 0, bodyBytes: 0 };
  served.set(id, requests);
  const before = await rendererMetrics(page);
  await sidebar.eval(`send("navigate", {url:${JSON.stringify(url)}}); true`);
  const point = await waitFor("loaded article, text and hero", () => page.eval(`(() => {
    if (location.href !== ${JSON.stringify(url)} || !performance.getEntriesByType("navigation")[0]?.loadEventEnd
      || !window.metrics?.lcpMs || !document.querySelector("#hero")?.naturalWidth) return false;
    const b = document.querySelector("button").getBoundingClientRect();
    return {x:b.left+8,y:b.top+8};
  })()`));
  for (const type of ["mousePressed", "mouseReleased"]) {
    await page.send("Input.dispatchMouseEvent", { type, ...point, button: "left", clickCount: 1 });
  }
  await waitFor("interaction frame", () => page.eval("metrics.clickFrameMs"));
  await sleep(100); // Give the event timing observer and any trailing resource entries a turn.
  const timings = await page.eval(`(() => {
    const nav = performance.getEntriesByType("navigation")[0];
    const resources = performance.getEntriesByType("resource");
    return {
      ...metrics,
      ttfbMs: nav.responseStart,
      domMs: nav.domContentLoadedEventEnd,
      fcpMs: performance.getEntriesByName("first-contentful-paint")[0].startTime,
      loadMs: nav.loadEventEnd,
      transferBytes: resources.reduce((sum, r) => sum + r.transferSize, nav.transferSize),
      cacheHits: resources.filter(r => r.encodedBodySize && !r.transferSize).length,
    };
  })()`);
  for (const [k, v] of Object.entries(timings)) if (v !== null) timings[k] = round(v);
  const after = await rendererMetrics(page);
  const taskMs = after.TaskDuration >= before.TaskDuration ? round(1000 * (after.TaskDuration - before.TaskDuration)) : null;
  const recorded = { ...requests };
  assert.equal(recorded.results, 1, "A new document is required for each visit");
  assert.equal(recorded.hero, cache === "cold" ? 1 : 0, "The hero should load once, then hit cache");
  if (cache === "cold") {
    assert.equal(recorded.ad, ["saver", "ads"].includes(mode) ? 0 : 1, mode + " ad requests");
    assert.equal(recorded.tracker, ["saver", "trackers"].includes(mode) ? 0 : 1, mode + " tracker requests");
    assert.equal(recorded.photo, ["saver", "media"].includes(mode) ? 0 : 7, mode + " offscreen gallery");
    const media = await page.eval(`(() => {
      const v = document.querySelector("video");
      return [v.autoplay, v.preload];
    })()`);
    assert.equal(media[0], !["saver", "autoplay"].includes(mode), mode + " autoplay");
    assert.equal(media[1], ["saver", "media"].includes(mode) ? "none" : "auto", mode + " preload");
  }
  await switchTo(sidebar, second, page, secondId);
  const switchMs = await switchTo(sidebar, page, second, activeId);
  if (cache === "warm" && run === 1 && ["saver", "media"].includes(mode)) {
    // Check deferred content separately, outside the timed interval and after the warm visit.
    await page.eval("document.querySelector('#photos').scrollIntoView(); true");
    await waitFor("gallery visible after scrolling", () => page.eval("[...document.querySelectorAll('#photos img')].every(i => i.naturalWidth > 0)"));
  }
  const sample = { mode, scenario, run, cache, ...timings, switchMs, taskMs, heapBytes: after.JSHeapUsedSize, ...recorded };
  results.push(sample);
  console.log([mode, scenario, run, cache].join(" "), "load", timings.loadMs, "ms, LCP", timings.lcpMs,
    "ms, body", recorded.bodyBytes, "bytes, photos/ads/trackers", recorded.photo, recorded.ad, recorded.tracker);
}

async function seedLibrary(profile) {
  const now = Math.floor(Date.now() / 1000);
  const history = Array.from({ length: 10_000 }, (_, i) => ({
    url: `https://site${i % 150}.example/trails/route-${String(i).padStart(5, "0")}`,
    title: `Hiking guide ${i} • Weather, trail conditions and trip planning`,
    visits: 1 + i % 10, last: now - i * 100,
  }));
  const bookmarks = history.filter((_, i) => i % 50 === 0);
  await writeFile(join(profile, "library.json"), JSON.stringify({ version: 1, history, bookmarks }));
}

// Exercise the real command host with no CDP traffic between requests. Measure
// the bridge, lookup and response together, excluding input debounce and paint.
async function measureHistory(sidebar, bar, retries = 2) {
  await waitFor("startup tabs loaded", () => sidebar.eval("state.tabs.length >= 2 && state.tabs.every(t => !t.loading)"));
  await sleep(250); // Avoid taking focus while the startup tab's view is being created.
  await sidebar.eval('send("newTab"); true');
  await waitFor("command bar", () => bar.eval("window.commandOpen"));
  const samples = await bar.eval(`(async () => {
    const host = window.chrome.webview;
    let seq = 1000000;
    function lookup(text) {
      return new Promise((resolve, reject) => {
        const timeout = setTimeout(() => {
          host.removeEventListener("message", reply);
          reject(new Error("No suggestion response for " + text));
        }, 3000);
        function reply({ data }) {
          if (data.type === "closed") {
            clearTimeout(timeout);
            host.removeEventListener("message", reply);
            return reject(new Error("Command bar closed"));
          }
          if (data.type !== "suggestions" || data.seq !== seq) return;
          const ms = Math.round((performance.now() - start) * 10) / 10;
          clearTimeout(timeout);
          host.removeEventListener("message", reply);
          if (!data.items.length || data.items.some(item => !item.url.includes(text))) return reject(new Error("Wrong matches for " + text));
          resolve({ ms, urls: data.items.map(item => item.url) });
        }
        host.addEventListener("message", reply);
        const start = performance.now();
        host.postMessage(JSON.stringify({ cmd: "query", text, seq: ++seq }));
      });
    }
    const samples = [];
    for (let i = 0; i < ${runs} + 5; i++) {
      const query = "route-" + String(i % 99).padStart(3, "0");
      const first = await lookup(query);
      const longer = await lookup(query + "0");
      const back = await lookup(query);
      const repeat = await lookup(query);
      if ([back, repeat].some(r => r.urls.join() !== first.urls.join())) throw new Error("Results changed");
      if (i >= 5) samples.push({ firstMs:first.ms, extendedMs:longer.ms, backspaceMs:back.ms, repeatMs:repeat.ms });
    }
    return samples;
  })()`).catch(error => {
    if (!retries || !error.message.includes("Command bar closed")) throw error;
    console.warn("Window lost focus. Discarding the interrupted history run.");
    return null;
  });
  if (!samples) return measureHistory(sidebar, bar, retries - 1);
  samples.forEach((sample, i) => results.push({ mode: "control", scenario: "history", run: i+1, cache: "mixed", ...sample }));
}

// Observe the renderer through repeated native toggles without reading the
// desktop. This catches intermediate layouts, not a compositor-only flash.
async function checkSidebar({ page, sidebar }) {
  await throttle(page, profiles.normal);
  const initial = await page.eval(`(() => {
    window.sidebarFrames = [];
    addEventListener("resize", () => sidebarFrames.push(innerWidth));
    return innerWidth;
  })()`);
  let expanded;
  for (let i = 0; i < 12; i++) {
    await sidebar.eval('send("toggleSidebar"); true');
    const size = await waitFor("sidebar layout", async () => {
      const w = await page.eval("innerWidth");
      return (i % 2 ? w === initial : w > initial) && w;
    });
    if (!i) expanded = size;
    assert.equal(size, i % 2 ? initial : expanded);
    await page.eval("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))");
  }
  const widths = await page.eval("sidebarFrames");
  assert.ok(widths.length > 0 && widths.every(w => w === initial || w === expanded), "Unexpected intermediate page width " + widths);
  console.log("Sidebar toggle widths", widths);
  return widths;
}

async function launch(mode, base, port) {
  const profile = await mkdtemp(join(tmpdir(), "browser-benchmark-"));
  const connections = [];
  let child;
  try {
    if (values.history) await seedLibrary(profile);
    await writeFile(join(profile, "session.json"), JSON.stringify({
      version: 2, space: 0, spaces: [{ name: "Benchmark" }], tabs: [], performance: settings[mode],
    }));
    const probe = createServer();
    const debugPort = await listen(probe);
    await new Promise(done => probe.close(done));
    const env = { ...process.env, BROWSER_USER_DATA: profile, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:
      `--remote-debugging-port=${debugPort} --proxy-server=127.0.0.1:${port} --host-resolver-rules="MAP * 127.0.0.1"` };
    delete env.WEBVIEW2_USER_DATA_FOLDER;
    const start = performance.now();
    child = spawn(executable, [base + "/first", base + "/second"], { cwd: dirname(executable), env, stdio: "ignore" });
    child.finished = new Promise(done => {
      child.once("exit", done);
      child.once("error", done);
    });
    async function connect(url) {
      const target = await waitFor(url, async () => (await targets(debugPort)).find(t => t.url === url));
      const cdp = await Cdp.connect(target.webSocketDebuggerUrl);
      connections.push(cdp);
      return cdp;
    }
    const page = await connect(base + "/first");
    await waitFor("first visible frame", () => page.eval("document.readyState === 'complete' && !document.hidden && new Promise(ok => requestAnimationFrame(() => requestAnimationFrame(() => ok(true))))"));
    launches.push({ mode, startMs: round(performance.now() - start), userAgent: await page.eval("navigator.userAgent") });
    const sidebar = await connect("https://browser.ui/chrome.html");
    if (values.history) {
      await measureHistory(sidebar, await connect("https://browser.ui/command.html"));
      return;
    }
    const second = await connect(base + "/second");
    const tabId = path => waitFor(path, () => sidebar.eval(`state.tabs.find(t => t.url === ${JSON.stringify(base + path)})?.id`));
    const context = { page, sidebar, second, activeId: await tabId("/first"), secondId: await tabId("/second"), base };
    await page.send("Network.enable");
    await page.send("Performance.enable");
    for (let run = 1; run <= runs; run++) {
      for (const scenario of run % 2 ? scenarios : [...scenarios].reverse()) {
        await throttle(page, profiles[scenario]);
        for (const cache of ["cold", "warm"]) await measure(context, mode, scenario, run, cache);
      }
    }
    if (mode === "control" || mode === "saver") launches.at(-1).sidebarWidths = await checkSidebar(context);
  } finally {
    for (const connection of connections) connection.close();
    if (child) {
      if (child.exitCode === null && child.pid) child.kill();
      await child.finished;
    }
    await rm(profile, { recursive: true, force: true, maxRetries: 12 });
  }
}

function summarize() {
  const summary = [];
  const states = values.history ? ["mixed"] : ["cold", "warm"];
  for (const mode of modes) for (const scenario of scenarios) for (const cache of states) {
    const rows = results.filter(r => r.mode === mode && r.scenario === scenario && r.cache === cache);
    const row = { mode, scenario, cache, n: rows.length };
    for (const key of Object.keys(rows[0]).slice(4)) {
      const sorted = rows.map(r => r[key]).filter(Number.isFinite).sort((a, b) => a - b);
      if (!sorted.length) continue;
      const percentile = p => sorted[Math.ceil(p * sorted.length) - 1];
      row[key] = { p50: percentile(.50), p95: percentile(.95), n: sorted.length };
    }
    summary.push(row);
  }
  return summary;
}

try {
  const port = await listen(server);
  for (const mode of modes) await launch(mode, `http://127.0.0.1:${port}`, port);
  const summary = summarize();
  if (values.out) await writeFile(values.out, JSON.stringify({ runs, profiles, launches, results, summary }, null, 2) + "\n");
  console.table(summary.map(s => Object.fromEntries(Object.entries(s).map(([k, v]) => [k, v.p50 ?? v]))));
} finally {
  server.close();
  server.closeAllConnections();
}
