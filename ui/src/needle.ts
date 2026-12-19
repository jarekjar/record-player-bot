import { useRef } from "react";
import type { AlbumDetail, Song } from "./api";

const DEFAULT_SIDE = 20 * 60;

// Turntable geometry, in the SVG's 500 x 400 units.
const ARM = 243.9; // pivot to stylus
const REACH = 263; // pivot to spindle
const REST = 56.8; // degrees from the drawn arm to one pointing at the spindle
const OUTER = 158;
const INNER = 70;

/** Arm rotation that puts the stylus on the groove, from 0 (lead-in) to 1 (by the label). */
export function armAngle(progress: number) {
  const r = OUTER + (INNER - OUTER) * progress;
  const a = Math.acos((ARM ** 2 + REACH ** 2 - r ** 2) / (2 * ARM * REACH));
  return REST - (a * 180) / Math.PI;
}

/** How far through the side the needle is. Timed from when the record or track started. */
export function useSideProgress(album: AlbumDetail | null, song: Song | null, spinning: boolean) {
  const started = useRef({ key: "", at: 0 });
  const track = song?.track ?? null;
  const key = `${spinning}/${album?.id}/${track}`;
  if (started.current.key !== key) started.current = { key, at: Date.now() };

  const lengths = album?.tracks.map((t) => t.seconds) ?? [];
  const side = lengths.reduce((a, b) => a + b, 0) / 2 || DEFAULT_SIDE;
  const before = track === null ? 0 : lengths.slice(0, track).reduce((a, b) => a + b, 0) % side;
  return Math.min(1, (before + (Date.now() - started.current.at) / 1000) / side);
}
