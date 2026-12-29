// Turns what the user typed in the address bar into a URL to load.
// No DOM access here, so it can be unit-tested with node: `node tests/address.test.js`.

const SEARCH_URL = "https://www.google.com/search?q=";
const KNOWN_SCHEMES = ["http", "https", "file", "about", "edge", "data", "blob", "view-source", "mailto", "ftp"];

// Keep the intent separate from the destination. A pasted Google results URL
// is an address too, even when it begins with SEARCH_URL.
function addressIntent(input) {
  const text = input.trim();
  if (!text) return null;
  const search = () => ({ isSearch: true, url: SEARCH_URL + encodeURIComponent(text.toWellFormed?.() ?? text) });
  const go = (url) => ({ isSearch: false, url });

  // The platform URL parser handles internationalized hosts and spaces in a
  // copied path. Avoid joining lines of a multiline search into one URL.
  if (/^https?:\/\//i.test(text) && /[^\x21-\x7e]/.test(text) && !/[\r\n\t]/.test(text)) {
    try { return go(new URL(text).href); } catch { return search(); }
  }
  if (/\s/.test(text)) return search();

  // localhost, IPv4 and bracketed IPv6, with optional port and path: plain http.
  if (/^(localhost|(\d{1,3}\.){3}\d{1,3}|\[[0-9a-f:.]+\])(:\d+)?([/?#].*)?$/i.test(text)) {
    return go("http://" + text);
  }

  // Explicit scheme (https://x, about:blank, mailto:x). "example.com:8080" is a port, not a scheme.
  const scheme = /^([a-z][a-z0-9+.-]*):(.*)$/i.exec(text);
  if (scheme) {
    const isPort = /^\d+([/?#]|$)/.test(scheme[2]);
    if (!isPort && (KNOWN_SCHEMES.includes(scheme[1].toLowerCase()) || scheme[2].startsWith("//"))) {
      return go(text);
    }
  }

  // host.tld[:port][/path] or host:port[/path]
  const domain = /^([a-z0-9-]+\.)+[a-z][a-z0-9-]+\.?(:\d+)?([/?#].*)?$/i;
  if (domain.test(text) || /^[a-z0-9-]+:\d+([/?#].*)?$/i.test(text)) return go("https://" + text);
  const authority = text.split(/[/?#]/, 1)[0];
  if (/[^\x00-\x7f]/.test(authority) && !/[@\\%]/.test(authority)) {
    try {
      const url = new URL("https://" + text);
      if (domain.test(url.host)) return go(url.href);
    } catch {}
  }

  return search();
}

function addressToUrl(input) {
  return addressIntent(input)?.url ?? null;
}

if (typeof module !== "undefined") module.exports = { addressToUrl, SEARCH_URL };
