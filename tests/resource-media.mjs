// Exercise the actual document-start function in both CI engines.
import { readFileSync } from "node:fs";

const script = readFileSync(new URL("../ui/resource-media.js", import.meta.url), "utf8");

export async function checkResourceMedia({ check, browser, eq }) {
  for (const [autoplay, defer] of [[true, false], [false, true], [true, true]]) {
    await check(`media controls preserve eager content and explicit playback (autoplay=${autoplay}, defer=${defer})`, async () => {
      const page = await browser.newPage();
      try {
        await page.addInitScript({ content: `(${script})(${autoplay}, ${defer})` });
        await page.route("**/*", route => route.fulfill({
          contentType: "text/html",
          body: `<!doctype html><button>Play</button><img fetchpriority="high"><img loading="eager">
            <audio preload="auto" autoplay></audio><div></div>`,
        }));
        await page.goto("https://media.example.test/");
        await page.evaluate(() => {
          document.querySelector("div").innerHTML = '<video autoplay preload="auto"></video><img><iframe></iframe>';
        });
        eq(await page.evaluate(() => Array.from(document.querySelectorAll("img,iframe"), el => el.getAttribute("loading"))),
          [null, "eager", defer ? "lazy" : null, defer ? "lazy" : null]);
        eq(await page.evaluate(() => Array.from(document.querySelectorAll("audio,video"), el => [el.autoplay, el.preload])),
          Array(2).fill([!autoplay, defer ? "none" : "auto"]));
        const tryPlay = () => page.evaluate(() => {
          let paused = false;
          const video = document.querySelector("video");
          video.pause = () => { paused = true };
          video.dispatchEvent(new Event("play"));
          return paused;
        });
        eq(await tryPlay(), autoplay, "scripted playback blocked");
        await page.click("button");
        eq(await tryPlay(), false, "trusted user interaction allows playback");
      } finally {
        await page.close();
      }
    });
  }
}
