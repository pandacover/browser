// Opt-in part of tests/agent-e2e.mjs. The provider, article, and slow image are
// all loopback fixtures. Time the actual agent call, including Rust and IPC.
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { dirname } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const imageDelayMs = 1200;
let active;

export async function readFixture(path, reply) {
  if (path.startsWith("/report/")) {
    reply.writeHead(200, { "Content-Type": "text/html", "Cache-Control": "no-store" });
    reply.end(`<!doctype html><title>Trail report</title><main>
      ${"Trail conditions are clear in the valley but icy above the pass. ".repeat(12)}
      <p>End of report ${path.slice(8)}</p></main><img src="/late/${path.slice(8)}">`);
    return true;
  }
  if (path.startsWith("/late/")) {
    const sample = active;
    sample.pending = true;
    await delay(imageDelayMs);
    sample.pending = false;
    reply.writeHead(200, { "Content-Type": "image/svg+xml", "Cache-Control": "no-store" });
    reply.end('<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>');
    return true;
  }
  return false;
}

export function readRequest(body, reply, { complete, responseTool }) {
  if (!JSON.stringify(body.input).includes("Benchmark a read")) return false;
  const result = body.input.find(item => item.type === "function_call_output" && item.call_id === "bench-read");
  if (!result) {
    active.start = performance.now();
    complete(reply, body.model, [responseTool("bench-read", "read_page", {})]);
  } else {
    active.ms = Math.round(performance.now() - active.start);
    assert.ok(result.output.includes("End of report " + active.id), result.output);
    assert.equal(active.pending, active.enabled, "Only progressive reads should beat the slow image");
    complete(reply, body.model, [{ type: "message", content: [{ type: "output_text", text: "Report received." }] }]);
  }
  return true;
}

export async function benchmarkReads({ chrome, connectPage, waitFor, page, send, awaitTask }) {
  const count = Number(process.env.BROWSER_READ_BENCH);
  assert.ok(Number.isInteger(count) && count > 0);
  const tab = await chrome.eval("state.active");
  await chrome.eval("send('openBrowserSettings'); true");
  const settings = await connectPage("https://browser.ui/settings.html", "document.readyState === 'complete' && !!document.querySelector('#interface-font')");
  await settings.eval(`chrome.webview.addEventListener("message", ({data}) => {
    if (data?.type === "browserSettings") window.performanceOptions = data.performance;
  }); true`);
  const samples = [];
  for (const enabled of [false, true]) {
    await chrome.eval("send('openBrowserSettings'); true");
    await waitFor("visible settings tab", () => chrome.eval("state.tabs.find(t => t.id === state.active)?.url === 'https://browser.ui/settings.html'"));
    await settings.eval(`chrome.webview.postMessage(JSON.stringify({cmd:'setPerformance',key:'progressiveReads',enabled:${enabled}})); true`);
    await waitFor("agent read setting", () => settings.eval(`window.performanceOptions?.progressiveReads === ${enabled}`));
    await chrome.eval(`send("activate", { id: ${tab} }); true`);
    await waitFor("article tab", () => chrome.eval(`state.active === ${tab}`));
    for (let i = 0; i < count; ++i) {
      active = { id: String(samples.length), enabled, pending: false };
      await send("newTask");
      await page.eval(`location.href = "/report/${active.id}"; true`);
      await waitFor("article text", async () => active.pending && await page.eval(`document.readyState === "interactive" &&
        document.body.innerText.includes("End of report ${active.id}")`).catch(() => false));
      await send("send", { text: "Benchmark a read " + active.id });
      await waitFor("screened snapshot", () => active.ms != null);
      await awaitTask("done");
      samples.push(active);
    }
  }
  const result = { runsPerMode: count, imageDelayMs, engine: "WebView2" };
  for (const enabled of [false, true]) {
    const times = samples.filter(s => s.enabled === enabled).map(s => s.ms).sort((a, b) => a - b);
    const mode = enabled ? "progressive" : "control";
    const medianMs = (times[Math.floor((count - 1) / 2)] + times[Math.floor(count / 2)]) / 2;
    result[mode] = { samplesMs: times, medianMs };
    console.log(mode, times, "ms, median", medianMs, "ms");
  }
  const output = process.env.BROWSER_READ_OUTPUT;
  if (output) {
    await mkdir(dirname(output), { recursive: true });
    await writeFile(output, JSON.stringify(result, null, 2) + "\n");
  }
}
