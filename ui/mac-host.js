// macOS only: gives the UI pages the `chrome.webview` object WebView2 provides on Windows,
// on top of wry's `window.ipc`. Pages call `postMessage(string)` to reach the host, and get
// `message` events whose `data` is what the host sent (it calls `__browserReceive(json)`).
// Built into the app (`include_str!` in src/mac/mod.rs) and run before the page's own scripts.
(() => {
  window.chrome = window.chrome || {};
  // Native dispatch deduplicates listeners and still delivers the state to
  // other controls if one listener throws or unmounts during delivery.
  const webview = new EventTarget();
  webview.postMessage = (m) => window.ipc.postMessage(typeof m === "string" ? m : JSON.stringify(m));
  window.chrome.webview = webview;
  window.__browserReceive = (data) => {
    webview.dispatchEvent(new MessageEvent("message", { data }));
  };
})();
