import { useEffect, useMemo, useRef, useState } from "react";
import { art, type Album, type AlbumDetail, type Song } from "./api";
import { Stage } from "./stage";
import vinyl from "./vinyl.webp";

/** A cover as a cardboard sleeve with its record peeking out. */
export function Sleeve({ album }: { album: Album }) {
  return (
    <div className="sleeve">
      <div className="disc">
        <img src={vinyl} alt="" draggable={false} />
        <div className="label" style={album.thumb ? { backgroundImage: `url("${album.thumb}")` } : undefined} />
      </div>
      <div className="cover">
        {album.thumb ? (
          <img src={album.thumb} alt="" loading="lazy" draggable={false} />
        ) : (
          <div className="plain"><b>{album.title}</b><span>{album.artist}</span></div>
        )}
      </div>
    </div>
  );
}

const DEFAULT_SIDE = 20 * 60;

/** Which side is playing: where it starts, how long it is, and where its tracks end. */
export function sideOf(album: AlbumDetail | null, track: number | null) {
  const lengths = album?.tracks.map((t) => t.seconds) ?? [];
  const total = lengths.reduce((a, b) => a + b, 0);
  const side = total / 2 || DEFAULT_SIDE;
  let at = 0;
  const ends = lengths.map((l) => (at += l));
  const before = track ? ends[track - 1] : 0;
  const flipped = before >= side - 1;
  const gaps = ends.map((e) => (e - (flipped ? side : 0)) / side).filter((g) => g > 0.01 && g < 0.99);
  return { side, before: before - (flipped ? side : 0), gaps };
}

/** How far through the side the needle is. Timed from when the record or track started. */
export function useSideProgress(album: AlbumDetail | null, song: Song | null, spinning: boolean) {
  const started = useRef({ key: "", at: 0 });
  const track = song?.track ?? null;
  const key = `${spinning}/${album?.id}/${track}`;
  if (started.current.key !== key) started.current = { key, at: Date.now() };
  const { side, before } = sideOf(album, track);
  if (!spinning) return 0;
  return Math.min(1, (before + (Date.now() - started.current.at) / 1000) / side);
}

/** The paper label: the cover if there is one, else the names on plain paper. */
async function paint(album: Album, accent: string) {
  const size = 768;
  const canvas = Object.assign(document.createElement("canvas"), { width: size, height: size });
  const ctx = canvas.getContext("2d")!;
  ctx.fillStyle = accent;
  ctx.fillRect(0, 0, size, size);
  const image = album.art || album.thumb ? await load(album.art || album.thumb).catch(() => null) : null;
  if (image) {
    const s = Math.max(size / image.width, size / image.height);
    ctx.drawImage(image, (size - image.width * s) / 2, (size - image.height * s) / 2, image.width * s, image.height * s);
  } else {
    ctx.fillStyle = "#111";
    ctx.textAlign = "center";
    ctx.font = '750 64px "Archivo Variable", sans-serif';
    ctx.fillText(album.title, size / 2, size * 0.27, size * 0.68);
    ctx.font = '500 44px "Archivo Variable", sans-serif';
    ctx.fillText(album.artist, size / 2, size * 0.78, size * 0.6);
  }
  return canvas;
}

async function load(url: string) {
  const img = new Image();
  img.crossOrigin = "anonymous";
  img.src = art(url);
  await img.decode();
  return img;
}

export function Turntable(props: {
  album: Album | null;
  spinning: boolean;
  progress: number;
  gaps: number[];
  accent: string;
  visible: boolean;
}) {
  const { album, spinning, progress, accent } = props;
  const canvas = useRef<HTMLCanvasElement>(null);
  const stage = useRef<Stage | null>(null);
  const [label, setLabel] = useState<{ id: string; canvas: HTMLCanvasElement } | null>(null);
  const [failed, setFailed] = useState(false);
  const gapKey = props.gaps.map((g) => g.toFixed(3)).join();
  const gaps = useMemo(() => props.gaps, [gapKey]);

  useEffect(() => {
    const element = canvas.current!;
    let s: Stage;
    try {
      s = stage.current = new Stage(element);
    } catch (e) {
      console.error(e);
      setFailed(true);
      return;
    }
    s.load("./stage/").catch((e) => {
      console.error(e);
      setFailed(true);
    });
    const box = element.parentElement!;
    const text = box.querySelector(".now");
    const fit = () => s.resize(box.clientWidth, box.clientHeight, (text?.clientWidth ?? 0) + 24);
    const ro = new ResizeObserver(fit);
    ro.observe(box);
    if (text) ro.observe(text);
    return () => {
      ro.disconnect();
      s.dispose();
      stage.current = null;
    };
  }, []);

  useEffect(() => {
    if (!album) return;
    let current = true;
    void paint(album, accent).then((c) => current && setLabel({ id: album.id, canvas: c }));
    return () => {
      current = false;
    };
  }, [album?.id, album?.art, album?.title, accent]);

  useEffect(() => {
    stage.current?.set({
      key: album?.id ?? null, label: label && label.id === album?.id ? label.canvas : null, spinning, progress, gaps, accent,
    });
  }, [album?.id, label, spinning, progress, gaps, accent]);
  useEffect(() => stage.current?.show(props.visible), [props.visible]);

  const drag = useRef<{ x: number; y: number; fromX: number; fromY: number } | null>(null);
  const view = useRef({ x: 0, y: 0 });
  const turn = (x: number, y: number) => {
    view.current = { x: Math.min(1, Math.max(-1, x)), y: Math.min(1, Math.max(-1, y)) };
    stage.current?.turn(view.current.x, view.current.y);
  };
  return (
    <>
      <canvas ref={canvas} className="deck-view" role="img" title="Drag to look around. Double-click to go back."
        aria-label={`Turntable, ${album ? album.title : "no record"}, ${spinning ? "spinning" : "stopped"}`}
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = { x: e.clientX, y: e.clientY, fromX: view.current.x, fromY: view.current.y };
        }}
        onPointerMove={(e) => {
          const d = drag.current;
          if (d) turn(d.fromX - (e.clientX - d.x) / 420, d.fromY - (e.clientY - d.y) / 260);
        }}
        onPointerUp={() => (drag.current = null)}
        onPointerCancel={() => (drag.current = null)}
        onDoubleClick={() => turn(0, 0)} />
      {failed && <p className="problem deck-failed">The 3D turntable couldn't start on this graphics card. Everything else still works.</p>}
    </>
  );
}
