# Record Player

A Windows app that streams your turntable to a Discord voice channel. By Jared Nimbus.

- **Find a record.** Search artists and albums, pick the right one from the covers, and put it on. Every record you play is saved in My records.
- **Go live.** Pick a server and voice channel, and optionally a text channel to post records in.
- **Song recognition.** Shazam names the current song, highlights it in the tracklist, and sets it as the bot's status. When a different record starts playing, the app finds it and changes the cover.
- **Sound.** Choose the input, set the gain, filter out rumble, and shape a 10-band EQ over a live spectrum. VU meters show the level, and a limiter stops clipping.
- **Camera.** Show the app window as a webcam in Discord or any other app. Needs [OBS Studio](https://obsproject.com), which provides the virtual camera. OBS doesn't have to be running.
- **Live listen.** Hear exactly what Discord hears on any output on your PC.

## Build and run

You need Python 3.12 or newer and Node 20.19 or newer.

```powershell
.\build.ps1
& ".\dist\Record Player\Record Player.exe"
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
python -m venv .venv
.venv\Scripts\pip install -r requirements.txt
npm --prefix ui ci
npm --prefix ui run dev              # leave running
.venv\Scripts\python app.py --dev    # in a second terminal
.venv\Scripts\python -m unittest discover tests
```

| Path | Contents |
| --- | --- |
| `recordplayer/` | Audio engine, Discord bot, catalog (Deezer), song recognition (Shazam), storage |
| `ui/` | React interface, shown in a WebView2 window |
| `bot.py` | The original console bot. Needs ffmpeg |

Settings, saved records, and `app.log` are in `%APPDATA%\RecordPlayer`.
