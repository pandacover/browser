// Limit speculative work to one fixed origin. Never include input, arbitrary
// hostnames or result URLs. Engines decide whether to reuse a warm connection.
let last = -Infinity;
export function prewarmSearch() {
  if (performance.now() - last < 30000 || navigator.onLine === false) return;
  last = performance.now();
  const hint = document.createElement("link");
  hint.rel = "preconnect";
  hint.href = "https://www.google.com";
  document.head.append(hint);
  setTimeout(() => hint.remove(), 10000);
}
