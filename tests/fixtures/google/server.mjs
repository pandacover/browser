// A fake Google for the connector's tests: Gmail (labels, messages, HTTP batch, batchModify,
// drafts), Calendar (events) and OAuth (authorize, token, revoke), on 127.0.0.1. No
// dependencies. Prints "PORT <n>" once listening.
//
//   node server.mjs [--messages N] [--list-page N] [--rate-limit N] [--part-limit N]
//
// --list-page caps messages.list pages (to test paging). --rate-limit answers the next N
// requests 429; --part-limit answers the next N batch parts 403 rateLimitExceeded. POST /_set
// changes these (and `reject`: a token to turn down, `scope`: what sign-in grants) while
// running; GET /_log and GET /_messages show what happened.

import http from "node:http";

const args = process.argv.slice(2);
const num = (f, d) => (args.includes(f) ? Number(args[args.indexOf(f) + 1]) : d);
const GMAIL = "https://www.googleapis.com/auth/gmail.modify";
const CALENDAR = "https://www.googleapis.com/auth/calendar.events";

const cfg = { listPage: num("--list-page", 500), rateLimit: num("--rate-limit", 0), partLimit: num("--part-limit", 0), reject: "", scope: `openid ${GMAIL} ${CALENDAR} https://www.googleapis.com/auth/userinfo.email` };
const log = { modifies: [], sent: [], revoked: [], refreshes: 0, inserts: [], patches: [], drafts: [], batches: [], lists: 0 };
const tokens = new Set(["at-0"]);
let tokenCount = 0;

const sys = (id) => ({ id, name: id, type: "system" });
const labels = [sys("INBOX"), sys("UNREAD"), sys("STARRED"), sys("IMPORTANT"), sys("TRASH"), sys("SPAM"), sys("SENT"), sys("DRAFT"), sys("CATEGORY_PERSONAL"), { id: "Label_1", name: "Receipts", type: "user" }];
const messages = [];
for (let i = 0; i < num("--messages", 6); i++) {
  messages.push({
    id: `m${i}`, threadId: `t${i}`, labelIds: i % 3 === 0 ? ["INBOX", "UNREAD", "Label_1"] : ["INBOX", "UNREAD"],
    snippet: `Snippet &amp; ${i}`,
    headers: { From: `Sender ${i} <s${i}@example.com>`, To: "me@example.com", Subject: `Subject ${i}`, Date: `Mon, ${i + 1} Dec 2026 09:00:00 +0000`, "Message-ID": `<m${i}@mail.example>` },
    text: `Body of message ${i}.`,
  });
}
const drafts = new Map();
let draftCount = 0;
const events = [];
for (let i = 1; i <= 5; i++) {
  events.push({ id: `ev${i}`, summary: i === 3 ? "Lunch with Ann" : `Meeting ${i}`, status: "confirmed", start: { dateTime: `2026-12-0${i}T10:00:00Z` }, end: { dateTime: `2026-12-0${i}T11:00:00Z` }, attendees: [{ email: "ann@example.com", responseStatus: "accepted" }] });
}

const b64url = (s) => Buffer.from(s).toString("base64url");
const json = (status, body) => ({ status, type: "application/json; charset=UTF-8", body: body === undefined ? "" : JSON.stringify(body) });
const error = (status, message, reason) => json(status, { error: { code: status, message, errors: reason ? [{ reason, message }] : [] } });
const headersOf = (m, only) => Object.entries(m.headers).filter(([k]) => !only || only.includes(k)).map(([name, value]) => ({ name, value }));

function format(m, fmt, only) {
  const base = { id: m.id, threadId: m.threadId, labelIds: m.labelIds };
  if (fmt === "minimal") return base;
  if (fmt === "full") return { ...base, snippet: m.snippet, payload: { mimeType: "text/plain", headers: headersOf(m), body: { data: b64url(m.text), size: m.text.length } } };
  return { ...base, snippet: m.snippet, payload: { mimeType: "text/plain", headers: headersOf(m, only) } };
}

// A Gmail or Calendar request (also each part of a batch).
function route(method, url, body) {
  const u = new URL(url, "http://x");
  const p = u.pathname;
  const q = (k) => u.searchParams.get(k);
  let m;
  if (method === "GET" && p === "/gmail/v1/users/me/labels") return json(200, { labels });
  if (method === "POST" && p === "/gmail/v1/users/me/labels") {
    if (labels.some((l) => l.name.toLowerCase() === body.name.toLowerCase())) return error(409, "Label name exists or conflicts");
    const l = { id: `Label_${labels.length + 1}`, name: body.name, type: "user" };
    labels.push(l);
    return json(200, l);
  }
  if (method === "GET" && p === "/gmail/v1/users/me/messages") {
    log.lists++;
    const all = q("q") === "nothing" ? [] : messages;
    const start = Number(q("pageToken") || 0);
    const size = Math.min(Number(q("maxResults") || 100), cfg.listPage);
    const page = all.slice(start, start + size).map((x) => ({ id: x.id, threadId: x.threadId }));
    const next = start + size < all.length ? { nextPageToken: String(start + size) } : {};
    return json(200, { ...(page.length ? { messages: page } : {}), ...next, resultSizeEstimate: all.length });
  }
  if ((m = p.match(/^\/gmail\/v1\/users\/me\/messages\/([^/]+)$/)) && method === "GET") {
    const msg = messages.find((x) => x.id === m[1]);
    if (!msg) return error(404, "Requested entity was not found.", "notFound");
    return json(200, format(msg, q("format") || "full", u.searchParams.getAll("metadataHeaders")));
  }
  if (method === "POST" && p === "/gmail/v1/users/me/messages/batchModify") {
    if (body.ids.length > 1000) return error(400, "Too many ids");
    const known = new Set(labels.map((l) => l.id));
    for (const l of [...(body.addLabelIds || []), ...(body.removeLabelIds || [])]) if (!known.has(l)) return error(400, `Invalid label: ${l}`);
    log.modifies.push({ count: body.ids.length, add: body.addLabelIds || [], remove: body.removeLabelIds || [] });
    for (const id of body.ids) {
      const msg = messages.find((x) => x.id === id);
      if (!msg) continue;
      msg.labelIds = msg.labelIds.filter((l) => !(body.removeLabelIds || []).includes(l));
      for (const l of body.addLabelIds || []) if (!msg.labelIds.includes(l)) msg.labelIds.push(l);
    }
    return { status: 204, type: "", body: "" };
  }
  if (method === "POST" && p === "/gmail/v1/users/me/drafts") {
    const raw = Buffer.from(body.message.raw, "base64url").toString();
    const head = raw.split("\r\n\r\n")[0];
    const headers = {};
    for (const line of head.split("\r\n")) {
      const i = line.indexOf(": ");
      headers[line.slice(0, i)] = line.slice(i + 2);
    }
    const id = `d${++draftCount}`;
    drafts.set(id, { id, threadId: body.message.threadId || `t-new-${id}`, headers, raw });
    log.drafts.push({ id, threadId: body.message.threadId || null, headers });
    return json(200, { id, message: { id: `dm-${id}`, threadId: drafts.get(id).threadId, labelIds: ["DRAFT"] } });
  }
  if ((m = p.match(/^\/gmail\/v1\/users\/me\/drafts\/([^/]+)$/)) && method === "GET") {
    const d = drafts.get(m[1]);
    if (!d) return error(404, "Requested entity was not found.", "notFound");
    return json(200, { id: d.id, message: { id: `dm-${d.id}`, threadId: d.threadId, payload: { headers: Object.entries(d.headers).map(([name, value]) => ({ name, value })) } } });
  }
  if (method === "POST" && p === "/gmail/v1/users/me/drafts/send") {
    const d = drafts.get(body.id);
    if (!d) return error(404, "Requested entity was not found.", "notFound");
    drafts.delete(body.id);
    log.sent.push({ id: body.id, to: d.headers.To, cc: d.headers.Cc || "" });
    return json(200, { id: `sent-${body.id}`, threadId: d.threadId, labelIds: ["SENT"] });
  }
  if (method === "GET" && p === "/calendar/v3/calendars/primary/events") {
    if (q("singleEvents") !== "true") return error(400, "singleEvents expected");
    const found = events.filter((e) => e.start.dateTime >= q("timeMin") && e.start.dateTime < q("timeMax") && (!q("q") || e.summary.includes(q("q"))));
    const start = Number(q("pageToken") || 0);
    const next = start + 2 < found.length ? { nextPageToken: String(start + 2) } : {};
    return json(200, { items: found.slice(start, start + 2), ...next });
  }
  if (method === "POST" && p === "/calendar/v3/calendars/primary/events") {
    const e = { id: `ev${events.length + 1}`, status: "confirmed", ...body };
    events.push(e);
    log.inserts.push({ sendUpdates: q("sendUpdates"), body });
    return json(200, e);
  }
  if ((m = p.match(/^\/calendar\/v3\/calendars\/primary\/events\/([^/]+)$/)) && method === "PATCH") {
    const e = events.find((x) => x.id === m[1]);
    if (!e) return error(404, "Not Found", "notFound");
    Object.assign(e, body);
    log.patches.push({ id: e.id, sendUpdates: q("sendUpdates"), body });
    return json(200, e);
  }
  return error(404, `No route ${method} ${p}`);
}

function batch(type, body) {
  const boundary = type.match(/boundary=([^;]+)/)[1];
  const parts = body.split(`--${boundary}`).slice(1).filter((p) => !p.startsWith("--"));
  log.batches.push(parts.length);
  if (parts.length > 100) return error(400, "Too many requests in a batch");
  const out = [];
  for (const part of parts) {
    const [head, inner] = part.replace(/^\r\n/, "").split("\r\n\r\n");
    const id = (head.match(/Content-ID: <([^>]+)>/i) || [])[1];
    const [method, url] = inner.trim().split("\r\n")[0].split(" ");
    const r = cfg.partLimit > 0 ? (cfg.partLimit--, error(403, "Rate Limit Exceeded", "rateLimitExceeded")) : route(method, url);
    out.push(`--resp\r\nContent-Type: application/http\r\n${id ? `Content-ID: <response-${id}>\r\n` : ""}\r\n` +
      `HTTP/1.1 ${r.status} X\r\nContent-Type: ${r.type}\r\n\r\n${r.body}\r\n`);
  }
  // Out of order, as Google may answer.
  return { status: 200, type: "multipart/mixed; boundary=resp", body: out.reverse().join("") + "--resp--\r\n" };
}

function token(form) {
  if (form.get("grant_type") === "refresh_token") {
    if (form.get("refresh_token") !== "rt-1") return json(400, { error: "invalid_grant" });
    log.refreshes++;
    const at = `at-${++tokenCount}`;
    tokens.add(at);
    return json(200, { access_token: at, expires_in: 3599, scope: cfg.scope, token_type: "Bearer" });
  }
  if (form.get("code") !== "code-1" || !form.get("code_verifier") || form.get("client_secret") !== "shh") return json(400, { error: "invalid_grant" });
  const at = `at-${++tokenCount}`;
  tokens.add(at);
  const idToken = `${b64url("{}")}.${b64url(JSON.stringify({ email: "tester@example.com" }))}.sig`;
  return json(200, { access_token: at, refresh_token: "rt-1", expires_in: 3599, scope: cfg.scope, token_type: "Bearer", id_token: idToken });
}

const server = http.createServer((req, res) => {
  let data = "";
  req.on("data", (c) => (data += c));
  req.on("end", () => {
    const u = new URL(req.url, "http://x");
    const send = (r, headers = {}) => {
      res.writeHead(r.status, { ...(r.type ? { "content-type": r.type } : {}), ...headers });
      res.end(r.body);
    };
    if (u.pathname === "/_log") return send(json(200, log));
    if (u.pathname === "/_messages") return send(json(200, Object.fromEntries(messages.map((m) => [m.id, m.labelIds]))));
    if (u.pathname === "/_set") {
      Object.assign(cfg, JSON.parse(data));
      return send(json(200, cfg));
    }
    if (u.pathname === "/_edit_draft") {
      drafts.get(u.searchParams.get("id")).headers.To = u.searchParams.get("to");
      return send(json(200, {}));
    }
    if (u.pathname === "/authorize") {
      const back = new URL(u.searchParams.get("redirect_uri"));
      back.searchParams.set("code", "code-1");
      back.searchParams.set("state", u.searchParams.get("state"));
      back.searchParams.set("scope", cfg.scope);
      return send({ status: 302, type: "", body: "" }, { location: back.toString() });
    }
    if (u.pathname === "/token") return send(token(new URLSearchParams(data)));
    if (u.pathname === "/revoke") {
      log.revoked.push(new URLSearchParams(data).get("token"));
      return send(json(200, {}));
    }
    const auth = (req.headers.authorization || "").replace(/^Bearer /, "");
    if (!tokens.has(auth) || auth === cfg.reject) return send(error(401, "Request had invalid authentication credentials."));
    if (cfg.rateLimit > 0) {
      cfg.rateLimit--;
      return send(error(429, "Too many requests"));
    }
    if (u.pathname === "/batch/gmail/v1") return send(batch(req.headers["content-type"], data));
    let body;
    try {
      body = data ? JSON.parse(data) : undefined;
    } catch {
      return send(error(400, "Bad JSON"));
    }
    send(route(req.method, req.url, body));
  });
});
server.listen(0, "127.0.0.1", () => console.log(`PORT ${server.address().port}`));
process.stdin.on("end", () => process.exit(0));
process.stdin.resume();
