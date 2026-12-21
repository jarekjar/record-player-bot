import { useCallback, useEffect, useRef, useState } from "react";
import { api, message, useLive, type AudioState, type State } from "./api";
import { clock, Icon, Knob, Select, Toggle } from "./controls";
import { Crate, Tracks } from "./Crate";
import { Equalizer } from "./Equalizer";
import { Meters } from "./Meters";
import { Online } from "./Online";
import { tint } from "./tint";
import { sideOf, Sleeve, Turntable, useSideProgress } from "./Turntable";

/** Resolves to whether the call worked. */
type Act = (call: () => Promise<State>) => Promise<boolean>;
type View = "deck" | "online";
const opts = (names: string[]) => names.map((n) => ({ value: n, label: n }));

export function App() {
  const [state, setState] = useState<State | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [settings, setSettings] = useState(false);
  const [lookup, setLookup] = useState<{ text: string } | null>(null);
  const [view, setView] = useState<View>("deck");
  const [accent, setAccent] = useState("#8fc4ee");
  const changes = useRef(0);

  /** Run a bridge call and adopt the state it returns. */
  const act = useCallback<Act>(async (call) => {
    const mine = ++changes.current;
    try {
      const next = await call();
      if (mine === changes.current) setState(next);
      setProblem(null);
      return true;
    } catch (e) {
      setProblem(message(e));
      return false;
    }
  }, []);

  useEffect(() => {
    let timer = 0;
    let stopped = false;
    const poll = async () => {
      const before = changes.current;
      const next = await api.state().catch(() => null);
      // Skip a poll that raced with a change made here.
      if (next && !stopped && before === changes.current) setState(next);
      if (!stopped) timer = window.setTimeout(poll, 1000);
    };
    void poll();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, []);

  const now = state?.now ?? null;
  const cover = state?.source === "online" ? state.song?.art : now?.thumb;
  useEffect(() => {
    let current = true;
    void tint(cover, () => current).then((c) => c && setAccent(c));
    return () => {
      current = false;
    };
  }, [cover]);

  const spinning = state?.source === "deck" && (!!now || state.bot.live || state.audio.monitor);
  const progress = useSideProgress(now, state?.song ?? null, spinning);

  if (!state) return <div className="boot">Warming up…</div>;
  const { audio, song } = state;
  const change = (c: Partial<AudioState>) => void act(() => api.set_audio(c));

  return (
    <div className="app">
      <Header state={state} view={view} setView={setView} act={act} tell={setNotice} openSettings={() => setSettings(true)} />
      {view === "online" && <Online state={state} covered={settings} act={act} />}
      <main hidden={view !== "deck"}>
        <section className="stage" aria-label="Now spinning">
          <Turntable album={now} spinning={spinning} progress={progress} accent={accent} visible={view === "deck"}
            gaps={sideOf(now, song?.track ?? null).gaps} />
          <div className="now">
            {now ? (
              <>
                <Sleeve key={now.id} album={{ ...now, thumb: now.art }} />
                <h1 className={now.title.length > 30 ? "long" : undefined}>{now.title}</h1>
                <p>{now.artist}</p>
                {state.source === "deck" && state.songId && song?.track !== null && (
                  <div className={song ? "playing-song" : "playing-song waiting"} aria-live="polite">
                    <i><b /><b /><b /></i>
                    <div>
                      <small>{song ? "Now playing" : "Song"}</small>
                      <strong>{song ? song.title : "Listening for it…"}</strong>
                    </div>
                  </div>
                )}
                <Tracks detail={now} playing={song?.track} />
                <div className="row">
                  <button className="quiet" onClick={() => act(() => api.take_off())}>Take it off</button>
                  <button className="quiet" title="Takes it off, removes it from My records, and stops it from being picked again"
                    onClick={() => act(() => api.wrong_record())}>
                    Wrong record
                  </button>
                </div>
              </>
            ) : (
              <>
                <h1>Nothing on the platter</h1>
                <p>Find a record and put it on. You can also go live without one.</p>
              </>
            )}
            {state.source === "deck" && song && song.track === null && (
              <div className="song">
                {song.art && <img src={song.art} alt="" />}
                <div>
                  <small>Hearing</small>
                  <b>{song.title}</b>
                  <span>{song.artist}</span>
                </div>
                {!now && (
                  <button className="quiet" onClick={() => setLookup({ text: `${song.artist} ${song.album || song.title}` })}>
                    Find this record
                  </button>
                )}
              </div>
            )}
          </div>
        </section>
        <Crate nowId={now?.id} lookup={lookup} putOn={async (id) => void (await act(() => api.put_on(id)))}
          putOnManual={async (text) => void (await act(() => api.put_on_manual(text)))} />
      </main>
      <footer className="deck">
        <Source audio={audio} online={state.source === "online"} change={change} refresh={() => act(() => api.refresh_devices())} />
        <Meters />
        <Equalizer audio={audio} range={state.eqRange} max={state.maxBands} change={change} />
        <Listen audio={audio} change={change} />
      </footer>
      {(problem ?? notice) && (
        <div className={`toast${problem ? " bad" : ""}${view === "online" ? " low" : ""}`} role={problem ? "alert" : "status"}>
          {problem ?? notice}
          <button className="icon" onClick={() => { setProblem(null); setNotice(null); }} aria-label="Dismiss"><Icon name="close" size={16} /></button>
        </div>
      )}
      {settings && <Settings state={state} act={act} close={() => setSettings(false)} />}
    </div>
  );
}

function Header({ state, view, setView, act, tell, openSettings }: {
  state: State;
  view: View;
  setView: (view: View) => void;
  act: Act;
  tell: (notice: string) => void;
  openSettings: () => void;
}) {
  const { bot } = state;
  const [busy, setBusy] = useState(false);
  const guild = bot.guilds.find((g) => g.id === state.guildId) ?? bot.guilds[0];
  const voice = guild?.voice.find((c) => c.id === state.voiceId) ?? guild?.voice[0];
  const post = guild?.text.find((c) => c.id === state.announceId);
  const pick = (g: string, v?: string, a?: string) => act(() => api.set_channels(g, v ?? null, a ?? null));
  const run = async (call: () => Promise<State>) => {
    setBusy(true);
    await act(call);
    setBusy(false);
  };

  return (
    <header className="top">
      <div className="brand"><b>Record Player</b><span>by Jared Nimbus</span></div>
      <div className="views" role="tablist">
        {(["deck", "online"] as const).map((v) => (
          <button key={v} role="tab" aria-selected={view === v} onClick={() => setView(v)}>
            {v === "deck" ? "Turntable" : "Online"}
            {state.source === v && <i title="The current source" />}
          </button>
        ))}
      </div>
      <button className={`status ${bot.status}`} onClick={openSettings} title="Settings">
        <i />
        {bot.status === "online" ? bot.name : bot.status === "connecting" ? "Connecting to Discord…" : "Discord isn't connected"}
        <Icon name="sliders" size={16} />
      </button>
      <button className="camera" aria-pressed={state.camera} title="Show this window as a webcam"
        onClick={async () => {
          const on = !state.camera;
          if ((await act(() => api.set_camera(on))) && on)
            tell("Camera is on. In Discord, choose OBS Virtual Camera as your camera. Don't minimize this window.");
        }}>
        <Icon name="camera" size={18} />
        <span>{state.camera ? "Camera on" : "Camera"}</span>
      </button>
      {bot.live ? (
        <div className="live">
          <span className="air"><i />{bot.reconnecting ? "Reconnecting" : "On air"}</span>
          <b>{bot.liveChannel}</b>
          <Elapsed since={bot.since!} />
          <Toggle label="Mute" on={bot.muted} title="Silence the stream while you flip the record"
            onChange={(m) => act(() => api.set_muted(m))} />
          <button className="stop" disabled={busy} onClick={() => run(() => api.stop())}>Stop</button>
        </div>
      ) : (
        <div className="live">
          {guild && (
            <>
              <Select label="Server" value={guild.id} options={bot.guilds.map((g) => ({ value: g.id, label: g.name }))}
                onChange={(g) => pick(g)} />
              <Select label="Voice channel" value={voice?.id ?? null} placeholder="No voice channels"
                options={guild.voice.map((c) => ({ value: c.id, label: c.listeners ? `${c.name} (${c.listeners} in here)` : c.name }))}
                onChange={(v) => pick(guild.id, v, post?.id)} />
              <Select label="Post records in" value={post?.id ?? ""}
                options={[{ value: "", label: "Don't post records" }, ...guild.text.map((c) => ({ value: c.id, label: `Post in #${c.name}` }))]}
                onChange={(a) => pick(guild.id, voice?.id, a || undefined)} />
            </>
          )}
          <button className="primary" disabled={busy || bot.status !== "online" || !voice}
            onClick={() => run(() => api.go_live(voice!.id))}>
            {busy ? "Joining…" : "Go live"}
          </button>
        </div>
      )}
    </header>
  );
}

function Elapsed({ since }: { since: number }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  return <time>{clock(Date.now() / 1000 - since)}</time>;
}

type Panel = { audio: AudioState; change: (c: Partial<AudioState>) => void };

function Source({ audio, online, change, refresh }: Panel & { online: boolean; refresh: () => void }) {
  const [gain, setGain] = useLive(audio.gain, (g) => change({ gain: g }));
  return (
    <section className="zone" aria-label="Input">
      <header>
        <h2>{online ? "Online input" : "Input"}</h2>
        <button className="icon" onClick={refresh} aria-label="Rescan audio devices" title="Rescan audio devices">
          <Icon name="refresh" size={16} />
        </button>
      </header>
      <Select label="Input device" value={audio.input} options={opts(audio.inputs)} onChange={(input) => change({ input })} />
      {audio.inputError && <p className="problem">{audio.inputError}</p>}
      <div className="controls">
        <Knob label="Gain" value={gain} min={-12} max={30} step={0.5} reset={0} onChange={setGain}
          format={(v) => `${v > 0 ? "+" : ""}${v.toFixed(1)} dB`} />
        <div className="toggles">
          {!online && <Toggle label="Rumble filter" on={audio.rumble} title="Cuts motor noise and warp wobble below 25 Hz"
            onChange={(rumble) => change({ rumble })} />}
          <Toggle label="Mono" on={audio.mono} title="Best for mono pressings" onChange={(mono) => change({ mono })} />
        </div>
      </div>
    </section>
  );
}

function Listen({ audio, change }: Panel) {
  const [volume, setVolume] = useLive(audio.monitorVolume, (v) => change({ monitorVolume: v }));
  return (
    <section className="zone" aria-label="Live listen">
      <header><h2>Live listen</h2></header>
      <Select label="Listen on" value={audio.output} options={opts(audio.outputs)} onChange={(output) => change({ output })} />
      {audio.outputError && <p className="problem">{audio.outputError}</p>}
      <div className="controls">
        <Knob label="Volume" value={volume} min={0} max={1} step={0.01} reset={0.7} onChange={setVolume}
          format={(v) => `${Math.round(v * 100)}%`} />
        <button className="listen" aria-pressed={audio.monitor} onClick={() => change({ monitor: !audio.monitor })}>
          <Icon name="headphones" size={26} />
          {audio.monitor ? "Listening" : "Listen"}
        </button>
      </div>
    </section>
  );
}

function Settings({ state, act, close }: { state: State; act: Act; close: () => void }) {
  const { bot } = state;
  const dialog = useRef<HTMLDialogElement>(null);
  const [token, setToken] = useState("");
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return (
    <dialog ref={dialog} onClose={close}>
      <h2>Discord</h2>
      <p>
        {bot.status === "online" ? `Signed in as ${bot.name}.`
          : bot.status === "connecting" ? "Connecting…"
          : bot.error ?? "No bot is connected."}
      </p>
      {!bot.chatCommands && (
        <p className="problem">
          Chat commands are off. To use !spin and !nospin, turn on Message Content Intent for the bot in the Discord
          Developer Portal, then reconnect.
        </p>
      )}
      <form onSubmit={(e) => {
        e.preventDefault();
        void act(() => api.save_token(token));
        setToken("");
      }}>
        <label>
          Bot token
          <input type="password" autoComplete="off" value={token} onChange={(e) => setToken(e.target.value)} />
        </label>
        <small>A new token replaces the current one. It's kept in Windows Credential Manager.</small>
        <div className="row">
          <button className="primary" disabled={!token.trim()}>Save and connect</button>
          <button type="button" className="quiet" onClick={() => act(() => api.reconnect())}>Reconnect</button>
        </div>
      </form>
      <h2>Song recognition</h2>
      <p>While a record plays, the app sends audio fingerprints to Shazam to find out which song it is.</p>
      <div className="options">
        <Toggle label="Recognize songs" on={state.songId} onChange={(songId) => act(() => api.set_options({ songId }))} />
        {state.songId && (
          <>
            <Toggle label="Change the record when a different one is playing" on={state.autoRecord}
              onChange={(autoRecord) => act(() => api.set_options({ autoRecord }))} />
            <Toggle label="Start a new post for each song instead of updating the last one" on={state.postSongs}
              onChange={(postSongs) => act(() => api.set_options({ postSongs }))} />
          </>
        )}
      </div>
      <h2>Camera</h2>
      <p>Discord mirrors your own preview. Everyone else sees it the right way round, so only flip it if they say it's backwards.</p>
      <div className="options">
        <Toggle label="Flip the picture" on={state.flipCamera}
          onChange={(flipCamera) => act(() => api.set_options({ flipCamera }))} />
      </div>
      <button className="quiet" onClick={() => dialog.current?.close()}>Done</button>
      <p className="credits">
        Turntable: “Pioneer PLX-1000 Turntable Ltd. (Remastered)” by mateuszkolakowski. Record: “12" Vinyl Record” by
        AleixoAlonso. Both from Sketchfab, CC BY 4.0, modified. Wood and lighting from Poly Haven, CC0.
      </p>
    </dialog>
  );
}
