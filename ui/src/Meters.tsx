import { useRef } from "react";
import { useFrame } from "./api";

const ZERO_VU = -16; // dBFS RMS shown as 0 VU
const SWING = 46;
const amp = (db: number) => 10 ** (db / 20);
const position = (vu: number) => Math.min(1.06, Math.max(0, (amp(vu) - amp(-20)) / (amp(3) - amp(-20))));
const angle = (vu: number) => -SWING + position(vu) * SWING * 2;
const MARKS = [-20, -10, -7, -5, -3, -2, -1, 0, 1, 2, 3];
const LABELLED = [-20, -10, -5, -3, 0, 3];

function arc(from: number, to: number, r: number) {
  const point = (deg: number) => {
    const a = (deg * Math.PI) / 180;
    return `${(100 + r * Math.sin(a)).toFixed(2)} ${(118 - r * Math.cos(a)).toFixed(2)}`;
  };
  return `M${point(from)}A${r} ${r} 0 0 1 ${point(to)}`;
}

function VuFace({ channel, name }: { channel: 0 | 1; name: string }) {
  const needle = useRef<SVGGElement>(null);
  const motion = useRef({ x: 0, v: 0 });
  useFrame((frame, dt) => {
    // A damped spring that takes about 300 ms to settle, like a real VU movement.
    const target = frame ? position(frame.rms[channel] - ZERO_VU) : 0;
    const m = motion.current;
    const steps = Math.max(1, Math.ceil(dt / 0.008));
    for (let i = 0; i < steps; i++) {
      m.v += ((260 * (target - m.x) - 27 * m.v) * dt) / steps;
      m.x += (m.v * dt) / steps;
    }
    needle.current?.setAttribute("transform", `rotate(${(-SWING + m.x * SWING * 2).toFixed(2)} 100 118)`);
  });
  return (
    <svg className="vu" viewBox="0 0 200 108" preserveAspectRatio="xMidYMax meet" role="img" aria-label={`${name} channel VU meter`}>
      <path d={arc(-SWING, angle(0), 80)} className="scale" />
      <path d={arc(angle(0), SWING, 80)} className="scale hot" />
      {MARKS.map((m) => (
        <g key={m} transform={`rotate(${angle(m).toFixed(2)} 100 118)`} className={m > 0 ? "hot" : undefined}>
          <line x1="100" x2="100" y1="38" y2={LABELLED.includes(m) ? 29 : 33} />
          {LABELLED.includes(m) && <text x="100" y="24">{m > 0 ? `+${m}` : Math.abs(m)}</text>}
        </g>
      ))}
      <text x="100" y="74" className="vu-mark">VU</text>
      <g ref={needle}><line x1="102.5" x2="102.5" y1="118" y2="34" className="needle-shadow" /><line x1="100" x2="100" y1="118" y2="31" className="needle" /></g>
      <circle cx="100" cy="118" r="17" className="hub" />
      <text x="14" y="98" className="channel">{name[0]}</text>
      <path d="M-200-300H400V-10Q100 20-200 100Z" className="glass" />
    </svg>
  );
}

export function Meters() {
  const peak = useRef<HTMLElement>(null);
  const clip = useRef<HTMLSpanElement>(null);
  const limit = useRef<HTMLSpanElement>(null);
  const held = useRef({ peak: -100, peakAge: 0, clip: 9, limit: 9 });
  useFrame((frame, dt) => {
    const h = held.current;
    h.peakAge += dt;
    h.clip += dt;
    h.limit += dt;
    const p = frame ? frame.outPeak : -100;
    if (p >= h.peak || h.peakAge > 1.2) {
      h.peak = p;
      h.peakAge = 0;
    }
    if (frame && frame.inPeak > 6) h.clip = 0;
    if (frame?.limiting) h.limit = 0;
    if (peak.current) peak.current.textContent = h.peak > -90 ? `${h.peak.toFixed(1)} dB` : "Silent";
    clip.current?.classList.toggle("on", h.clip < 1);
    limit.current?.classList.toggle("on", h.limit < 0.25);
  });
  return (
    <section className="zone meters" aria-label="Levels">
      <div className="faces">
        <VuFace channel={0} name="Left" />
        <VuFace channel={1} name="Right" />
      </div>
      <div className="readout">
        <span>Peak <b ref={peak}>Silent</b></span>
        <span className="led" ref={limit} title="The limiter is holding peaks back"><i />Limiter</span>
        <span className="led bad" ref={clip} title="The signal is far too hot. Turn the gain down."><i />Too loud</span>
      </div>
    </section>
  );
}
