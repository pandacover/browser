// Every browser-owned view paints the same window-sized scene. Only its origin
// and tint change. Keep this isolated from page content and from the Svelte tree.
(() => {
  const root = document.documentElement;
  let layer, current, pending, source = "", texture;
  let frameTimer, frameModel, lastFrame, lastImage;
  // Reserve enough tint for light labels over a white photograph, even when
  // the user picks white at maximum intensity in dark mode.
  function protectedOpacity(value, strength) {
    if (opaque.matches) return 1;
    // The neutral dark strip is 15. Keep a white image (255) at or below 105.
    const minimum = dark.matches ? Math.max(.65, (255 - 105) / ((255 - 15) * (1 - strength))) : .65;
    return minimum + (1 - minimum) * value / 100;
  }

  // The host fills the thin gutters and corner masks outside the webviews.
  // Send the soft color layer only. The host adds the grain at display scale
  // using the same tile as noise() so it stays sharp all around the page.
  function blurRadius(a, page) {
    return a.blur + (page ? 0 : a.material === "frosted" ? 16 : a.material === "glass" ? 5 : 0);
  }

  function frame() {
    if (!frameModel || pending) return;
    const { a, width, height, revision } = frameModel;
    if (!width || !height) return;
    const key = [width, height, revision, dark.matches, opaque.matches].join("/");
    if (key === lastFrame && current === lastImage) return;
    lastFrame = key;
    lastImage = current;
    const canvas = document.createElement("canvas");
    const w = canvas.width = 128, h = canvas.height = 80;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const opacity = opaque.matches ? 100 : a.opacity.toolbar;
    if (current && opacity < 100) {
      const cover = Math.max(width / current.naturalWidth, height / current.naturalHeight) * a.zoom / 100;
      const sw = width / cover, sh = height / cover;
      const blur = blurRadius(a, false) * a.zoom / 100 * Math.sqrt(w * h / (width * height));
      if (blur && "filter" in ctx) ctx.filter = "blur(" + blur + "px)";
      ctx.drawImage(current, (current.naturalWidth - sw) * a.x / 100, (current.naturalHeight - sh) * a.y / 100, sw, sh, 0, 0, w, h);
    }
    let pixels;
    try { pixels = ctx.getImageData(0, 0, w, h).data; }
    catch { pixels = new Uint8ClampedArray(w * h * 4); } // Keep the gradient on restricted local schemes.
    const strength = amount(a, opacity, false) / 100;
    const neutral = dark.matches ? 15 : 250;
    const points = a.points.map(p => ({...p, rgb: [1,3,5].map(i => parseInt(p.color.slice(i,i+2), 16))}));
    const alpha = current ? protectedOpacity(opacity, strength) : 1;
    for (let y = 0, i = 0; y < h; y++) for (let x = 0; x < w; x++) {
      const weights = points.map(p => Math.max(0, 1 - Math.hypot(((x+.5)/w-p.x)/.88, ((y+.5)/h-p.y)/.9)));
      const photo = (1 - alpha) * pixels[i+3] / 255;
      for (let c = 0; c < 3; c++, i++) {
        let rgb = points[0].rgb[c];
        for (let j = points.length - 1; j >= 0; j--) rgb += weights[j] * (points[j].rgb[c] - rgb);
        const shade = neutral + strength * (rgb - neutral);
        pixels[i] = photo * pixels[i] * (1-a.dim*.008) + (1-photo) * shade;
      }
      pixels[i++] = 255;
    }
    window.chrome.webview.postMessage(JSON.stringify({ cmd: "frameScene", revision,
      pixels: btoa(String.fromCharCode(...pixels)) }));
  }

  function amount(a, opacity, page) {
    // A translucent surface over plain color lets the richer underlying color through.
    const boost = dark.matches ? .0003 : .0016;
    return a.intensity * (page ? (dark.matches ? .38 : .54) : .35 + (a.wallpaper ? 0 : (100-opacity) * boost));
  }
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const dark = matchMedia("(prefers-color-scheme: dark)");
  const opaque = matchMedia("(prefers-reduced-transparency: reduce)");
  if (location.pathname.endsWith("/chrome.html")) {
    dark.addEventListener("change", () => window.chrome.webview.postMessage(JSON.stringify({cmd:"displayMode", dark:dark.matches})));
  }
  let active;
  opaque.addEventListener("change", () => {
    if (active) window.__setScenery(...active);
  });
  const css = (name, value) => root.style.setProperty("--scene-" + name, value);

  function noise() {
    if (texture) return texture;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 128;
    const ctx = canvas.getContext("2d");
    const pixels = ctx.createImageData(128, 128);
    let seed = 241;
    for (let i = 0; i < pixels.data.length; i += 4) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      pixels.data.fill(seed >>> 24, i, i + 3);
      pixels.data[i + 3] = 255;
    }
    ctx.putImageData(pixels, 0, 0);
    return texture = 'url("' + canvas.toDataURL() + '")';
  }

  function picture(id, data, animate) {
    if (id === source && (pending || current || !id)) return;
    source = id;
    pending = null;
    const previous = current;
    function retire() {
      if (!previous) return;
      if (animate) {
        previous.style.opacity = "0";
        setTimeout(() => previous.remove(), 230);
      } else previous.remove();
    }
    if (!id) {
      current = null;
      delete root.dataset.picture;
      retire();
      return;
    }
    const img = new Image();
    pending = img;
    img.alt = "";
    img.decoding = "async";
    img.onload = () => {
      if (pending !== img) return;
      pending = null;
      current = img;
      root.dataset.picture = "";
      layer.append(img);
      if (frameModel) frame();
      if (previous && animate) img.animate([{opacity: 0}, {opacity: 1}], {duration: 200});
      retire();
    };
    img.onerror = () => {
      if (pending !== img) return;
      pending = current = null;
      delete root.dataset.picture;
      retire();
      if (frameModel) frame();
    };
    // Keep high-resolution decoding on New Tab. The small, softened chrome
    // views share the gallery resource and retain the same window-relative crop.
    if (/^[a-z]+$/.test(id)) img.src = "wallpapers/" + id + (root.dataset.scene === "page" ? "" : "-thumb") + ".webp";
    else if (data?.startsWith("data:image/jpeg;base64,")) img.src = data;
    else img.onerror();
  }

  window.__setScenery = (role, [width, height, left, top], model, asset) => {
    const a = model.appearance;
    active = a ? [role, [width, height, left, top], model, null] : null;
    if (!a) {
      clearTimeout(frameTimer);
      frameTimer = null;
      frameModel = lastFrame = lastImage = null;
      layer?.remove();
      layer = pending = current = null;
      source = "";
      delete root.dataset.scene;
      delete root.dataset.material;
      delete root.dataset.picture;
      return;
    }
    if (!layer) {
      layer = document.createElement("div");
      layer.id = "window-scene";
      layer.setAttribute("aria-hidden", "true");
      document.body.prepend(layer);
    }
    root.dataset.scene = role;
    root.dataset.material = a.material;
    const page = role === "page";
    const opacity = opaque.matches ? 100 : a.opacity[role];
    // Bound the worst-case contrast of white snow at night and black photos by day.
    const strength = amount(a, opacity, page);
    const veil = page ? 0 : protectedOpacity(opacity, strength / 100);
    const tint = page ? .08 : veil;
    const color = page ? model.page : model.chrome;
    css("surface", model.surface);
    css("base", color);
    css("tabs", a.opacity.tabs + "%");
    css("grain", a.grain / 800);
    css("noise", a.grain ? noise() : "none");
    css("focus", a.x + "% " + a.y + "%");
    css("zoom", a.zoom / 100);
    css("blur", blurRadius(a, page) + "px");
    css("dim", a.dim / 100);
    css("veil", a.wallpaper ? tint : 0);
    const shades = a.points.map(p => "color-mix(in srgb, " + p.color + " " + strength + "%, var(--strip))");
    const shadesAtPoints = a.points.map((p, i) =>
      "radial-gradient(ellipse 88% 90% at " + (100*p.x) + "% " + (100*p.y) + "%, " + shades[i] + ", transparent)");
    css("gradient", [...shadesAtPoints, shades[0]].join(","));
    Object.assign(layer.style, { width: width + "px", height: height + "px", left: -left + "px", top: -top + "px" });
    picture(a.wallpaper, asset, !model.preview && !reduced.matches);
    if (role === "sidebar" && location.pathname.endsWith("/chrome.html")) {
      frameModel = { a, width, height, revision: model.revision };
      // Throttle instead of waiting for the user to finish dragging.
      frameTimer ??= setTimeout(() => {
        frameTimer = null;
        frame();
      }, model.preview ? 32 : 70);
    }
  };
})();
