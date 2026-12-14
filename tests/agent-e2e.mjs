// Native Windows agent smoke test. Runs the real WebView2 browser and tool loop using only
// a temporary profile, a local page, and scripted model responses.
//   node tests/agent-e2e.mjs
//   BROWSER_READ_BENCH=5 node tests/agent-e2e.mjs  (also time reads during a slow load)
//   BROWSER_READ_ONLY=1 BROWSER_READ_BENCH=7 node tests/agent-e2e.mjs  (benchmark only)

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { once } from "node:events";
import { rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { Cdp, targets } from "./cdp.mjs";
import { spawnWebViewHost } from "./webview-host.mjs";
import { benchmarkReads, readFixture, readRequest } from "./agent-read-benchmark.mjs";

assert.equal(process.platform, "win32", "Native agent test requires Windows WebView2");

function testExecutable() {
  // Reuse the Windows x64 test build in the release workflow.
  const profile = process.env.BROWSER_AGENT_RELEASE === "1" ? ["--release", "--target", "x86_64-pc-windows-msvc"] : [];
  const result = spawnSync("cargo", ["test", "--locked", "--no-run", "--message-format=json", ...profile], {
    windowsHide: true, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"],
  });
  if (result.error) throw result.error;
  for (const line of result.stdout.trim().split("\n")) {
    if (!line.startsWith("{")) continue;
    const event = JSON.parse(line);
    if (event.reason === "compiler-message" && event.message.rendered) process.stderr.write(event.message.rendered);
    if (!result.status && event.reason === "compiler-artifact" && event.target.name === "browser" && event.profile.test && event.executable) {
      return event.executable;
    }
  }
  throw new Error("Cargo did not build the browser test executable");
}

async function listen(server) {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return server.address().port;
}

function sendEvents(reply, events, end = true) {
  reply.writeHead(200, { "Content-Type": "text/event-stream" });
  for (const event of events) reply.write("data: " + JSON.stringify(event) + "\n\n");
  if (end) reply.end();
}

function anthropic(reply, model, content, stop = "end_turn") {
  const events = [{ type: "message_start", message: { model } }];
  if (content) {
    events.push({ type: "content_block_start", index: 0, content_block: content });
    if (content.type === "tool_use") {
      events.push({ type: "content_block_delta", index: 0, delta: { type: "input_json_delta", partial_json: JSON.stringify(content.input) } });
    }
    events.push({ type: "content_block_stop", index: 0 });
  }
  events.push({ type: "message_delta", delta: { stop_reason: stop } }, { type: "message_stop" });
  sendEvents(reply, events);
}

const tool = (id, name, input) => ({ type: "tool_use", id, name, input });
const words = (text) => ({ type: "text", text });
const responseTool = (call_id, name, input) => ({ type: "function_call", call_id, name, arguments: JSON.stringify(input) });
const complete = (reply, model, output) => sendEvents(reply, [{ type: "response.completed", response: { model, output } }]);
const requests = [];
const fixtureErrors = [];
let releaseRead;
let stalledClosed = false;
let rollingCalls = 0;
let summaries = 0;
const mayRead = new Promise((resolve) => { releaseRead = resolve; });

const fixtures = createServer(async (request, reply) => {
  try {
    if (process.env.BROWSER_READ_BENCH && await readFixture(request.url, reply)) return;
    if (request.url === "/page") {
      reply.writeHead(200, { "Content-Type": "text/html; charset=UTF-8" });
      reply.end('<!doctype html><title>Review fixture</title><h1>Paper order 47</h1><button type="button" onclick="this.dataset.count = Number(this.dataset.count || 0) + 1">Send confirmation</button>');
      return;
    }
    if (request.method !== "POST" || !["/anthropic", "/openai"].includes(request.url)) {
      reply.writeHead(404).end();
      return;
    }
    let json = "";
    for await (const chunk of request) json += chunk;
    const body = JSON.parse(json);
    requests.push({ provider: request.url.slice(1), body });
    if (request.url === "/anthropic") {
      assert.equal(request.headers["x-api-key"], "fixture-anthropic");
      if (requests.length === 1) {
        await mayRead;
        anthropic(reply, body.model, tool("read47", "read_page", {}), "tool_use");
        return;
      }
      const result = body.messages.flatMap((msg) => msg.content).find((block) => block.tool_use_id === "read47");
      assert.ok(result, "Anthropic tool result must return to Anthropic");
      assert.match(result.content[0].text, /Paper order 47/);
      const ref = result.content[0].text.match(/^(\S+) button [^\n]*Send confirmation/m)?.[1];
      assert.ok(ref, "read_page must return a ref for the confirmation button");
      const action = body.messages.flatMap((msg) => msg.content).find((block) => block.tool_use_id === "click47");
      if (!action) {
        anthropic(reply, body.model, tool("click47", "click", { ref }), "tool_use");
        return;
      }
      assert.equal(action.is_error, false, action.content[0].text);
      if (requests.length === 3) {
        // Lose a stream after the approved action, with an unfinished draft/tool call.
        sendEvents(reply, [
          { type: "content_block_start", index: 0, content_block: words("Abandoned draft") },
          { type: "content_block_start", index: 1, content_block: tool("abandoned", "click", { ref }) },
        ]);
        return;
      }
      if (requests.length === 4) {
        reply.writeHead(503, { "Retry-After": "1" }).end("Temporarily unavailable");
        return;
      }
      anthropic(reply, body.model, words("Confirmation clicked once."));
      return;
    }
    assert.equal(request.headers.authorization, "Bearer fixture-openai");
    if (process.env.BROWSER_READ_BENCH && readRequest(body, reply, { complete, responseTool })) return;
    const input = JSON.stringify(body.input);
    assert.ok(!input.includes("Read paper order 47"), "The ongoing Anthropic task switched to OpenAI");
    if (body.instructions.startsWith("Update the rolling task summary")) {
      assert.equal(Object.hasOwn(body, "tools"), false);
      assert.equal(body.store, false);
      assert.doesNotMatch(input, /encrypted_content|zzzzzzzz/);
      if (++summaries === 1) {
        assert.match(input, /Exercise rolling summaries/);
        assert.match(input, /roll-3/);
        assert.doesNotMatch(input, /roll-4/);
      } else {
        assert.equal(summaries, 2);
        assert.match(input, /Handoff 1/);
        assert.match(input, /roll-4/);
        assert.doesNotMatch(input, /roll-1|roll-7/);
      }
      complete(reply, body.model, [{ type: "message", content: [{ type: "output_text", text: "Handoff " + summaries }] }]);
      return;
    }
    if (input.includes("Exercise rolling summaries")) {
      if (rollingCalls === 4 || rollingCalls === 7) {
        assert.equal(summaries, rollingCalls === 4 ? 1 : 2);
        assert.equal(body.input[1].role, "assistant");
        assert.ok(body.input[1].content[0].text.includes("Handoff " + summaries));
        assert.deepEqual(body.input.filter((i) => i.call_id).map((i) => [i.type, i.call_id]), [
          ["function_call", "roll-" + rollingCalls], ["function_call_output", "roll-" + rollingCalls],
        ]);
      }
      if (rollingCalls === 7) {
        complete(reply, body.model, [{ type: "message", content: [{ type: "output_text", text: "Finished after two summaries." }] }]);
      } else {
        rollingCalls++;
        complete(reply, body.model, [
          { type: "reasoning", encrypted_content: "z".repeat(82_000) },
          responseTool("roll-" + rollingCalls, "search_bookmarks", { query: "roll-" + rollingCalls }),
        ]);
      }
      return;
    }
    if (body.instructions.startsWith("Summarize the interrupted task")) {
      assert.equal(Object.hasOwn(body, "tools"), false, "finalization must not offer tools");
      complete(reply, body.model, [responseTool("final-extra", "search_bookmarks", { query: "should not run" })]);
      return;
    }
    if (input.includes("Exercise the tool budget")) {
      complete(reply, body.model, Array.from({ length: 101 }, (_, index) =>
        responseTool("budget-" + index, "search_bookmarks", { query: "fixture-" + index })));
      return;
    }
    if (input.includes("Exercise a changing control")) {
      const read = body.input.find((item) => item.type === "function_call_output" && item.call_id === "changing-read");
      const click = body.input.find((item) => item.type === "function_call_output" && item.call_id === "changing-click");
      if (click) {
        assert.match(click.output, /unknown/i);
        if (input.includes("Resume the unfinished task")) {
          const repeat = body.input.find((item) => item.type === "function_call_output" && item.call_id === "repeat-click");
          if (!repeat) {
            complete(reply, body.model, [responseTool("repeat-click", "click", { ref: "old" })]);
            return;
          }
          assert.match(repeat.output, /checking uncertain effects/);
        }
        complete(reply, body.model, [{ type: "message", content: [{ type: "output_text", text: "The action needs review." }] }]);
      } else if (read) {
        const ref = read.output.match(/^(\S+) button [^\n]*Send confirmation/m)?.[1];
        assert.ok(ref);
        complete(reply, body.model, [responseTool("changing-click", "click", { ref })]);
      } else {
        complete(reply, body.model, [responseTool("changing-read", "read_page", {})]);
      }
      return;
    }
    if (input.includes("Exercise an interrupted answer")) {
      const resumes = body.input.filter((item) => item.role === "user" && item.content[0].text.includes("Resume the unfinished task"));
      if (!resumes.length) {
        reply.writeHead(400).end("Fixture request failed");
      } else if (resumes.length === 1) {
        sendEvents(reply, [{ type: "response.incomplete", response: {
          incomplete_details: { reason: "max_output_tokens" },
          output: [
            { type: "message", content: [{ type: "output_text", text: "The first half." }] },
            responseTool("unfinished-call", "click", {}),
          ],
        } }]);
      } else {
        assert.equal(resumes.length, 2);
        assert.match(input, /The first half/);
        assert.doesNotMatch(input, /unfinished-call/);
        complete(reply, body.model, [{ type: "message", content: [{ type: "output_text", text: "The second half." }] }]);
      }
      return;
    }
    if (input.includes("Exercise a stalled request")) {
      reply.on("close", () => { stalledClosed = true; });
      sendEvents(reply, [{ type: "response.created", response: { model: body.model } }], false);
      return;
    }
    if (input.includes("Exercise a rate limit")) {
      assert.match(input, /Mentioned by the user as @1: tab \d+/);
      assert.doesNotMatch(input, /Exercise a stalled request/);
      reply.writeHead(429, { "Retry-After": "60" }).end("Try later");
      return;
    }
    assert.match(input, /Exercise a refusal/);
    complete(reply, body.model, [{ type: "message", content: [{ type: "refusal" }] }]);
  } catch (error) {
    fixtureErrors.push(error);
    if (!reply.headersSent) reply.writeHead(500);
    reply.end("Fixture rejected the request");
  }
});

const exe = testExecutable();
const port = await listen(fixtures);
const probe = createServer();
const cdpPort = await listen(probe);
await new Promise((resolve) => probe.close(resolve));
const child = spawnWebViewHost(exe, ["--ignored", "--exact", "native_agent_test::scripted_host", "--nocapture"], {
  env: {
    ...process.env,
    BROWSER_AGENT_E2E_PORT: String(port),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${cdpPort}`,
  },
  windowsHide: true,
  stdio: ["ignore", "inherit", "inherit"],
});
const exited = once(child, "exit");
const connections = [];
let chrome;

async function waitFor(description, check, timeout = 10_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (fixtureErrors.length) throw fixtureErrors[0];
    if (child.exitCode !== null) throw new Error("Browser test host exited early");
    const result = await check();
    if (result) return result;
    await delay(50);
  }
  throw new Error("Timed out waiting for " + description);
}

// The two toolbars share a URL, as do the agent panel and its dock.
async function connectPage(url, ready) {
  const candidates = new Map();
  return waitFor(url, async () => {
    const pages = await targets(cdpPort).catch(() => []);
    for (const target of pages.filter((page) => page.url.startsWith(url))) {
      if (!candidates.has(target.id)) {
        const connection = await Cdp.connect(target.webSocketDebuggerUrl);
        connections.push(connection);
        candidates.set(target.id, connection);
      }
      const connection = candidates.get(target.id);
      if (!ready || await connection.eval(ready)) return connection;
    }
    return false;
  });
}

async function runAgentTests() {
  chrome = await connectPage("https://browser.ui/chrome.html");
  const visibleToggle = "document.querySelector('#agent-button')?.offsetWidth > 0";
  const toolbar = await connectPage("https://browser.ui/toolbar.html", visibleToggle);
  const page = await connectPage(`http://127.0.0.1:${port}/page`);
  await waitFor("browser controls", async () =>
    await chrome.eval("typeof send === 'function'") && await toolbar.eval("typeof send === 'function'"));
  await waitFor("local page document", () => page.eval("document.querySelector('button') !== null"));
  const initialWidth = await page.eval("innerWidth");
  const initialToolbarWidth = await toolbar.eval("innerWidth");
  const toggle = "document.querySelector('#agent-button').click(); true";
  const toggleBounds = (view) => view.eval(`(() => {
    const r = document.querySelector('#agent-button').getBoundingClientRect();
    return [screenX + r.left, screenY + r.top, r.width, r.height];
  })()`);
  const closed = await toggleBounds(toolbar);
  const checkToggle = async (view) => {
    const actual = await toggleBounds(view);
    // WebView2 rounds the two views' screen origins independently at fractional DPI.
    assert.ok(actual.every((v, i) => Math.abs(v - closed[i]) <= 1), `Toggle moved from ${closed} to ${actual}`);
  };
  await toolbar.eval(toggle);
  const panel = await connectPage("https://browser.ui/agent.html", "typeof state !== 'undefined' && state?.mode === 'panel'");
  const state = () => panel.eval("state");
  const send = (command, args = {}) => panel.eval(`send(${JSON.stringify(command)}, ${JSON.stringify(args)}); true`);
  const resume = () => panel.eval("document.querySelector('#run-status button').click(); true");
  const task = (snapshot) => snapshot.tasks.find((item) => item.id === snapshot.task.id);
  const awaitTask = (expected) => waitFor(`task state ${expected}`, async () => {
    const s = await state();
    return task(s)?.state === expected && s;
  });
  await waitFor("scripted Anthropic configuration", async () => (await state())?.provider?.id === "anthropic");

  if (process.env.BROWSER_READ_ONLY === "1") {
    await send("useProvider", { provider: "openai" });
    await waitFor("scripted OpenAI configuration", async () => (await state()).provider?.id === "openai");
    return benchmarkReads({ chrome, connectPage, waitFor, page, send, awaitTask });
  }

  await waitFor("embedded sidebar", async () =>
    await page.eval("innerWidth") < initialWidth && await panel.eval("document.querySelector('#win-close')?.offsetWidth > 0"));
  await checkToggle(panel);
  const openWidth = await page.eval("innerWidth");
  const panelWidth = await panel.eval("innerWidth");
  await panel.eval("document.querySelector('#agent-resize').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true })); true");
  await waitFor("resize redistributes page space", async () =>
    await page.eval("innerWidth") > openWidth && await panel.eval("innerWidth") < panelWidth);
  await checkToggle(panel);
  await panel.eval(toggle);
  await waitFor("hide restores page width", async () => await page.eval("innerWidth") === initialWidth);
  // The toolbar and the page receive their WebView2 resize events independently.
  await waitFor("toolbar width and controls restored", async () =>
    await toolbar.eval("innerWidth") === initialToolbarWidth && await toolbar.eval(visibleToggle));
  await checkToggle(toolbar);
  await toolbar.eval(toggle);
  await waitFor("reopened sidebar", async () => await page.eval("innerWidth") < initialWidth);
  console.log("ok   opening, resizing and hiding the agent resizes the page and keeps the toggle fixed");

  await send("send", { text: "Read paper order 47 and send its local confirmation." });
  await waitFor("first model request", () => requests.length === 1);
  await send("useProvider", { provider: "openai" });
  await send("effort", { effort: "low" });
  await waitFor("changed default provider", async () => (await state()).provider?.id === "openai");
  releaseRead();

  const awaitingApproval = await waitFor("approval for the button", async () => (await state()).ask);
  assert.match(JSON.stringify(awaitingApproval), /Send confirmation/);
  assert.equal(await page.eval("Number(document.querySelector('button').dataset.count || 0)"), 0);
  await send("approve", { id: awaitingApproval.id, answer: "once" });
  const reconnecting = await waitFor("retry after a cut stream", async () => {
    const s = await state();
    return s.live.tool === "Reconnecting…" && s;
  });
  assert.equal(reconnecting.live.text, "");
  assert.equal(reconnecting.live.note, "");
  await waitFor("retry after server outage", async () => (await state()).live.tool.includes("Service busy"));
  const completed = await awaitTask("done");
  assert.equal(await page.eval("Number(document.querySelector('button').dataset.count)"), 1);
  assert.equal(requests.length, 5);
  assert.deepEqual(requests[3], requests[2]);
  assert.deepEqual(requests[4], requests[2]);
  assert.doesNotMatch(JSON.stringify(completed.chat), /Abandoned draft/);
  assert.equal(completed.runMetrics.modelTurns, 3);
  assert.ok(completed.runMetrics.estimatedContextTokens > completed.runMetrics.peakEstimatedContextTokens);
  for (const request of requests) {
    assert.equal(request.provider, "anthropic");
    assert.equal(request.body.model, requests[0].body.model);
    assert.equal(request.body.output_config.effort, requests[0].body.output_config.effort);
  }
  console.log("ok   native task recovers from a cut stream and a 503 without repeating the approved action");

  await page.eval(`document.querySelector('button').addEventListener('mousedown', event => {
    event.currentTarget.dataset.pressed = '1';
    event.currentTarget.textContent = 'Another local action';
  }, { once: true }); true`);
  await send("newTask");
  await send("send", { text: "Exercise a changing control" });
  const changing = await waitFor("approval for the changing control", async () => (await state()).ask);
  await send("approve", { id: changing.id, answer: "once" });
  const partial = await awaitTask("partial");
  assert.equal(partial.runOutcome.unknownEffects, 1);
  assert.equal(await page.eval("document.querySelector('button').dataset.pressed"), "1");
  assert.equal(await page.eval("Number(document.querySelector('button').dataset.count)"), 1);
  console.log("ok   a control that changes after press keeps a partial outcome and is never clicked");
  await resume();
  assert.equal((await awaitTask("done")).chat.id, partial.chat.id);
  assert.equal(await page.eval("Number(document.querySelector('button').dataset.count)"), 1);
  console.log("ok   resuming an uncertain action retains its result and blocks a second write");

  await send("newTask");
  await send("send", { text: "Exercise an interrupted answer" });
  const failed = await awaitTask("failed");
  const beforeResume = requests.length;
  await send("continue", { chat: partial.chat.id });
  await panel.eval("const resumeButton = document.querySelector('#run-status button'); resumeButton.click(); resumeButton.click(); true");
  const interrupted = await awaitTask("partial");
  assert.equal(interrupted.chat.id, failed.chat.id);
  assert.equal(requests.length, beforeResume + 1);
  await resume();
  const resumed = await awaitTask("done");
  assert.equal(resumed.task.id, failed.task.id);
  assert.deepEqual(resumed.chat.rows.filter((r) => r.kind === "text").map((r) => r.text), ["The first half.", "The second half."]);
  assert.equal(await panel.eval("document.querySelector('#run-status button') === null"), true);
  console.log("ok   Resume continues a failed task, then a cut-off answer, in the same chat");

  await send("newTask");
  await send("send", { text: "Exercise a refusal" });
  await awaitTask("failed");
  assert.equal(requests.at(-1).provider, "openai");
  console.log("ok   a provider refusal ends the native task as failed");

  await send("newTask");
  const beforeBudget = requests.length;
  await send("send", { text: "Exercise the tool budget" });
  const checkIn = await waitFor("tool-budget check-in", async () => (await state()).ask);
  assert.equal(checkIn.no, "Stop here");
  await send("approve", { id: checkIn.id, answer: "no" });
  const summarized = await awaitTask("stopped");
  assert.equal(requests.length - beforeBudget, 2, "one run request and one finalization request");
  assert.equal(summarized.runMetrics.modelTurns, 2);
  assert.match(requests.at(-1).body.instructions, /^Summarize the interrupted task/);
  console.log("ok   check-in Stop here finalizes once and ignores a tool call from the summary");

  await send("newTask");
  await send("send", { text: "Exercise rolling summaries" });
  const rolled = await awaitTask("done");
  assert.equal(rolled.chat.rows.filter((r) => r.text.includes("Older steps were summarized")).length, 2);
  assert.deepEqual(rolled.chat.rows.filter((r) => r.kind === "text").map((r) => r.text), ["Finished after two summaries."]);
  console.log("ok   rolling summaries preserve the goal and recent tool pairs across two rounds");

  await panel.eval(`document.querySelector('#chats').click(); document.querySelector('[data-del="${summarized.chat.id}"]').click(); true`);
  await waitFor("delete another task", async () => !(await state()).tasks.some((t) => t.chatId === summarized.chat.id));
  assert.equal((await state()).chat.id, rolled.chat.id);
  console.log("ok   deleting a different task leaves the selected chat in place");

  await send("newTask");
  await send("send", { text: "Exercise a stalled request" });
  await waitFor("stalled model request", () => JSON.stringify(requests.at(-1)?.body.input ?? "").includes("Exercise a stalled request"));
  const stalled = (await awaitTask("run")).task.id;

  await chrome.eval("send('newTab'); true");
  const bar = await connectPage("https://browser.ui/command.html", "window.commandOpen && window.mode === 'newTab'");
  await bar.eval(`query.value = 'Exercise a rate limit @'; query.dispatchEvent(new Event('input')); true`);
  await waitFor("current tab in the picker", () => bar.eval("document.querySelector('.cmenu .cmi')?.innerText.includes('This tab')"));
  await bar.eval("query.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' })); true");
  assert.deepEqual(await bar.eval("items.map(i => i.kind)"), ["ask"]);
  await bar.eval("document.querySelector('#form').requestSubmit(); true");
  await waitFor("provider backoff", async () => (await state()).live.tool.includes("Service busy"));
  assert.notEqual((await state()).task.id, stalled);
  assert.equal(stalledClosed, false);
  console.log("ok   a tagged command starts its own task while the previous one is still running");
  await send("stop");
  await awaitTask("stopped");
  console.log("ok   Stop ends a task waiting for the provider");
  const selected = (await state()).chat.id;
  const target = (await state()).tasks.find((t) => t.id === stalled);
  await send("stopAndDeleteTask", { id: stalled, chat: selected });
  await panel.eval(`document.querySelector('#chats').click(); document.querySelector('[data-del="${target.chatId}"]').click(); true`);
  await panel.eval("[...document.querySelectorAll('#menu .mi')].find(b => b.textContent.includes('Stop and delete')).click(); true");
  await waitFor("remove the stalled task", async () => !(await state()).tasks.some((t) => t.id === stalled));
  assert.equal((await state()).chat.id, selected);
  await waitFor("stalled socket to close", () => stalledClosed, 3500);
  console.log("ok   Stop closes the stalled provider request and ends the native task");
  if (process.env.BROWSER_READ_BENCH) {
    await benchmarkReads({ chrome, connectPage, waitFor, page, send, awaitTask });
  }
}

try {
  await runAgentTests();
} finally {
  releaseRead();
  if (chrome && child.exitCode === null) {
    await Promise.race([chrome.eval("send('close'); true").catch(() => {}), delay(1000)]);
  }
  for (const connection of connections) connection.close();
  if (child.exitCode === null) {
    await Promise.race([exited, delay(2500)]);
    if (child.exitCode === null) child.kill();
  }
  await exited;
  fixtures.closeAllConnections();
  await new Promise((resolve) => fixtures.close(resolve));
  if (Number.isInteger(child.pid)) {
    const temp = resolve(tmpdir());
    const profile = join(temp, `browser-test-profile-${child.pid}`);
    assert.equal(dirname(profile), temp);
    await rm(profile, { force: true, recursive: true, maxRetries: 5, retryDelay: 300 });
  }
}
