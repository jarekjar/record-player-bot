import { useEffect, useRef, useState } from "react";
import { api, type State } from "./api";
import { clock, Icon } from "./controls";

const SITES = [
  ["YouTube", "https://www.youtube.com"],
  ["YouTube Music", "https://music.youtube.com"],
  ["SoundCloud", "https://soundcloud.com/discover"],
  ["Spotify", "https://open.spotify.com"],
  ["Bandcamp", "https://bandcamp.com/discover"],
];

export function Online({ state, covered, act }: {
  state: State;
  /** Something is on top. The site is a separate layer, so it has to step aside. */
  covered: boolean;
  act: (call: () => Promise<State>) => Promise<boolean>;
}) {
  const { url, playing } = state.online;
  const spot = useRef<HTMLDivElement>(null);
  const [text, setText] = useState<string | null>(null);
  const [opening, setOpening] = useState(false);
  const shown = !!url && !covered;

  useEffect(() => {
    if (!shown) return;
    const place = () => {
      const { x, y, width, height } = spot.current!.getBoundingClientRect();
      void api.online_place({ x, y, width, height });
    };
    place();
    const ro = new ResizeObserver(place);
    ro.observe(spot.current!);
    return () => {
      ro.disconnect();
      void api.online_place(null);
    };
  }, [shown]);

  const open = async (address: string) => {
    if (!address.trim()) return;
    setText(null);
    setOpening(true);
    await act(() => api.online_open(address));
    setOpening(false);
  };
  const run = (action: Parameters<typeof api.online_run>[0]) => void act(() => api.online_run(action));
  const streaming = state.source === "online";
  const heard = state.bot.live || state.audio.monitor;

  return (
    <section className="online-view" aria-label="Online music">
      <div className="browser">
        <form className="address" onSubmit={(e) => { e.preventDefault(); void open(text ?? ""); }}>
          <button type="button" className="icon" disabled={!url} onClick={() => run("back")} aria-label="Back"><Icon name="back" /></button>
          <button type="button" className="icon flip" disabled={!url} onClick={() => run("forward")} aria-label="Forward"><Icon name="back" /></button>
          <button type="button" className="icon" disabled={!url} onClick={() => run("reload")} aria-label="Reload"><Icon name="refresh" size={16} /></button>
          <label className="search">
            <Icon name="search" />
            <input spellCheck={false} aria-label="Search YouTube or paste a link" placeholder="Search YouTube or paste a link"
              value={text ?? url ?? ""} onFocus={(e) => e.target.select()}
              onChange={(e) => setText(e.target.value)} onBlur={() => !text && setText(null)} />
          </label>
          {SITES.map(([name, address]) => (
            <button type="button" key={name} className="quiet" onClick={() => open(address)}>{name}</button>
          ))}
        </form>
        <div className="site" ref={spot}>
          {!url && (
            <div className="empty">
              <h1>Play something online</h1>
              <p>{opening ? "Opening…" : "Pick a site above, or search YouTube. The sound goes through the virtual audio cable to the EQ and Discord."}</p>
            </div>
          )}
        </div>
      </div>

      <aside className="playing-now">
        {playing?.title ? (
          <>
            {playing.art && <img src={playing.art} alt="" />}
            <h2>{playing.title}</h2>
            <p>{playing.artist}</p>
            {playing.duration > 0 && (
              <div className="time">
                <time>{clock(playing.position)}</time>
                <i><b style={{ width: `${Math.min(100, (playing.position / playing.duration) * 100)}%` }} /></i>
                <time>{clock(playing.duration)}</time>
              </div>
            )}
          </>
        ) : (
          <p>{playing?.ad ? "An ad is playing." : "What's playing shows up here, and in Discord while you're live."}</p>
        )}
        {url && (
          <div className="row">
            <button className="primary" onClick={() => run("toggle")}>{playing?.playing ? "Pause" : "Play"}</button>
            <button className="quiet" onClick={() => act(() => api.online_close())}>Close site</button>
          </div>
        )}

        <div className="route">
          {!state.cable ? (
            <>
              <p className="problem">No virtual audio cable is installed, so this sound can't reach Discord yet.</p>
              <button className="quiet" onClick={() => act(() => api.open_cable_site())}>Get VB-CABLE (free)</button>
              <button className="quiet" onClick={() => act(() => api.refresh_devices())}>I installed it</button>
            </>
          ) : !streaming ? (
            <>
              <p>The turntable is the current source.</p>
              <button className="primary" onClick={() => act(() => api.set_source("online"))}>Switch to online</button>
            </>
          ) : (
            <>
              {!heard && <p className="problem">You won't hear anything until you turn on Listen or go live.</p>}
              <button className="quiet" onClick={() => act(() => api.set_source("deck"))}>Switch back to the turntable</button>
            </>
          )}
          {state.cable && (
            <>
              <small>To stream another app, such as Spotify for Windows, set its output to CABLE Input in the volume mixer.</small>
              <button className="quiet" onClick={() => act(() => api.open_mixer())}>Open volume mixer</button>
            </>
          )}
        </div>
      </aside>
    </section>
  );
}
