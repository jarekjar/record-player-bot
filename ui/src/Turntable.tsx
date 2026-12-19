import type { Album } from "./api";
import { armAngle } from "./needle";

/** The black disc. The sheen stays still while the grooves and label turn. */
export function Disc({ art, spinning }: { art?: string; spinning: boolean }) {
  return (
    <div className={spinning ? "disc spinning" : "disc"}>
      <div className="turning">
        <div className="label" style={art ? { backgroundImage: `url("${art}")` } : undefined} />
      </div>
      <div className="sheen" />
      <div className="spindle" />
    </div>
  );
}

/** A cover as a cardboard sleeve with a spinning record peeking out of it. */
export function Sleeve({ album }: { album: Album }) {
  return (
    <div className="sleeve">
      <Disc art={album.thumb} spinning />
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

const ARM = "M432 84 V236 Q432 262 420 282 L407 305";

export function Turntable(props: { album: Album | null; spinning: boolean; progress: number }) {
  const { album, spinning, progress } = props;
  return (
    <div className="turntable" role="img"
      aria-label={`Turntable, ${album ? album.title : "no record"}, ${spinning ? "spinning" : "stopped"}`}>
      <div className="platter">
        <div className={spinning ? "strobe spinning" : "strobe"} />
        {spinning ? <Disc key={album?.id} art={album?.art} spinning /> : <div className="mat" />}
      </div>
      <svg viewBox="0 0 500 400" aria-hidden="true">
        <circle cx="432" cy="84" r="40" fill="#0d0e11" stroke="#30343b" />
        <circle cx="432" cy="84" r="31" fill="url(#rim)" />
        <g className={spinning ? "tonearm down" : "tonearm"}
          style={{ transform: `rotate(${spinning ? armAngle(progress).toFixed(2) : -9}deg)` }}>
          <path d="M432 84 V46" stroke="#7b8089" strokeWidth="7" />
          <rect x="420" y="22" width="24" height="28" rx="4" fill="#2d3036" stroke="#565b65" />
          <path d={ARM} className="arm-shadow" transform="translate(6 8)" />
          <path d={ARM} className="arm-tube" />
          <path d="M412 294 l12 7 -16 29 -14 -8 z" fill="#17181c" stroke="#666b75" />
          <path className="stylus" d="M398 324 l8 4.5" />
          <circle cx="432" cy="84" r="17" fill="url(#metal)" />
          <circle cx="432" cy="84" r="7" fill="#24262b" />
        </g>
        <rect x="474" y="226" width="10" height="120" rx="5" fill="#08090b" stroke="#30343b" />
        <rect x="468" y="277" width="22" height="18" rx="3" fill="url(#rim)" />
      </svg>
      <div className="speed">33⅓<i className={spinning ? "on" : undefined} /></div>
      <div className="signature">Jared Nimbus</div>
    </div>
  );
}
