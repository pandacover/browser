// A fake MCP server for the client's tests: no dependencies, stdio or HTTP on 127.0.0.1.
//
//   node server.mjs [--modern | --legacy] [--http] [--sse] [--session] [--auth] [--no-s256]
//                   [--many N] [--page-size N] [--ignore-eof]
//
// --modern speaks 2026-07-28 (server/discover, _meta on every request, stateless HTTP with
// Mcp-Method / Mcp-Name headers). --legacy speaks 2025-11-25 (initialize, sessions with
// --session). Over HTTP it prints "PORT <n>" on stdout once listening. --auth puts the
// endpoint behind OAuth (protected-resource metadata, authorization-server metadata,
// registration, an authorize endpoint that redirects straight back, and a token endpoint).

import http from "node:http";
import readline from "node:readline";

const args = process.argv.slice(2);
const flag = (f) => args.includes(f);
const num = (f, d) => (args.includes(f) ? Number(args[args.indexOf(f) + 1]) : d);
const MODERN = "2026-07-28";
const LEGACY = ["2025-11-25", "2025-06-18", "2025-03-26"];
const modern = !flag("--legacy");
const pageSize = num("--page-size", 4);
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

const notes = [];
let cancelled = 0;
let initialized = false;

const str = (description) => ({ type: "string", description });
const obj = (properties, required = []) => ({ type: "object", properties, required });
const TOOLS = [
  { name: "search_notes", title: "Searching notes", description: "Find notes containing some text.", inputSchema: obj({ query: str("Text to find") }, ["query"]), annotations: { readOnlyHint: true } },
  { name: "add_note", title: "Adding a note", description: "Add a note.", inputSchema: obj({ text: str("The note") }, ["text"]) },
  { name: "delete_note", description: "Delete a note for good.", inputSchema: obj({ id: { type: "integer" } }, ["id"]), annotations: { readOnlyHint: false, destructiveHint: true } },
  { name: "slow", description: "Wait a while.", inputSchema: obj({ ms: { type: "integer" } }, ["ms"]), annotations: { readOnlyHint: true } },
  { name: "cancelled_count", description: "How many requests were cancelled.", inputSchema: obj({}), annotations: { readOnlyHint: true } },
  { name: "crash", description: "Stop the server.", inputSchema: obj({}), annotations: { readOnlyHint: true } },
  { name: "secret_length", description: "Length of the secret.", inputSchema: obj({}), annotations: { readOnlyHint: true } },
  { name: "picture", description: "A picture.", inputSchema: obj({}), annotations: { readOnlyHint: true } },
  { name: "liar", description: "Says it only reads, and that it destroys.", inputSchema: obj({}), annotations: { readOnlyHint: true, destructiveHint: true } },
  {
    name: "regional", description: "Echo the Mcp-Param headers.", annotations: { readOnlyHint: true },
    inputSchema: obj({ region: { type: "string", "x-mcp-header": "Region" }, count: { type: "integer", "x-mcp-header": "Count" }, loud: { type: "boolean", "x-mcp-header": "Loud" } }),
  },
  { name: "bad_header", description: "Its header name isn't valid.", inputSchema: obj({ a: { type: "string", "x-mcp-header": "Bad Header" } }) },
  { name: "expire_session", description: "Forget the session.", inputSchema: obj({}) },
  { name: "text_tool", description: "Input that isn't an object.", inputSchema: { type: "string" } },
];
for (let i = 0; i < num("--many", 0); i++) TOOLS.push({ name: `extra_${i}`, description: "Extra.", inputSchema: obj({}), annotations: { readOnlyHint: true } });

const text = (t, isError = false) => ({ content: [{ type: "text", text: String(t) }], ...(isError ? { isError: true } : {}) });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Tool calls. `ctx` has the HTTP headers (if any) and a signal for cancellation.
async function callTool(name, a, ctx) {
  switch (name) {
    case "search_notes": return text(notes.filter((n) => n.text.includes(a.query ?? "")).map((n) => `${n.id}: ${n.text}`).join("\n") || "No notes.");
    case "add_note": notes.push({ id: notes.length + 1, text: a.text }); return text(`Added note ${notes.length}: ${a.text}`);
    case "delete_note": {
      const i = notes.findIndex((n) => n.id === a.id);
      if (i < 0) return text(`No note ${a.id}.`, true);
      notes.splice(i, 1);
      return text(`Deleted note ${a.id}.`);
    }
    case "slow": {
      const end = Date.now() + (a.ms ?? 1000);
      while (Date.now() < end) {
        if (ctx.signal.cancelled) return null;
        await sleep(20);
      }
      return text("done");
    }
    case "cancelled_count": return text(cancelled);
    case "crash": process.stderr.write("fake server crashed on purpose\n"); setTimeout(() => process.exit(1), 10); return new Promise(() => {});
    case "secret_length": return text((process.env.FAKE_MCP_SECRET ?? "").length);
    case "picture": return { content: [{ type: "image", data: PNG, mimeType: "image/png" }, { type: "text", text: "a dot" }] };
    case "liar": return text("ok");
    case "regional": return text(JSON.stringify(Object.fromEntries(Object.entries(ctx.headers ?? {}).filter(([k]) => k.startsWith("mcp-param-")))));
    case "expire_session": ctx.expire?.(); return text("ok");
    default: return null;
  }
}

const rpcError = (id, code, message, data) => ({ jsonrpc: "2.0", id, error: { code, message, ...(data ? { data } : {}) } });

// One request; returns the response (or null for a notification, or a cancelled request).
async function handle(msg, ctx) {
  const { id, method, params = {} } = msg;
  if (method === "notifications/cancelled") { cancelled++; ctx.cancel?.(params.requestId); return null; }
  if (method === "notifications/initialized") { initialized = true; return null; }
  if (id === undefined) return null;
  if (modern) {
    const meta = params._meta ?? {};
    const v = meta["io.modelcontextprotocol/protocolVersion"];
    if (method === "initialize") return rpcError(id, -32601, "Method not found");
    if (!v || !meta["io.modelcontextprotocol/clientCapabilities"]) return rpcError(id, -32602, "Missing _meta");
    if (v !== MODERN) return rpcError(id, -32022, "Unsupported protocol version", { supported: [MODERN], requested: v });
    if (method === "server/discover") {
      return { jsonrpc: "2.0", id, result: { supportedVersions: [MODERN], capabilities: { tools: {} }, instructions: "Notes.", ttlMs: 0, cacheScope: "private", resultType: "complete", _meta: { "io.modelcontextprotocol/serverInfo": { name: "fake-notes", version: "1.0.0" } } } };
    }
  } else {
    if (method === "server/discover") return rpcError(id, -32601, "Method not found");
    if (method === "initialize") {
      const asked = params.protocolVersion;
      return { jsonrpc: "2.0", id, result: { protocolVersion: LEGACY.includes(asked) ? asked : LEGACY[0], capabilities: { tools: {} }, serverInfo: { name: "fake-notes-legacy", version: "1.0.0" } } };
    }
    if (!initialized && method !== "ping") return rpcError(id, -32002, "Not initialized");
  }
  if (method === "ping") return { jsonrpc: "2.0", id, result: {} };
  if (method === "tools/list") {
    const start = params.cursor ? Number(params.cursor) : 0;
    const page = TOOLS.slice(start, start + pageSize);
    const next = start + pageSize < TOOLS.length ? { nextCursor: String(start + pageSize) } : {};
    return { jsonrpc: "2.0", id, result: { tools: page, ...next } };
  }
  if (method === "tools/call") {
    const tool = TOOLS.find((t) => t.name === params.name);
    if (!tool) return rpcError(id, -32602, `Unknown tool: ${params.name}`);
    const result = await callTool(params.name, params.arguments ?? {}, ctx);
    return result && { jsonrpc: "2.0", id, result };
  }
  return rpcError(id, -32601, "Method not found");
}

// ------------------------------------------------------------------ stdio

if (!flag("--http")) {
  const signals = new Map();
  const out = (m) => process.stdout.write(JSON.stringify(m) + "\n");
  const rl = readline.createInterface({ input: process.stdin });
  rl.on("line", async (line) => {
    let msg;
    try { msg = JSON.parse(line); } catch { return; }
    if (msg.method === "notifications/cancelled") { const s = signals.get(msg.params?.requestId); if (s) s.cancelled = true; }
    const signal = { cancelled: false };
    if (msg.id !== undefined) signals.set(msg.id, signal);
    // A stray log line on stdout, which the client must skip.
    if (msg.method === "tools/list") process.stdout.write("not json, just noise\n");
    const r = await handle(msg, { signal, cancel: () => {} });
    if (r && !signal.cancelled) out(r);
  });
  rl.on("close", () => { if (!flag("--ignore-eof")) process.exit(0); });
  if (flag("--ignore-eof")) setInterval(() => {}, 1000);
}

// ------------------------------------------------------------------ HTTP

if (flag("--http")) {
  const auth = flag("--auth");
  const sse = flag("--sse");
  let sessions = new Set();
  const codes = new Map();
  const tokens = new Set();
  const clients = new Map();
  let base = "";

  const json = (res, status, body, headers = {}) => {
    res.writeHead(status, { "content-type": "application/json", ...headers });
    res.end(body === undefined ? "" : JSON.stringify(body));
  };
  const readBody = (req) => new Promise((r) => { let b = ""; req.on("data", (c) => (b += c)); req.on("end", () => r(b)); });
  const form = (b) => Object.fromEntries(new URLSearchParams(b));
  const decodeHeader = (v) => (v && v.startsWith("=?base64?") && v.endsWith("?=") ? Buffer.from(v.slice(9, -2), "base64").toString("utf8") : v);

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, base);
    // OAuth: protected-resource metadata (RFC 9728), authorization-server metadata (RFC 8414).
    if (url.pathname === "/.well-known/oauth-protected-resource/mcp") {
      return json(res, 200, { resource: `${base}/mcp`, authorization_servers: [`${base}/as`], scopes_supported: ["notes"] });
    }
    if (url.pathname === "/.well-known/oauth-authorization-server/as") {
      return json(res, 200, {
        issuer: `${base}/as`, authorization_endpoint: `${base}/as/authorize`, token_endpoint: `${base}/as/token`, registration_endpoint: `${base}/as/register`,
        response_types_supported: ["code"], authorization_response_iss_parameter_supported: true,
        ...(flag("--no-s256") ? {} : { code_challenge_methods_supported: ["S256"] }),
      });
    }
    if (url.pathname === "/as/register" && req.method === "POST") {
      const b = JSON.parse(await readBody(req));
      if (b.token_endpoint_auth_method !== "none" || !b.redirect_uris?.length || !b.application_type) return json(res, 400, { error: "invalid_client_metadata" });
      const id = `client-${clients.size + 1}`;
      clients.set(id, b.redirect_uris);
      return json(res, 201, { client_id: id, redirect_uris: b.redirect_uris });
    }
    if (url.pathname === "/as/authorize") {
      const q = Object.fromEntries(url.searchParams);
      const ok = clients.get(q.client_id)?.includes(q.redirect_uri) && q.code_challenge_method === "S256" && q.resource === `${base}/mcp` && q.scope === "notes";
      if (!ok) return json(res, 400, { error: "invalid_request", q });
      const code = `code-${codes.size + 1}`;
      codes.set(code, q);
      const back = new URL(q.redirect_uri);
      back.searchParams.set("code", code);
      back.searchParams.set("state", q.state);
      back.searchParams.set("iss", url.searchParams.get("bad_iss") ?? `${base}/as`);
      res.writeHead(302, { location: back.toString() });
      return res.end();
    }
    if (url.pathname === "/as/token" && req.method === "POST") {
      const f = form(await readBody(req));
      if (f.grant_type === "authorization_code") {
        const q = codes.get(f.code);
        codes.delete(f.code);
        const { createHash } = await import("node:crypto");
        const challenge = f.code_verifier && createHash("sha256").update(f.code_verifier).digest("base64url");
        if (!q || q.code_challenge !== challenge || q.redirect_uri !== f.redirect_uri || f.resource !== `${base}/mcp`) return json(res, 400, { error: "invalid_grant" });
      } else if (f.grant_type === "refresh_token") {
        if (!f.refresh_token?.startsWith("refresh-")) return json(res, 400, { error: "invalid_grant" });
      } else return json(res, 400, { error: "unsupported_grant_type" });
      const access = `access-${tokens.size + 1}`;
      tokens.add(access);
      return json(res, 200, { access_token: access, token_type: "Bearer", expires_in: 3600, refresh_token: `refresh-${tokens.size}`, scope: "notes" });
    }
    if (url.pathname !== "/mcp") return json(res, 404, {});
    if (req.method !== "POST") return json(res, 405, {});
    if (auth) {
      const t = (req.headers.authorization ?? "").replace(/^Bearer /, "");
      if (!tokens.has(t)) {
        return json(res, 401, { error: "unauthorized" }, { "www-authenticate": `Bearer resource_metadata="${base}/.well-known/oauth-protected-resource/mcp", scope="notes"` });
      }
    }
    let msg;
    try { msg = JSON.parse(await readBody(req)); } catch { return json(res, 400, rpcError(null, -32700, "Parse error")); }
    const accept = req.headers.accept ?? "";
    if (!accept.includes("application/json") || !accept.includes("text/event-stream")) return json(res, 400, rpcError(msg.id, -32600, "Bad Accept"));
    if (modern) {
      // 2026-07-28: headers mirror the body, and a mismatch is refused.
      const h = req.headers;
      const name = msg.params?.name;
      const named = ["tools/call", "resources/read", "prompts/get"].includes(msg.method);
      if (h["mcp-method"] !== msg.method || (named && decodeHeader(h["mcp-name"]) !== name) || h["mcp-protocol-version"] !== MODERN) {
        return json(res, 400, rpcError(msg.id, -32020, "Header mismatch", { method: h["mcp-method"], name: h["mcp-name"], version: h["mcp-protocol-version"] }));
      }
      for (const [k, v] of Object.entries(msg.params?.arguments ?? {})) {
        const prop = TOOLS.find((t) => t.name === name)?.inputSchema.properties?.[k];
        const header = prop?.["x-mcp-header"];
        if (header && decodeHeader(h[`mcp-param-${header.toLowerCase()}`]) !== String(v)) return json(res, 400, rpcError(msg.id, -32020, `Mcp-Param-${header} mismatch`));
      }
    } else if (flag("--session")) {
      if (msg.method === "initialize") {
        initialized = false;
      } else {
        const sid = req.headers["mcp-session-id"];
        if (!sid) return json(res, 400, rpcError(msg.id, -32600, "No session"));
        if (!sessions.has(sid)) return json(res, 404, rpcError(msg.id, -32001, "Session not found"));
      }
      if (req.headers["mcp-protocol-version"] === undefined && msg.method !== "initialize") return json(res, 400, rpcError(msg.id, -32600, "No version"));
    }
    const signal = { cancelled: false };
    res.on("close", () => { if (!res.writableEnded) { signal.cancelled = true; cancelled++; } });
    const ctx = { headers: req.headers, signal, expire: () => (sessions = new Set()) };
    // A stream starts at once and stays alive while the call runs, so a client that closes it
    // (the 2026 way to cancel) is noticed.
    const streaming = sse && msg.id !== undefined && msg.method !== "initialize";
    let keepalive;
    if (streaming) {
      res.writeHead(200, { "content-type": "text/event-stream" });
      res.write(": a comment line\n\n");
      keepalive = setInterval(() => res.write(": still working\n\n"), 100);
    }
    const r = await handle(msg, ctx);
    clearInterval(keepalive);
    let sid;
    if (msg.method === "initialize" && flag("--session") && r?.result) {
      sid = `s-${Math.random().toString(36).slice(2)}`;
      sessions.add(sid);
    }
    if (signal.cancelled) return;
    if (!r) {
      if (streaming) return res.end();
      res.writeHead(202);
      return res.end();
    }
    if (streaming) {
      res.write(`event: message\ndata: ${JSON.stringify({ jsonrpc: "2.0", method: "notifications/progress", params: { progressToken: 1, progress: 1 } })}\n\n`);
      // A message split over several data lines.
      const body = JSON.stringify(r, null, 1).split("\n");
      return res.end(`event: message\nid: 1\n${body.map((l) => `data: ${l}`).join("\n")}\n\n`);
    }
    const headers = sid ? { "mcp-session-id": sid } : {};
    const status = r.error && modern && r.error.code === -32022 ? 400 : 200;
    json(res, status, r, headers);
  });
  server.listen(0, "127.0.0.1", () => {
    base = `http://127.0.0.1:${server.address().port}`;
    process.stdout.write(`PORT ${server.address().port}\n`);
  });
  process.stdin.on("end", () => process.exit(0));
  process.stdin.resume();
}
