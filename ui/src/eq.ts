export const BANDS = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
export const RANGE = 12;
const Q = 1.41;
const RATE = 48000;

export const PRESETS: Record<string, number[]> = {
  Flat: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
  Warm: [1, 2.5, 3, 2, 1, 0, -0.5, -1, -1.5, -2],
  "Deep bass": [5, 5.5, 4, 1.5, 0, -0.5, 0, 0, 0, 0],
  Bright: [0, 0, 0, -0.5, -0.5, 0, 1.5, 2.5, 3.5, 4],
  "Vocal forward": [-2, -1.5, -1, 0, 1.5, 3, 3, 1.5, 0, -0.5],
  "Worn record": [-2, 0, 1, 1, 0.5, 0, 0, -2, -5, -8],
  "Late night": [-5, -3, -1, 0.5, 1, 1, 1, 0, -1.5, -3],
};

/** Combined response in dB. Same peaking filters as recordplayer/dsp.py. */
export function response(gains: number[], freq: number) {
  let db = 0;
  const w = (2 * Math.PI * freq) / RATE;
  const c1 = Math.cos(w), c2 = Math.cos(2 * w), s1 = Math.sin(w), s2 = Math.sin(2 * w);
  gains.forEach((g, i) => {
    if (!g) return;
    const w0 = (2 * Math.PI * BANDS[i]) / RATE;
    const alpha = Math.sin(w0) / (2 * Q);
    const a = 10 ** (g / 40);
    const mid = -2 * Math.cos(w0);
    const mag = (k0: number, k2: number) => (k0 + mid * c1 + k2 * c2) ** 2 + (mid * s1 + k2 * s2) ** 2;
    db += 10 * Math.log10(mag(1 + alpha * a, 1 - alpha * a) / mag(1 + alpha / a, 1 - alpha / a));
  });
  return db;
}
