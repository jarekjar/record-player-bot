# Record Player

A Windows app that streams your turntable, or music from the web, to a Discord voice channel. By Jared Nimbus.

![The turntable, the current song, and saved records](docs/main.webp)

Version 1 was a Python app with a React interface. Version 2 is written in Rust. Since 2.1 that includes the window, which is drawn with [egui](https://github.com/emilk/egui) and has a 3D turntable. Version 2.2 adds a Walkman, a CD player, and a boombox. Version 2.3 adds a switch that turns the 3D view off, which holds it as a still picture and uses far less GPU. A browser (WebView2) starts only when you open a site in the Online tab. The Python version is on the [`desktop-ui`](https://github.com/jarekjar/record-player-bot/tree/desktop-ui) branch.

## What it does

- **Find a record.** Search artists and albums, pick the right one from the covers, and put it on. Every record you play is saved in My records. If song recognition picks the wrong one, **Wrong record** removes it and stops it from being picked again.
- **Four players.** Watch your record on a turntable, a Walkman, a CD player, or a boombox, from the menu above it. The album cover goes on the label, the tape, or the disc. It only changes the look, not the sound.
- **Go live.** Pick a server and voice channel, and optionally a text channel to post records in.
- **Song recognition.** Shazam names the current song, highlights it in the tracklist, and sets it as the bot's status. When a different record starts playing, the app finds it and changes the cover.
- **Online.** Play YouTube, SoundCloud, Spotify, Bandcamp, or any other site inside the app. The sound goes through a virtual audio cable to the EQ and Discord. Needs [VB-CABLE](https://vb-audio.com/Cable/), which is free. Some sites need you to sign in first.
- **Sound.** Choose the input, set the gain, filter out rumble, and shape the EQ over a live spectrum. It has up to 16 bands. Drag one to any frequency, or make it a shelf or a cut. VU meters show the level, and a limiter stops clipping.
- **Camera.** Show the app window as a webcam in Discord or any other app. Needs [OBS Studio](https://obsproject.com), which provides the virtual camera. OBS doesn't have to be running.
- **Live listen.** Hear exactly what Discord hears on any output on your PC.

| Walkman | CD player | Boombox |
| --- | --- | --- |
| ![A tape in the Walkman](docs/walkman.webp) | ![A disc in the CD player](docs/cd.webp) | ![A tape in the boombox](docs/boombox.webp) |

| Online | Equalizer |
| --- | --- |
| ![YouTube playing in the Online tab](docs/online.webp) | ![Dragging an EQ band](docs/eq.webp) |

## Download

Get **Record-Player.exe** from the [latest release](https://github.com/jarekjar/record-player-bot/releases/latest). It needs 64-bit Windows 10 or 11.

## Install

There's no installer. Put `Record-Player.exe` anywhere you like and open it. The app isn't code-signed, so Windows may warn you the first time. Choose **More info**, then **Run anyway**.

If sites don't open in the Online tab, install Microsoft's [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/). Windows 11 already has it.

### Connect Discord

The app streams through a Discord bot that you create. It's free, and you only do this once.

1. Open the [Discord Developer Portal](https://discord.com/developers/applications) and create a **New Application**.
2. On the **Bot** page, choose **Reset Token** and copy the token. Keep it private, because anyone who has it can control your bot.
3. On the same page, turn on **Message Content Intent** if you want the chat commands. Everything else works without it.
4. On the **OAuth2** page, under **URL Generator**, tick **bot**. Then tick **View Channels**, **Send Messages**, **Embed Links**, **Connect**, and **Speak**.
5. Open the link it generates and add the bot to your server.
6. In Record Player, choose **Discord settings** at the top, paste the token, and choose **Save and connect**. The token is kept in Windows Credential Manager.

### Optional extras

- [VB-CABLE](https://vb-audio.com/Cable/) for the Online tab. Restart your PC after installing it.
- [OBS Studio](https://obsproject.com) for the camera.

## Use

**Play a record**

1. Connect your turntable to the PC, through a USB turntable or an audio interface. A turntable without a built-in preamp also needs a phono preamp.
2. Choose it under **Input**, start a record, and turn **Gain** until the meters move without **Too loud** lighting up.
3. Search for the album in **Find a record** and click it. With song recognition on, the app can also find it for you.
4. Choose **Go live**, then pick the server and voice channel. Use **Mute** while you flip the record.

**Play from the web**

1. Open **Online** and pick a site or paste a link.
2. Play something. The app switches to it by itself.
3. Go live, or turn on **Listen** to hear it yourself. **Switch back to the turntable** when you're done.

**Shape the sound**

Turn on the **Equalizer** and drag a band. Scroll on it to change its width, and right-click it to remove it.

**Show the turntable on camera**

Turn on **Camera**, then choose **OBS Virtual Camera** as your camera in Discord. Don't minimize the window while it's on.

## Chat commands

| Command | What it does |
| --- | --- |
| `!spin` | Join your voice channel and stream |
| `!spin Pink Floyd` | Stream, and pick the record from a list of results |
| `!nospin` | Stop and leave |

## Build it yourself

You need [Rust](https://rustup.rs) with the Visual Studio C++ build tools and [CMake](https://cmake.org/download/).

```powershell
.\build.ps1
& ".\dist\Record Player.exe"
```

A build can also read `DISCORD_TOKEN` from a `.env` file in this folder.

## Development

```powershell
cargo run
cargo test
```

Set `RECORDPLAYER_HOME` to another folder to run a separate copy with its own settings. It doesn't sign in to Discord by itself, so it can't clash with the real one.

| Path | Contents |
| --- | --- |
| `src/` | Audio engine, Discord bot, catalog (Deezer), song recognition (Shazam), online player, camera |
| `src/ui/` | The window, with the 3D players in `stage.rs` and `stage.wgsl` |
| `assets/` | Player models, textures, and font |
| `tools/` | Scripts that pack the models |
| `bot.py` | The original Python console bot. Needs ffmpeg and `requirements.txt` |

Settings, saved records, and `app.log` are in `%APPDATA%\RecordPlayer`.

## Credits

- [Pioneer PLX-1000 Turntable Ltd. (Remastered)](https://sketchfab.com/3d-models/147cd49228e24746a6a2b3c45440d989) by mateuszkolakowski, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Recoloured and split into moving parts.
- [12" Vinyl Record](https://sketchfab.com/3d-models/dd27284e8c1a4622b3a0433c7cc8ee72) by AleixoAlonso, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Label removed and surface changed.
- [Discman D150](https://sketchfab.com/3d-models/6914d1e81eeb4377b61af0e5321ede5b) by mittelwerk, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Recoloured, with a disc and a working display.
- [Portable Cassette Player](https://polyhaven.com/a/portable_cassette_player) by Mateusz Sadek and [Boombox](https://polyhaven.com/a/boombox) by Thomas Paul Mouilleron, from Poly Haven, CC0.
- Walnut texture and studio lighting from [Poly Haven](https://polyhaven.com), CC0.
- [Archivo](https://github.com/Omnibus-Type/Archivo) font by Omnibus-Type, SIL Open Font License.
- Audio fingerprinting ported from [shazamio-core](https://github.com/shazamio/shazamio-core) by dotX12, MIT.
