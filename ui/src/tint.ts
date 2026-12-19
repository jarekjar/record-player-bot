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
  img.src = src;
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

export async function tint(src: string | undefined, isCurrent: () => boolean) {
  const t = src ? await dominant(src).catch(() => DEFAULT) : DEFAULT;
  if (!isCurrent()) return;
  document.documentElement.style.setProperty("--h", t.h.toFixed(1));
  document.documentElement.style.setProperty("--c", t.c.toFixed(2));
}
