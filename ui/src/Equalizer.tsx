import { useEffect, useRef, useState } from "react";
import { useFrame, useLive, type AudioState, type Band, type Shape } from "./api";
import { Icon, Select, Toggle } from "./controls";
import { FMAX, FMIN, isCut, PRESETS, response, sameBands, SHAPES } from "./eq";

const PAD = 14;
const LINES = [30, 50, 100, 200, 500, 1000, 2000, 5000, 10000];
const CURVE = Array.from({ length: 241 }, (_, i) => FMIN * (FMAX / FMIN) ** (i / 240));
const hz = (f: number) => (f >= 1000 ? `${Number((f / 1000).toFixed(f < 10000 ? 2 : 1))}k` : String(Math.round(f)));
const signed = (v: number) => (v > 0 ? `+${v}` : v < 0 ? `−${-v}` : "0");
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
/** Three significant digits are plenty for a frequency. */
const round = (f: number) => Number(clamp(f, FMIN, FMAX).toPrecision(3));
const half = (db: number) => Math.round(db * 2) / 2;

export function Equalizer(props: {
  audio: AudioState;
  range: number;
  max: number;
  change: (c: Partial<AudioState>) => void;
}) {
  const { audio, range, max, change } = props;
  const [bands, setBands] = useLive(audio.eq, (eq) => change({ eq }));
  const [picked, setPicked] = useState<number | null>(null);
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
  const y = (db: number) => size.h / 2 - (db / range) * (size.h / 2 - PAD);
  const freqAt = (px: number) => round(FMIN * (FMAX / FMIN) ** (px / size.w));
  const gainAt = (py: number) => clamp(half(((size.h / 2 - py) / (size.h / 2 - PAD)) * range), -range, range);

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
    const color = getComputedStyle(c).color;
    const bars = frame?.spectrum ?? levels.current.map(() => -120);
    const step = w / bars.length;
    levels.current = bars.map((db, i) => {
      // Tilt by 3 dB per octave so music reads level across the display.
      const octave = ((i + 0.5) / bars.length) * Math.log2(FMAX / FMIN);
      const target = clamp((db + (octave - 5) * 3 + 78) / 66, 0, 1);
      const was = levels.current[i] ?? 0;
      return target > was ? was + (target - was) * Math.min(1, dt * 30) : Math.max(target, was - dt * 0.9);
    });
    // One smooth shape instead of bars.
    ctx.beginPath();
    ctx.moveTo(0, h);
    levels.current.forEach((v, i) => {
      const next = levels.current[i + 1] ?? v;
      ctx.quadraticCurveTo((i + 0.5) * step, h - v * h, (i + 1) * step, h - ((v + next) / 2) * h);
    });
    ctx.lineTo(w, h);
    ctx.closePath();
    const fill = ctx.createLinearGradient(0, 0, 0, h);
    fill.addColorStop(0, color);
    fill.addColorStop(1, "transparent");
    ctx.fillStyle = fill;
    ctx.fill();
  });

  const edit = (id: number, to: Partial<Band>) => setBands(bands.map((b) => (b.id === id ? { ...b, ...to } : b)));
  const remove = (id: number) => {
    setBands(bands.filter((b) => b.id !== id));
    setPicked(null);
  };
  const add = (freq: number, gain: number) => {
    if (bands.length >= max) return;
    const id = Math.max(0, ...bands.map((b) => b.id)) + 1;
    setBands([...bands, { id, shape: "bell", freq, gain, q: 1.4 }]);
    setPicked(id);
  };
  /** The middle of the widest stretch without a band, for the Add button. */
  const emptiest = () => {
    const at = [FMIN, ...bands.map((b) => b.freq).sort((a, b) => a - b), FMAX].map(Math.log);
    const i = at.slice(1).reduce((best, f, i) => (f - at[i] > at[best + 1] - at[best] ? i : best), 0);
    return round(Math.exp((at[i] + at[i + 1]) / 2));
  };

  const curve = response(bands, CURVE);
  const line = curve.map((db, i) => `${i ? "L" : "M"}${x(CURVE[i]).toFixed(1)} ${y(clamp(db, -range * 1.5, range * 1.5)).toFixed(1)}`).join("");
  const preset = Object.keys(PRESETS).find((k) => sameBands(PRESETS[k], bands)) ?? null;
  const current = bands.find((b) => b.id === picked);
  /** Cuts have no gain, so their handle sits on the zero line and height sets the sharpness. */
  const top = (b: Band) => (isCut(b.shape) ? y(0) - Math.log2(b.q / 0.707) * 14 : y(b.gain));

  return (
    <section className={audio.eqOn ? "zone eq" : "zone eq off"} aria-label="Equalizer">
      <header>
        <h2>Equalizer</h2>
        <button className="quiet small" disabled={bands.length >= max} onClick={() => add(emptiest(), 0)}
          title={bands.length >= max ? `${max} bands is the limit` : "Or double-click the graph"}>
          <Icon name="plus" size={14} /> Add band
        </button>
        <Select label="EQ preset" value={preset} placeholder="Custom"
          options={Object.keys(PRESETS).map((k) => ({ value: k, label: k }))}
          onChange={(k) => { setBands(PRESETS[k]); setPicked(null); }} />
        <Toggle label="On" on={audio.eqOn} onChange={(eqOn) => change({ eqOn })} />
      </header>
      <div className="graph" ref={box}>
        <canvas ref={canvas} />
        <svg width={size.w} height={size.h} onPointerDown={() => setPicked(null)}
          onDoubleClick={(e) => {
            const r = box.current!.getBoundingClientRect();
            add(freqAt(e.clientX - r.left), gainAt(e.clientY - r.top));
          }}>
          <rect width={size.w} height={size.h} fill="transparent" />
          {LINES.map((f) => (
            <g key={f} className="gridline">
              <line x1={x(f)} x2={x(f)} y1="0" y2={size.h} />
              <text x={x(f) + 3} y={size.h - 3}>{hz(f)}</text>
            </g>
          ))}
          {[-12, -6, 0, 6, 12].map((db) => (
            <g key={db} className={db ? "gridline" : "gridline zero"}>
              <line x1="0" x2={size.w} y1={y(db)} y2={y(db)} />
              {db !== 0 && <text x="3" y={y(db) - 3}>{signed(db)}</text>}
            </g>
          ))}
          <path d={`${line}L${size.w} ${y(0)}L0 ${y(0)}Z`} className="area" />
          <path d={line} className="curve" />
          {bands.map((b) => (
            <g key={b.id} className={b.id === picked ? "band picked" : "band"} tabIndex={0} role="slider"
              aria-label={`${SHAPES[b.shape]} at ${hz(b.freq)} hertz`} aria-valuemin={-range} aria-valuemax={range}
              aria-valuenow={b.gain} aria-valuetext={`${b.gain} dB`}
              onFocus={() => setPicked(b.id)}
              onPointerDown={(e) => {
                e.stopPropagation();
                if (e.button) return;
                e.currentTarget.setPointerCapture(e.pointerId);
                drag.current = b.id;
                setPicked(b.id);
              }}
              onPointerMove={(e) => {
                if (drag.current !== b.id) return;
                const r = box.current!.getBoundingClientRect();
                const freq = freqAt(e.clientX - r.left);
                const up = e.clientY - r.top;
                edit(b.id, isCut(b.shape)
                  ? { freq, q: Number(clamp(0.707 * 2 ** ((y(0) - up) / 14), 0.3, 8).toFixed(2)) }
                  : { freq, gain: gainAt(up) });
              }}
              onPointerUp={() => (drag.current = null)}
              onPointerCancel={() => (drag.current = null)}
              onDoubleClick={(e) => { e.stopPropagation(); edit(b.id, { gain: 0 }); }}
              onContextMenu={(e) => { e.preventDefault(); remove(b.id); }}
              onWheel={(e) => edit(b.id, { q: Number(clamp(b.q * (e.deltaY < 0 ? 1.12 : 1 / 1.12), 0.1, 12).toFixed(2)) })}
              onKeyDown={(e) => {
                const gain = { ArrowUp: 0.5, ArrowDown: -0.5, PageUp: 3, PageDown: -3 }[e.key];
                const move = { ArrowRight: 1.04, ArrowLeft: 1 / 1.04 }[e.key];
                if (gain) edit(b.id, { gain: clamp(b.gain + gain, -range, range) });
                else if (move) edit(b.id, { freq: round(b.freq * move) });
                else if (e.key === "Delete" || e.key === "Backspace") remove(b.id);
                else return;
                e.preventDefault();
              }}>
              <circle cx={x(b.freq)} cy={top(b)} r="14" fill="transparent" stroke="none" />
              <circle cx={x(b.freq)} cy={top(b)} r="6.5" className="dot" />
            </g>
          ))}
        </svg>
      </div>
      <div className="inspector">
        {current ? (
          <>
            <Select label="Shape" value={current.shape} onChange={(s) => edit(current.id, { shape: s as Shape })}
              options={Object.entries(SHAPES).map(([value, label]) => ({ value, label }))} />
            <Field key={`f${current.id}`} label="Frequency" unit="Hz" value={current.freq} set={(v) => edit(current.id, { freq: round(v) })} />
            {!isCut(current.shape) && (
              <Field key={`g${current.id}`} label="Gain" unit="dB" value={current.gain}
                set={(v) => edit(current.id, { gain: clamp(half(v), -range, range) })} />
            )}
            <Field key={`q${current.id}`} label="Width (Q)" unit="Q" value={current.q}
              set={(v) => edit(current.id, { q: Number(clamp(v, 0.1, 12).toFixed(2)) })} />
            <button className="quiet small" onClick={() => remove(current.id)}>Remove band</button>
          </>
        ) : (
          <small>Drag a band to any frequency. Scroll on it to change its width, right-click to remove it.</small>
        )}
      </div>
    </section>
  );
}

/** A number that can be typed over, applied with Enter or by leaving the box. */
function Field(props: { label: string; unit: string; value: number; set: (v: number) => void }) {
  const [text, setText] = useState<string | null>(null);
  const apply = () => {
    const v = parseFloat(text ?? "");
    if (Number.isFinite(v)) props.set(v);
    setText(null);
  };
  return (
    <label className="field" title={props.label}>
      <input aria-label={props.label} inputMode="decimal" value={text ?? props.value}
        onFocus={(e) => e.target.select()} onChange={(e) => setText(e.target.value)} onBlur={apply}
        onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); if (e.key === "Escape") setText(null); }} />
      <span>{props.unit}</span>
    </label>
  );
}
