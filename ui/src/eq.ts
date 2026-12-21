import type { Band, Shape } from "./api";

export const FMIN = 20;
export const FMAX = 20000;
const RATE = 48000;

export const SHAPES: Record<Shape, string> = {
  bell: "Bell", lowShelf: "Low shelf", highShelf: "High shelf", lowCut: "Low cut", highCut: "High cut",
};
export const isCut = (s: Shape) => s === "lowCut" || s === "highCut";

const OCTAVES = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
const octaves = (gains: number[]): Band[] =>
  gains.map((gain, i) => ({ id: i + 1, shape: "bell", freq: OCTAVES[i], gain, q: 1.41 }));

export const PRESETS: Record<string, Band[]> = {
  Flat: octaves([0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
  Warm: octaves([1, 2.5, 3, 2, 1, 0, -0.5, -1, -1.5, -2]),
  "Deep bass": octaves([5, 5.5, 4, 1.5, 0, -0.5, 0, 0, 0, 0]),
  Bright: octaves([0, 0, 0, -0.5, -0.5, 0, 1.5, 2.5, 3.5, 4]),
  "Vocal forward": octaves([-2, -1.5, -1, 0, 1.5, 3, 3, 1.5, 0, -0.5]),
  "Worn record": octaves([-2, 0, 1, 1, 0.5, 0, 0, -2, -5, -8]),
  "Late night": octaves([-5, -3, -1, 0.5, 1, 1, 1, 0, -1.5, -3]),
};

export const sameBands = (a: Band[], b: Band[]) =>
  a.length === b.length &&
  a.every((x, i) => x.shape === b[i].shape && x.freq === b[i].freq && x.gain === b[i].gain && x.q === b[i].q);

type Filter = { b: number[]; a: number[] };

/** Filters from the RBJ cookbook. Same maths as src-tauri/src/dsp.rs. */
function filter({ shape, freq, gain, q }: Band): Filter {
  const w = (2 * Math.PI * freq) / RATE;
  const cos = Math.cos(w);
  const alpha = Math.sin(w) / (2 * q);
  const A = 10 ** (gain / 40);
  const r = 2 * Math.sqrt(A) * alpha;
  switch (shape) {
    case "bell":
      return { b: [1 + alpha * A, -2 * cos, 1 - alpha * A], a: [1 + alpha / A, -2 * cos, 1 - alpha / A] };
    case "lowShelf":
      return {
        b: [A * (A + 1 - (A - 1) * cos + r), 2 * A * (A - 1 - (A + 1) * cos), A * (A + 1 - (A - 1) * cos - r)],
        a: [A + 1 + (A - 1) * cos + r, -2 * (A - 1 + (A + 1) * cos), A + 1 + (A - 1) * cos - r],
      };
    case "highShelf":
      return {
        b: [A * (A + 1 + (A - 1) * cos + r), -2 * A * (A - 1 + (A + 1) * cos), A * (A + 1 + (A - 1) * cos - r)],
        a: [A + 1 - (A - 1) * cos + r, 2 * (A - 1 - (A + 1) * cos), A + 1 - (A - 1) * cos - r],
      };
    case "lowCut":
      return { b: [(1 + cos) / 2, -(1 + cos), (1 + cos) / 2], a: [1 + alpha, -2 * cos, 1 - alpha] };
    case "highCut":
      return { b: [(1 - cos) / 2, 1 - cos, (1 - cos) / 2], a: [1 + alpha, -2 * cos, 1 - alpha] };
  }
}

/** Combined response in dB at each frequency. */
export function response(bands: Band[], freqs: number[]) {
  const filters = bands.map(filter);
  return freqs.map((f) => {
    const w = (2 * Math.PI * f) / RATE;
    const [c1, c2, s1, s2] = [Math.cos(w), Math.cos(2 * w), Math.sin(w), Math.sin(2 * w)];
    const power = (k: number[]) => (k[0] + k[1] * c1 + k[2] * c2) ** 2 + (k[1] * s1 + k[2] * s2) ** 2;
    return filters.reduce((db, { b, a }) => db + 10 * Math.log10(Math.max(1e-12, power(b)) / power(a)), 0);
  });
}
