// Run: node tests/address.test.js
const assert = require("node:assert/strict");
const { addressToUrl, SEARCH_URL } = require("../ui/address.js");

const q = (s) => SEARCH_URL + encodeURIComponent(s);
const cases = [
  ["", null],
  ["   ", null],
  ["example.com", "https://example.com"],
  ["  example.com  ", "https://example.com"],
  ["github.com/rust-lang/rust", "https://github.com/rust-lang/rust"],
  ["sub.domain.co.uk/path?x=1#y", "https://sub.domain.co.uk/path?x=1#y"],
  ["example.com:8080", "https://example.com:8080"],
  ["example.com:8080/x", "https://example.com:8080/x"],
  ["https://example.com", "https://example.com"],
  ["HTTP://Example.com", "HTTP://Example.com"],
  ["about:blank", "about:blank"],
  ["edge://settings", "edge://settings"],
  ["file:///C:/Users/me/a.html", "file:///C:/Users/me/a.html"],
  ["mailto:someone@example.com", "mailto:someone@example.com"],
  ["localhost", "http://localhost"],
  ["localhost:3000", "http://localhost:3000"],
  ["localhost:3000/api?q=1", "http://localhost:3000/api?q=1"],
  ["127.0.0.1:8080", "http://127.0.0.1:8080"],
  ["192.168.1.1", "http://192.168.1.1"],
  ["[::1]:5173", "http://[::1]:5173"],
  ["myserver:9000", "https://myserver:9000"],
  ["rust", q("rust")],
  ["how to write rust", q("how to write rust")],
  ["what is 2+2?", q("what is 2+2?")],
  ["c++", q("c++")],
  ["user@example.com", q("user@example.com")],
  ["c:\\temp", q("c:\\temp")],
  ["javascript:alert(1)", q("javascript:alert(1)")],
  ["3.14", q("3.14")],
];

let failed = 0;
for (const [input, expected] of cases) {
  try {
    assert.equal(addressToUrl(input), expected);
  } catch {
    failed++;
    console.error(`FAIL ${JSON.stringify(input)}: got ${JSON.stringify(addressToUrl(input))}, want ${JSON.stringify(expected)}`);
  }
}
console.log(`${cases.length - failed}/${cases.length} address cases passed`);

// The composer's "@" (ui/composer.js) must not take an address or an email for a mention: only
// an "@" that starts a word opens the mention menu. [text, caret (null: the end), expected, taken].
const { mentionAt, promptAt, promptFromText, promptToText } = require("../ui/composer.js");
const mentionCases = [
  ["user@example.com", null, null],
  ["mailto:someone@example.com", null, null],
  ["https://user:pw@host.example/", null, null],
  ["name@", null, null],
  ["@", null, { start: 0, query: "" }],
  ["compare @fli", null, { start: 8, query: "fli" }],
  ["compare @Flights to", null, { start: 8, query: "Flights to" }],
  ["(@work", null, { start: 1, query: "work" }],
  ["line one\n@x", null, { start: 9, query: "x" }],
  ["@a\nb", null, null],
  ["@first then @", null, { start: 12, query: "" }],
  ["@first then", null, null, [0]],
  ["@abc", 2, { start: 0, query: "a" }],
];
let mentionFailed = 0;
for (const [text, caret, want, taken] of mentionCases) {
  const got = mentionAt(text, caret ?? text.length, taken);
  try {
    assert.deepEqual(got, want);
  } catch {
    mentionFailed++;
    console.error(`FAIL mentionAt ${JSON.stringify(text)}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
  }
}
// "/" only at the very start of the box.
assert.deepEqual(promptAt("/tri", 4), { start: 0, query: "tri" });
assert.equal(promptAt("a /tri", 6), null);
assert.equal(promptAt("/tri\nmore", 9), null);
assert.equal(promptAt("https://x", 9), null);
// Sharing a prompt as text (the same format as src/prompts.rs).
const shared = promptToText("Triage inbox ✉", "Go through {when}\n- label");
assert.equal(shared, "/prompt Triage inbox ✉\nGo through {when}\n- label");
assert.deepEqual(promptFromText("```\r\n" + shared.replace(/\n/g, "\r\n") + "\r\n```"), { name: "Triage inbox ✉", text: "Go through {when}\n- label" });
assert.equal(promptFromText("/prompt \ntext"), null);
assert.equal(promptFromText("hello"), null);
console.log(`${mentionCases.length - mentionFailed}/${mentionCases.length} mention cases passed`);
process.exit(failed || mentionFailed ? 1 : 0);
