import { art } from "./api";

/** Tune the app's hue to a record cover. Black-and-white covers give a neutral theme. */
const DEFAULT = { h: 235, c: 1 };

function oklabAB(r: number, g: number, b: number) {
  const lin = (v: number) => ((v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  r = lin(r);
  g = lin(g);
  b = lin(b);
  const l = Math.cbrt(0.4122 * r + 0.5363 * g + 0.0515 * b);
  const m = Math.cbrt(0.2119 * r + 0.6807 * g + 0.1074 * b);
  const s = Math.cbrt(0.0883 * r + 0.2817 * g + 0.63 * b);
  return [1.978 * l - 2.4286 * m + 0.4506 * s, 0.0259 * l + 0.7828 * m - 0.8087 * s];
}

async function dominant(src: string) {
  const img = new Image();
  img.crossOrigin = "anonymous";
  img.src = art(src);
  await img.decode();
  const n = 40;
  const canvas = Object.assign(document.createElement("canvas"), { width: n, height: n });
  const ctx = canvas.getContext("2d")!;
  ctx.drawImage(img, 0, 0, n, n);
  const px = ctx.getImageData(0, 0, n, n).data;
  const bins = Array.from({ length: 24 }, () => ({ w: 0, a: 0, b: 0 }));
  let total = 0;
  for (let i = 0; i < px.length; i += 4) {
    const [a, b] = oklabAB(px[i], px[i + 1], px[i + 2]);
    const chroma = Math.hypot(a, b);
    total += chroma;
    const bin = bins[Math.floor((Math.atan2(b, a) / (2 * Math.PI) + 1) * 24) % 24];
    bin.w += chroma;
    bin.a += a;
    bin.b += b;
  }
  const top = bins.reduce((x, y) => (y.w > x.w ? y : x));
  const h = (Math.atan2(top.b, top.a) * 180) / Math.PI;
  return { h: (h + 360) % 360, c: Math.min(1, total / (n * n) / 0.04) };
}

/** Returns the accent colour, or null if a newer cover has taken over. */
export async function tint(src: string | undefined, isCurrent: () => boolean) {
  const t = src ? await dominant(src).catch(() => DEFAULT) : DEFAULT;
  if (!isCurrent()) return null;
  document.documentElement.style.setProperty("--h", t.h.toFixed(1));
  document.documentElement.style.setProperty("--c", t.c.toFixed(2));
  return hex(0.82, 0.12 * t.c, t.h);
}

/** The same colour as CSS oklch(), for the 3D scene. */
function hex(l: number, c: number, h: number) {
  const a = c * Math.cos((h * Math.PI) / 180);
  const b = c * Math.sin((h * Math.PI) / 180);
  const [x, y, z] = [l + 0.3963 * a + 0.2158 * b, l - 0.1056 * a - 0.0639 * b, l - 0.0895 * a - 1.2915 * b].map((v) => v ** 3);
  const rgb = [4.0767 * x - 3.3077 * y + 0.231 * z, -1.2684 * x + 2.6098 * y - 0.3413 * z, -0.0042 * x - 0.7034 * y + 1.7076 * z];
  return `#${rgb
    .map((v) => Math.min(1, Math.max(0, v)))
    .map((v) => Math.round((v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055) * 255).toString(16).padStart(2, "0"))
    .join("")}`;
}
