import { useEffect, useRef, useState } from "react";
import { useFrame, useLive, type AudioState } from "./api";
import { Select, Toggle } from "./controls";
import { BANDS, PRESETS, RANGE, response } from "./eq";

const FMIN = 20;
const FMAX = 20000;
const PAD = 16;
const hz = (f: number) => (f >= 1000 ? `${f / 1000}k` : String(f));
const signed = (v: number) => (v > 0 ? `+${v}` : v < 0 ? `−${-v}` : "0");
const CURVE = Array.from({ length: 121 }, (_, i) => FMIN * (FMAX / FMIN) ** (i / 120));

export function Equalizer(props: { audio: AudioState; change: (c: Partial<AudioState>) => void }) {
  const { audio, change } = props;
  const [gains, setGains] = useLive(audio.eq, (eq) => change({ eq }));
  const box = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const levels = useRef<number[]>([]);
  const drag = useRef<number | null>(null);
  const [size, setSize] = useState({ w: 480, h: 150 });

  useEffect(() => {
    const ro = new ResizeObserver(([e]) => setSize({ w: e.contentRect.width, h: e.contentRect.height }));
    ro.observe(box.current!);
    return () => ro.disconnect();
  }, []);

  const x = (f: number) => (Math.log(f / FMIN) / Math.log(FMAX / FMIN)) * size.w;
  const y = (db: number) => size.h / 2 - (db / RANGE) * (size.h / 2 - PAD);

  useFrame((frame, dt) => {
    const c = canvas.current;
    if (!c) return;
    const dpr = window.devicePixelRatio;
    const w = Math.round(size.w * dpr);
    const h = Math.round(size.h * dpr);
    if (c.width !== w || c.height !== h) {
      c.width = w;
      c.height = h;
    }
    const ctx = c.getContext("2d")!;
    ctx.clearRect(0, 0, w, h);
    ctx.fillStyle = getComputedStyle(c).color;
    const bands = frame?.spectrum ?? levels.current.map(() => -120);
    const step = w / bands.length;
    levels.current = bands.map((db, i) => {
      // Tilt by 3 dB per octave so music reads level across the display.
      const octave = ((i + 0.5) / bands.length) * Math.log2(FMAX / FMIN);
      const target = Math.min(1, Math.max(0, (db + (octave - 5) * 3 + 78) / 66));
      const was = levels.current[i] ?? 0;
      const next = target > was ? was + (target - was) * Math.min(1, dt * 30) : Math.max(target, was - dt * 0.9);
      ctx.fillRect(i * step + dpr, h - next * h, step - 2 * dpr, next * h);
      return next;
    });
  });

  const setBand = (i: number, db: number) => {
    const v = Math.round(Math.min(RANGE, Math.max(-RANGE, db)) * 2) / 2;
    if (v !== gains[i]) setGains(gains.map((g, j) => (j === i ? v : g)));
  };
  const line = CURVE.map((f, i) => `${i ? "L" : "M"}${x(f).toFixed(1)} ${y(response(gains, f)).toFixed(1)}`).join("");
  const preset = Object.keys(PRESETS).find((k) => PRESETS[k].every((g, i) => g === gains[i])) ?? null;

  return (
    <section className={audio.eqOn ? "zone eq" : "zone eq off"} aria-label="Equalizer">
      <header>
        <h2>Equalizer</h2>
        <Select label="EQ preset" value={preset} placeholder="Custom"
          options={Object.keys(PRESETS).map((k) => ({ value: k, label: k }))}
          onChange={(k) => setGains(PRESETS[k])} />
        <Toggle label="On" on={audio.eqOn} onChange={(eqOn) => change({ eqOn })} />
      </header>
      <div className="graph" ref={box}>
        <canvas ref={canvas} />
        <svg width={size.w} height={size.h}>
          {[-12, -6, 0, 6, 12].map((db) => (
            <g key={db} className={db ? "gridline" : "gridline zero"}>
              <line x1="0" x2={size.w} y1={y(db)} y2={y(db)} />
              {db !== 0 && <text x="4" y={y(db) - 3}>{signed(db)}</text>}
            </g>
          ))}
          <path d={`${line}L${size.w} ${y(0)}L0 ${y(0)}Z`} className="area" />
          <path d={line} className="curve" />
          {BANDS.map((f, i) => (
            <g key={f} className="band" tabIndex={0} role="slider" aria-label={`${hz(f)} hertz`}
              aria-valuemin={-RANGE} aria-valuemax={RANGE} aria-valuenow={gains[i]} aria-valuetext={`${gains[i]} dB`}
              aria-orientation="vertical"
              onPointerDown={(e) => {
                e.currentTarget.setPointerCapture(e.pointerId);
                drag.current = i;
              }}
              onPointerMove={(e) => {
                if (drag.current !== i) return;
                const fromTop = e.clientY - box.current!.getBoundingClientRect().top;
                setBand(i, ((size.h / 2 - fromTop) / (size.h / 2 - PAD)) * RANGE);
              }}
              onPointerUp={() => (drag.current = null)}
              onPointerCancel={() => (drag.current = null)}
              onDoubleClick={() => setBand(i, 0)}
              onKeyDown={(e) => {
                const by = { ArrowUp: 0.5, ArrowRight: 0.5, ArrowDown: -0.5, ArrowLeft: -0.5, PageUp: 3, PageDown: -3 }[e.key];
                if (by) {
                  e.preventDefault();
                  setBand(i, gains[i] + by);
                } else if (e.key === "Home") setBand(i, 0);
              }}>
              <rect x={x(f) - 18} y="0" width="36" height={size.h} fill="transparent" />
              <line x1={x(f)} x2={x(f)} y1={y(0)} y2={y(gains[i])} />
              <circle cx={x(f)} cy={y(gains[i])} r="6.5" />
              <text x={x(f)} y={y(gains[i]) + (gains[i] > 8 ? 21 : -12)}>{signed(gains[i])}</text>
            </g>
          ))}
        </svg>
      </div>
      <div className="freqs" aria-hidden="true">
        {BANDS.map((f) => <span key={f} style={{ left: x(f) }}>{hz(f)}</span>)}
      </div>
    </section>
  );
}
