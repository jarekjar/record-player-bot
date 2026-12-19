import { useRef, type ReactNode } from "react";

const ICONS = {
  search: <><circle cx="11" cy="11" r="6.5" /><path d="m16 16 4.5 4.5" /></>,
  back: <path d="M15 5l-7 7 7 7" />,
  play: <path d="M8 5.5v13l10.5-6.5z" fill="currentColor" />,
  refresh: <path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 3.5v4h-4" />,
  sliders: <path d="M4 7h9M17 7h3M4 17h3M11 17h9M15 4.5v5M9 14.5v5" />,
  headphones: <path d="M4 17v-4a8 8 0 0 1 16 0v4M4 15h3v5H5a1 1 0 0 1-1-1zM20 15h-3v5h2a1 1 0 0 0 1-1z" />,
  camera: <path d="M4 7h10.5v10H4zM14.5 11l5.5-3v8l-5.5-3" />,
  close: <path d="M6 6l12 12M18 6L6 18" />,
} satisfies Record<string, ReactNode>;

export function Icon({ name, size = 18 }: { name: keyof typeof ICONS; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8"
      strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {ICONS[name]}
    </svg>
  );
}

export function Toggle(props: { label: string; on: boolean; onChange: (on: boolean) => void; title?: string }) {
  return (
    <button className="toggle" role="switch" aria-checked={props.on} title={props.title}
      onClick={() => props.onChange(!props.on)}>
      <i />
      {props.label}
    </button>
  );
}

export function Select(props: {
  label: string;
  value: string | null;
  options: { value: string; label: string }[];
  placeholder?: string;
  onChange: (value: string) => void;
}) {
  const known = props.options.some((o) => o.value === props.value);
  return (
    <select className="select" aria-label={props.label} title={props.label} value={known ? props.value! : ""}
      onChange={(e) => props.onChange(e.target.value)}>
      {!known && <option value="" disabled>{props.placeholder ?? props.value ?? "Choose"}</option>}
      {props.options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
    </select>
  );
}

const TICKS = Array.from({ length: 11 }, (_, i) => -135 + i * 27);

export function Knob(props: {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  reset: number;
  format: (v: number) => string;
  onChange: (v: number) => void;
}) {
  const { value, min, max, step } = props;
  const drag = useRef<{ y: number; v: number } | null>(null);
  const set = (v: number) => {
    const next = Number((Math.round(Math.min(max, Math.max(min, v)) / step) * step).toFixed(4));
    if (next !== value) props.onChange(next);
  };
  const t = (value - min) / (max - min);
  return (
    <div className="knob">
      <svg viewBox="0 0 100 100" tabIndex={0} role="slider" aria-label={props.label} aria-valuemin={min}
        aria-valuemax={max} aria-valuenow={value} aria-valuetext={props.format(value)}
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = { y: e.clientY, v: value };
        }}
        onPointerMove={(e) => {
          if (drag.current) set(drag.current.v + ((drag.current.y - e.clientY) / 180) * (max - min));
        }}
        onPointerUp={() => (drag.current = null)}
        onPointerCancel={() => (drag.current = null)}
        onDoubleClick={() => set(props.reset)}
        onWheel={(e) => set(value - Math.sign(e.deltaY) * step * 2)}
        onKeyDown={(e) => {
          const by = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1, PageUp: 5, PageDown: -5 }[e.key];
          if (by) {
            e.preventDefault();
            set(value + by * step);
          } else if (e.key === "Home") set(min);
          else if (e.key === "End") set(max);
        }}>
        {TICKS.map((a, i) => (
          <line key={a} x1="50" y1="3" x2="50" y2="9" transform={`rotate(${a} 50 50)`}
            className={i / 10 <= t + 0.001 ? "tick on" : "tick"} />
        ))}
        <circle cx="50" cy="50" r="36" fill="url(#rim)" />
        <circle cx="50" cy="50" r="32" fill="url(#cap)" />
        <line x1="50" y1="22" x2="50" y2="35" className="pointer" transform={`rotate(${-135 + t * 270} 50 50)`} />
      </svg>
      <b>{props.format(value)}</b>
      <span>{props.label}</span>
    </div>
  );
}

/** Gradients shared by every inline SVG. */
export function Defs() {
  return (
    <svg width="0" height="0" style={{ position: "absolute" }} aria-hidden="true">
      <defs>
        <linearGradient id="rim" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#666b75" /><stop offset="1" stopColor="#121317" />
        </linearGradient>
        <linearGradient id="cap" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#2d3036" /><stop offset="1" stopColor="#1a1c20" />
        </linearGradient>
        <linearGradient id="metal" x1="390" y1="0" x2="445" y2="0" gradientUnits="userSpaceOnUse">
          <stop offset="0" stopColor="#9ba0a9" /><stop offset=".75" stopColor="#f4f5f7" /><stop offset="1" stopColor="#7b8089" />
        </linearGradient>
      </defs>
    </svg>
  );
}

export function clock(seconds: number) {
  const s = Math.max(0, Math.floor(seconds));
  const two = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}
