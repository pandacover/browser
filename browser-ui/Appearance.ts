import type { Appearance } from "./bridge";

export const materials = {
  solid: { sidebar: 100, toolbar: 100, tabs: 0, agent: 100 },
  frosted: { sidebar: 74, toolbar: 78, tabs: 12, agent: 82 },
  glass: { sidebar: 44, toolbar: 48, tabs: 8, agent: 56 },
};

export function plain(color: string): Appearance {
  return {
    points: [colorPoint(color)], intensity: 40, grain: 0,
    wallpaper: "", x: 50, y: 50, zoom: 100, dim: 0, blur: 0,
    material: "solid", opacity: { ...materials.solid },
  };
}

export function assetId() {
  // macOS serves the UI on a custom scheme where randomUUID may be unavailable.
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 15) | 64;
  bytes[8] = (bytes[8] & 63) | 128;
  const hex = Array.from(bytes, n => n.toString(16).padStart(2, "0")).join("");
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join("-");
}

export function clamp(value: number, max = 1) {
  return Math.min(max, Math.max(0, value));
}

function hexColor(channels: number[]) {
  return "#" + channels.map(c => Math.round(c).toString(16).padStart(2, "0")).join("");
}

// The field runs from white to a full hue to black. Hex entry also permits
// desaturated colors, so preserve the exact hex until a point is dragged.
export function fieldColor(x: number, y: number) {
  const channel = (k: number) => {
    const hue = Math.abs((6 * x + k) % 6 - 3) - 1;
    const middle = .08 + .84 * clamp(hue);
    return 255 * (y < .5 ? 1 - (1 - middle) * 2 * y : middle * (2 - 2 * y));
  };
  return hexColor([channel(0), channel(4), channel(2)]);
}

export function colorPoint(color: string) {
  const [r, g, b] = [1, 3, 5].map(i => parseInt(color.slice(i, i + 2), 16) / 255);
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const d = max - min;
  const h = !d ? 3 : max === r ? (g - b) / d : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return { color, x: ((h + 6) % 6) / 6, y: 1 - (max + min) / 2 };
}

export function gradient(appearance: Appearance) {
  const colors = appearance.points.map(p => p.color);
  return colors.length === 1 ? colors[0] : `linear-gradient(125deg, ${colors.join(", ")})`;
}

function dimensions(header: DataView): [number, number] | null {
  if (header.byteLength < 30) return null;
  if (header.getUint32(0) === 0x89504e47 && header.getUint32(4) === 0x0d0a1a0a) {
    return [header.getUint32(16), header.getUint32(20)];
  }
  if (header.getUint32(0) === 0x52494646 && header.getUint32(8) === 0x57454250) {
    switch (header.getUint32(12)) {
      case 0x56503858: // VP8X
        return [1 + (header.getUint32(24, true) & 0xffffff), 1 + (header.getUint32(26, true) >>> 8)];
      case 0x56503820: // VP8
        return [header.getUint16(26, true) & 0x3fff, header.getUint16(28, true) & 0x3fff];
      case 0x5650384c: { // VP8L
        const bits = header.getUint32(21, true);
        return [1 + (bits & 0x3fff), 1 + ((bits >>> 14) & 0x3fff)];
      }
    }
  }
  if (header.getUint16(0) === 0xffd8) {
    // Skip JPEG metadata segments up to the first start-of-frame marker.
    let offset = 2;
    while (offset + 9 < header.byteLength && header.getUint8(offset++) === 0xff) {
      const marker = header.getUint8(offset++);
      if (marker === 0xff) { offset--; continue; }
      if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) {
        return [header.getUint16(offset + 5), header.getUint16(offset + 3)];
      }
      const size = header.getUint16(offset);
      if (size < 2) break;
      offset += size;
    }
  }
  return null;
}

export async function importImage(file: File) {
  if (file.size > 32 * 1024 * 1024) throw new Error("Choose an image smaller than 32 MB.");
  const size = dimensions(new DataView(await file.slice(0, 1024 * 1024).arrayBuffer()));
  if (!size) throw new Error("Choose a JPEG, PNG or WebP image.");
  if (Math.max(...size) > 16384 || size[0] * size[1] > 48_000_000) {
    throw new Error("Choose an image up to 48 megapixels and 16,384 pixels per side.");
  }
  const source = URL.createObjectURL(file);
  try {
    const image = new Image();
    image.src = source;
    await image.decode();
    const scale = Math.min(1, 2560 / Math.max(image.naturalWidth, image.naturalHeight));
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(image.naturalWidth * scale));
    canvas.height = Math.max(1, Math.round(image.naturalHeight * scale));
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Couldn’t prepare this image.");
    context.fillStyle = "#f5f5f5";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    for (const quality of [.9, .75, .55]) {
      const data = canvas.toDataURL("image/jpeg", quality);
      if (data.startsWith("data:image/jpeg;base64,") && data.length <= 5_000_000) return data;
    }
    throw new Error("Couldn’t fit this image. Try a smaller photo.");
  } finally {
    URL.revokeObjectURL(source);
  }
}

// Sample only a small bitmap. Pick the dominant bin and a second, visually
// distinct one. Neutral and near-monochrome images get a softer companion.
export function imageColors(image: HTMLImageElement) {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 32;
  const context = canvas.getContext("2d");
  if (!context) return [];
  context.drawImage(image, 0, 0, 32, 32);
  const pixels = context.getImageData(0, 0, 32, 32).data;
  const bins = new Map<number, { count: number; rgb: number[] }>();
  for (let i = 0; i < pixels.length; i += 4) {
    const key = ((pixels[i] >> 5) << 6) | ((pixels[i + 1] >> 5) << 3) | (pixels[i + 2] >> 5);
    const bin = bins.get(key) ?? { count: 0, rgb: [0, 0, 0] };
    bin.count++;
    for (let k = 0; k < 3; k++) bin.rgb[k] += pixels[i + k];
    bins.set(key, bin);
  }
  const colors = Array.from(bins.values()).sort((a, b) => b.count - a.count)
    .map(bin => bin.rgb.map(v => v / bin.count));
  const first = colors[0];
  const second = colors.find(c => Math.hypot(...c.map((v, i) => v - first[i])) > 110);
  const companion = second ?? first.map(v => 170 - v * .35);
  return [first, companion].map(c => hexColor(c.map(v => 45 + .72 * v)));
}
