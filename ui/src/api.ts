import { Channel as Stream, invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";

export type Track = { title: string; seconds: number };
export type Album = { id: string; title: string; artist: string; thumb: string; art: string };
export type AlbumDetail = Album & { tracks: Track[] };
/** `track` is the index in the record's tracklist, if the song is on it. */
export type Song = { title: string; artist: string; album: string; art: string; track: number | null };
export type PlayedRecord = Album & { plays: number; last: number };
export type Artist = { id: string; name: string; photo: string; albumCount: number };

export type Shape = "bell" | "lowShelf" | "highShelf" | "lowCut" | "highCut";
export type Band = { id: number; shape: Shape; freq: number; gain: number; q: number };
export type Source = "deck" | "online";
export type Playing = Omit<Song, "track"> & { ad: boolean; playing: boolean; position: number; duration: number };
export type Place = { x: number; y: number; width: number; height: number };

export type AudioState = {
  inputs: string[];
  outputs: string[];
  input: string | null;
  output: string | null;
  inputError: string | null;
  outputError: string | null;
  monitor: boolean;
  monitorVolume: number;
  gain: number;
  mono: boolean;
  rumble: boolean;
  eq: Band[];
  eqOn: boolean;
};
export type Channel = { id: string; name: string; listeners?: number };
export type BotState = {
  status: "offline" | "connecting" | "online" | "error";
  error: string | null;
  chatCommands: boolean;
  name: string | null;
  avatar: string | null;
  guilds: { id: string; name: string; voice: Channel[]; text: Channel[] }[];
  live: boolean;
  since: number | null;
  muted: boolean;
  reconnecting: boolean;
  liveChannel: string | null;
};
export type State = {
  audio: AudioState;
  eqRange: number;
  maxBands: number;
  source: Source;
  /** The virtual audio cable's input, if one is installed. */
  cable: string | null;
  online: { url: string | null; playing: Playing | null };
  bot: BotState;
  now: AlbumDetail | null;
  song: Song | null;
  camera: boolean;
  flipCamera: boolean;
  songId: boolean;
  autoRecord: boolean;
  postSongs: boolean;
  guildId: string | null;
  voiceId: string | null;
  announceId: string | null;
};
export type Frame = {
  rms: [number, number];
  inPeak: number;
  outPeak: number;
  limiting: boolean;
  spectrum: number[];
};

type Bridge = {
  state(): Promise<State>;
  set_audio(changes: Partial<AudioState>): Promise<State>;
  refresh_devices(): Promise<State>;
  search(query: string): Promise<{ artists: Artist[]; albums: Album[] }>;
  artist(id: string): Promise<{ artist: Artist; albums: Album[] }>;
  album(id: string): Promise<AlbumDetail>;
  records(): Promise<PlayedRecord[]>;
  remove_record(id: string): Promise<PlayedRecord[]>;
  put_on(id: string): Promise<State>;
  put_on_manual(text: string): Promise<State>;
  take_off(): Promise<State>;
  wrong_record(): Promise<State>;
  set_source(source: Source): Promise<State>;
  online_open(address: string): Promise<State>;
  online_place(place: Place | null): Promise<null>;
  online_run(action: "back" | "forward" | "reload" | "toggle"): Promise<State>;
  online_close(): Promise<State>;
  open_mixer(): Promise<State>;
  open_cable_site(): Promise<State>;
  set_options(options: Partial<Pick<State, "songId" | "autoRecord" | "postSongs" | "flipCamera">>): Promise<State>;
  save_token(token: string): Promise<State>;
  reconnect(): Promise<State>;
  set_channels(guild: string | null, voice: string | null, announce: string | null): Promise<State>;
  set_camera(on: boolean): Promise<State>;
  go_live(channel: string): Promise<State>;
  stop(): Promise<State>;
  set_muted(muted: boolean): Promise<State>;
};

export const api = new Proxy({} as Bridge, {
  get: (_, method: string) => (...args: unknown[]) => invoke("call", { method, args }),
});

/** A picture's address that canvases and WebGL may read, whatever site it's from. */
export const art = (url: string) => `http://art.localhost/?url=${encodeURIComponent(url)}`;

// Meters update outside React: listeners draw straight to the canvas or SVG.
type Listener = (frame: Frame | null, dt: number) => void;
const listeners = new Set<Listener>();

export function useFrame(listener: Listener) {
  const ref = useRef(listener);
  ref.current = listener;
  useEffect(() => {
    const l: Listener = (f, dt) => ref.current(f, dt);
    listeners.add(l);
    return () => void listeners.delete(l);
  }, []);
}

let latest: Frame | null = null;
const readings = new Stream<Frame | null>();
readings.onmessage = (frame) => (latest = frame);
void invoke("frames", { channel: readings });
let last = performance.now();
requestAnimationFrame(function draw(t) {
  requestAnimationFrame(draw);
  if (t - last < 12) return; // as fast as readings arrive
  const dt = Math.min(0.1, (t - last) / 1000);
  last = t;
  for (const l of listeners) l(latest, dt);
});

/** A control value that answers instantly and sends at most one change per 60 ms. */
export function useLive<T>(value: T, send: (v: T) => void): [T, (v: T) => void] {
  const [local, setLocal] = useState<{ v: T } | null>(null);
  const pending = useRef<{ v: T } | null>(null);
  const timer = useRef<number>(undefined);
  const settle = useRef<number>(undefined);
  const sender = useRef(send);
  sender.current = send;
  const set = useCallback((v: T) => {
    setLocal({ v });
    pending.current = { v };
    timer.current ??= window.setTimeout(() => {
      timer.current = undefined;
      if (pending.current) sender.current(pending.current.v);
      pending.current = null;
    }, 60);
    clearTimeout(settle.current);
    settle.current = window.setTimeout(() => setLocal(null), 1500);
  }, []);
  return [local ? local.v : value, set];
}

export const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
