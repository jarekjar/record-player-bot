# Record Player

A Windows app that streams your turntable, or music from the web, to a Discord voice channel. By Jared Nimbus.

![The turntable, the current song, and saved records](docs/main.webp)

Version 1 was a Python app with a React interface. This version is ported to Rust: the audio engine, the Discord bot, and song recognition are all native now, and the window runs on [Tauri](https://tauri.app). The interface is still React, with a new 3D turntable. In a rough side-by-side, the main process went from 1.3 GB of memory to 14 MB. The Python version is on the [`desktop-ui`](https://github.com/jarekjar/record-player-bot/tree/desktop-ui) branch.

## What it does

- **Find a record.** Search artists and albums, pick the right one from the covers, and put it on. Every record you play is saved in My records. If song recognition picks the wrong one, **Wrong record** removes it and stops it from being picked again.
- **Go live.** Pick a server and voice channel, and optionally a text channel to post records in.
- **Song recognition.** Shazam names the current song, highlights it in the tracklist, and sets it as the bot's status. When a different record starts playing, the app finds it and changes the cover.
- **Online.** Play YouTube, SoundCloud, Spotify, Bandcamp, or any other site inside the app. The sound goes through a virtual audio cable to the EQ and Discord. Needs [VB-CABLE](https://vb-audio.com/Cable/), which is free. Some sites need you to sign in first.
- **Sound.** Choose the input, set the gain, filter out rumble, and shape the EQ over a live spectrum. It has up to 16 bands. Drag one to any frequency, or make it a shelf or a cut. VU meters show the level, and a limiter stops clipping.
- **Camera.** Show the app window as a webcam in Discord or any other app. Needs [OBS Studio](https://obsproject.com), which provides the virtual camera. OBS doesn't have to be running.
- **Live listen.** Hear exactly what Discord hears on any output on your PC.

| Online | Equalizer |
| --- | --- |
| ![YouTube playing in the Online tab](docs/online.webp) | ![Dragging an EQ band](docs/eq.webp) |

## Build and run

You need [Rust](https://rustup.rs) with the Visual Studio C++ build tools, [CMake](https://cmake.org/download/), and Node 20.19 or newer.

```powershell
.\build.ps1
& ".\dist\Record Player.exe"
```

The app uses `DISCORD_TOKEN` from a `.env` file in this folder. You can also paste a token into the app's settings, which keeps it in Windows Credential Manager.

In the [Discord Developer Portal](https://discord.com/developers/applications), turn on **Message Content Intent** for the bot if you want the chat commands. The rest of the app works without it.

## Chat commands

| Command | What it does |
| --- | --- |
| `!spin` | Join your voice channel and stream |
| `!spin Pink Floyd` | Stream, and pick the record from a list of results |
| `!nospin` | Stop and leave |

## Development

```powershell
npm --prefix ui ci
npm --prefix ui run dev              # leave running
cd src-tauri; cargo run              # in a second terminal
cargo test
```

Set `RECORDPLAYER_HOME` to another folder to run a separate copy with its own settings. It doesn't sign in to Discord by itself, so it can't clash with the real one.

| Path | Contents |
| --- | --- |
| `src-tauri/` | The app, in Rust: audio engine, Discord bot, catalog (Deezer), song recognition (Shazam), online player, camera |
| `ui/` | React interface, with the turntable in three.js |
| `bot.py` | The original Python console bot. Needs ffmpeg and `requirements.txt` |

Settings, saved records, and `app.log` are in `%APPDATA%\RecordPlayer`.

## Credits

- [Pioneer PLX-1000 Turntable Ltd. (Remastered)](https://sketchfab.com/3d-models/147cd49228e24746a6a2b3c45440d989) by mateuszkolakowski, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Recoloured, simplified, and split into moving parts.
- [12" Vinyl Record](https://sketchfab.com/3d-models/dd27284e8c1a4622b3a0433c7cc8ee72) by AleixoAlonso, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Label removed and surface changed.
- Walnut texture and studio lighting from [Poly Haven](https://polyhaven.com), CC0.
- Audio fingerprinting ported from [shazamio-core](https://github.com/shazamio/shazamio-core) by dotX12, MIT.
