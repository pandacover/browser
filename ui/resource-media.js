// Injected in the main document at creation. The native engines already know
// when a lazy image/iframe is near the viewport, so no scroll handler or layout
// reads are needed. Speculative requests that have started may still complete.
function conserveMedia(preventAutoplay, deferMedia) {
  "use strict";
  const selector = deferMedia ? "img,iframe,video,audio" : "video,audio";
  let userStarted = false;
  if (preventAutoplay) {
    // Preserve site-specific player controls and keyboard activation, including
    // clicks on the browser's built-in media controls. Do not replace play().
    const allowPlayback = event => {
      if (event.isTrusted) userStarted = true;
    };
    document.addEventListener("pointerdown", allowPlayback, true);
    document.addEventListener("keydown", allowPlayback, true);
    document.addEventListener("play", event => {
      if (!userStarted && event.target instanceof HTMLMediaElement && !event.target.srcObject) {
        event.target.pause();
      }
    }, true);
  }

  function apply(element) {
    if (element instanceof HTMLMediaElement) {
      if (preventAutoplay && !userStarted && element.autoplay) element.autoplay = false;
      if (deferMedia && element.preload !== "none" && element.paused && !element.srcObject) element.preload = "none";
    } else if (deferMedia && !element.hasAttribute("loading") && element.getAttribute("fetchpriority") !== "high") {
      element.setAttribute("loading", "lazy");
    }
  }

  new MutationObserver(records => {
    for (const record of records) {
      if (record.type === "attributes") {
        if (record.target instanceof HTMLMediaElement) apply(record.target);
        continue;
      }
      for (const node of record.addedNodes) {
        if (node.nodeType !== 1 || !node.isConnected) continue;
        if (node.matches(selector)) apply(node);
        if (node.childElementCount) node.querySelectorAll(selector).forEach(apply);
      }
    }
  }).observe(document, { subtree: true, childList: true, attributeFilter: ["autoplay", "preload"] });
}
