// Readiness only. Page data still goes through the full screened snapshot.
// 0 = parsing, 1 = wait for load, 2 = enough visible content for an early read.
(() => {
  if (document.readyState === "loading") return 0;
  const root = document.querySelector("main,[role=main]") || document.querySelector("article") || document.body;
  if (!root || !root.getClientRects().length || root.closest('[aria-busy="true"]')) return 1;
  return (root.innerText || "").trim().length >= 320 ? 2 : 1;
})()
