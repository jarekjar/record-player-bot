import { useEffect, useRef, useState } from "react";
import { api, message, type Album, type AlbumDetail, type Artist, type PlayedRecord } from "./api";
import { clock, Icon, Select } from "./controls";
import { Sleeve } from "./Turntable";

type View =
  | { at: "list" }
  | { at: "artist"; artist: Artist; albums: Album[] | null }
  | { at: "album"; album: Album; detail: AlbumDetail | null; from: View };
type Sort = "last" | "plays" | "artist";

function Grid<T extends Album>(props: {
  albums: T[];
  nowId?: string;
  note?: (a: T) => string;
  open: (a: T) => void;
  putOn: (a: T) => void;
  remove?: (a: T) => void;
}) {
  const [asking, setAsking] = useState<string | null>(null);
  return (
    <ul className="grid">
      {props.albums.map((a) => (
        <li key={a.id} className={a.id === props.nowId ? "playing" : undefined}>
          <button className="open" onClick={() => props.open(a)}>
            <Sleeve album={a} />
            <b title={a.title}>{a.title}</b>
            <span>{a.artist || "Unknown artist"}</span>
            {props.note && <small>{props.note(a)}</small>}
          </button>
          <button className="quick" onClick={() => props.putOn(a)} aria-label={`Put on ${a.title}`} title="Put it on">
            <Icon name="play" size={20} />
          </button>
          {props.remove && (
            <button className={asking === a.id ? "trash sure" : "trash"} onBlur={() => setAsking(null)}
              aria-label={`Remove ${a.title} from my records`} title="Remove from my records"
              onClick={() => (asking === a.id ? props.remove!(a) : setAsking(a.id))}>
              {asking === a.id ? "Remove?" : <Icon name="trash" size={16} />}
            </button>
          )}
        </li>
      ))}
    </ul>
  );
}

export function Tracks({ detail, playing }: { detail: AlbumDetail | null; playing?: number | null }) {
  const current = useRef<HTMLLIElement>(null);
  useEffect(() => {
    void current.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [playing]);
  if (!detail?.tracks.length) return null;
  return (
    <ol className="tracks">
      {detail.tracks.map((t, i) => (
        <li key={i} ref={i === playing ? current : undefined} aria-current={i === playing || undefined}><span>{t.title}</span><time>{clock(t.seconds)}</time></li>
      ))}
    </ol>
  );
}

export function Crate(props: {
  nowId?: string;
  lookup: { text: string } | null; // a search started from elsewhere in the app
  putOn: (id: string) => Promise<void>;
  putOnManual: (text: string) => Promise<void>;
}) {
  const { nowId } = props;
  const [tab, setTab] = useState<"search" | "records">("search");
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState("");
  const [sort, setSort] = useState<Sort>("last");
  const [results, setResults] = useState<{ artists: Artist[]; albums: Album[] } | null>(null);
  const [records, setRecords] = useState<PlayedRecord[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [view, setView] = useState<View>({ at: "list" });
  const [putting, setPutting] = useState(false);
  const scroller = useRef<HTMLDivElement>(null);
  const listScroll = useRef(0);

  const loadRecords = () => void api.records().then(setRecords);
  // nowId changes whenever a record goes on, from here or from chat.
  useEffect(loadRecords, [nowId]);

  useEffect(() => {
    const q = query.trim();
    setError(null);
    setBusy(q.length > 1);
    if (q.length < 2) {
      setResults(null);
      return;
    }
    let current = true;
    const timer = setTimeout(async () => {
      try {
        const found = await api.search(q);
        if (current) setResults(found);
      } catch (e) {
        if (current) setError(`Search didn't work. Check your internet connection. (${message(e)})`);
      }
      if (current) setBusy(false);
    }, 350);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [query]);

  useEffect(() => {
    if (scroller.current) scroller.current.scrollTop = view.at === "list" ? listScroll.current : 0;
  }, [view.at]);

  const show = (next: View) => {
    if (view.at === "list") listScroll.current = scroller.current?.scrollTop ?? 0;
    setError(null);
    setView(next);
  };
  const toList = () => {
    listScroll.current = 0;
    setError(null);
    setView({ at: "list" });
  };
  const openAlbum = async (album: Album) => {
    show({ at: "album", album, detail: null, from: view });
    // A missing tracklist isn't worth an error; the record can still go on.
    const detail = await api.album(album.id).catch(() => null);
    setView((v) => (v.at === "album" && v.album.id === album.id ? { ...v, detail } : v));
  };
  const openArtist = async (artist: Artist) => {
    show({ at: "artist", artist, albums: null });
    try {
      const { albums } = await api.artist(artist.id);
      setView((v) => (v.at === "artist" && v.artist.id === artist.id ? { ...v, albums } : v));
    } catch (e) {
      setError(`Couldn't load this artist. (${message(e)})`);
    }
  };
  const remove = async (a: Album) => {
    try {
      setRecords(await api.remove_record(a.id));
    } catch (e) {
      setError(`Couldn't remove it. (${message(e)})`);
    }
  };
  const putOn = async (a: Album) => {
    setPutting(true);
    await props.putOn(a.id);
    setPutting(false);
    loadRecords();
  };

  useEffect(() => {
    if (!props.lookup) return;
    setTab("search");
    setQuery(props.lookup.text);
    toList();
  }, [props.lookup]);

  const wanted = filter.trim().toLowerCase();
  const shown = records
    .filter((r) => `${r.artist} ${r.title}`.toLowerCase().includes(wanted))
    .sort((a, b) =>
      sort === "plays" ? b.plays - a.plays || b.last - a.last
      : sort === "artist" ? a.artist.localeCompare(b.artist) || a.title.localeCompare(b.title)
      : b.last - a.last);
  const searching = tab === "search";

  return (
    <aside className="crate" aria-label="Records">
      <div className="crate-top">
        <div className="tabs" role="tablist">
          <button role="tab" aria-selected={searching} onClick={() => { setTab("search"); toList(); }}>Find a record</button>
          <button role="tab" aria-selected={!searching} onClick={() => { setTab("records"); toList(); }}>
            My records {records.length > 0 && <small>{records.length}</small>}
          </button>
        </div>
        <div className="bar">
          <label className="search">
            <Icon name="search" />
            <input key={tab} autoFocus spellCheck={false} value={searching ? query : filter}
              placeholder={searching ? "Artist or album" : "Filter my records"}
              aria-label={searching ? "Artist or album" : "Filter my records"}
              onChange={(e) => { (searching ? setQuery : setFilter)(e.target.value); toList(); }} />
          </label>
          {!searching && (
            <Select label="Sort by" value={sort} onChange={(v) => setSort(v as Sort)}
              options={[
                { value: "last", label: "Last played" },
                { value: "plays", label: "Most played" },
                { value: "artist", label: "Artist" },
              ]} />
          )}
        </div>
      </div>

      <div className="scroll" ref={scroller} aria-busy={busy}>
        {error && <p className="problem">{error}</p>}
        {view.at !== "list" && (
          <button className="back" onClick={() => { setError(null); setView(view.at === "album" ? view.from : { at: "list" }); }}>
            <Icon name="back" size={16} /> Back
          </button>
        )}

        {view.at === "list" && searching && !results && !error && (
          <p className="hint">{busy ? "Flipping through the bins…" : "Search for an artist or album, then pick the right record."}</p>
        )}
        {view.at === "list" && searching && results && (
          <div className={busy ? "stale" : undefined}>
            {results.artists.length > 0 && (
              <ul className="artists">
                {results.artists.map((a) => (
                  <li key={a.id}>
                    <button onClick={() => openArtist(a)} title={`All records by ${a.name}`}>
                      <img src={a.photo} alt="" />
                      <span>{a.name}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
            <Grid albums={results.albums} nowId={nowId} open={openAlbum} putOn={putOn} />
            <div className="manual">
              <p>{results.albums.length ? "Not here?" : "No records found."} Type it as Artist - Album to play it without artwork.</p>
              <button className="quiet" onClick={() => props.putOnManual(query)}>Put on “{query.trim()}”</button>
            </div>
          </div>
        )}

        {view.at === "list" && !searching && (
          shown.length ? (
            <Grid albums={shown} nowId={nowId} open={openAlbum} putOn={putOn} remove={remove}
              note={(r) => (r.plays === 1 ? "Played once" : `Played ${r.plays} times`)} />
          ) : (
            <p className="hint">{records.length ? "No records match that filter." : "Every record you put on is saved here, ready to pick again."}</p>
          )
        )}

        {view.at === "artist" && (
          <>
            <div className="artist-head"><img src={view.artist.photo} alt="" /><h2>{view.artist.name}</h2></div>
            {view.albums
              ? <Grid albums={view.albums} nowId={nowId} open={openAlbum} putOn={putOn} />
              : !error && <p className="hint">Loading records…</p>}
          </>
        )}

        {view.at === "album" && (
          <div className="detail">
            <Sleeve album={{ ...view.album, thumb: view.album.art || view.album.thumb }} />
            <h2>{view.album.title}</h2>
            <p>{view.album.artist}</p>
            <div className="row">
              <button className="primary" disabled={putting || view.album.id === nowId} onClick={() => putOn(view.album)}>
                {view.album.id === nowId ? "On the platter" : "Put it on"}
              </button>
              {records.some((r) => r.id === view.album.id) && (
                <button className="quiet" onClick={async () => {
                  await remove(view.album);
                  setView(view.from);
                }}>
                  Remove from my records
                </button>
              )}
            </div>
            <Tracks detail={view.detail} />
          </div>
        )}
      </div>
    </aside>
  );
}
