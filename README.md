# Earshot

Records your calls and writes down who said what, in English, Hindi, or both in one sentence.
Works with Discord, Google Meet, Zoom, Teams and anything else that makes sound, on Windows and Linux.

- **One click or key.** Start and stop from [TopBar](https://github.com/MehulKumars/topbar), Waybar, or a shortcut.
- **No bot joins your call.** Earshot records your microphone and what your speakers play, separately.
- **Runs only while recording.** Nothing waits in the background, and the speech model runs in the cloud, not on your PC.
- **It never guesses in silence.** Words it wasn't sure of are kept as heard and marked `[unsure: ...]`.
  Your dictionary fixes known mishearings and lists every fix.
- **Crash-safe.** Audio and transcript are saved every 10 seconds. If the internet drops, it catches up.

## Set up on Windows

1. Download `earshot.exe` from the build, open a terminal beside it and run `.\earshot.exe install`.
2. Get a key at [console.soniox.com](https://console.soniox.com) and save it: right-click the microphone
   in TopBar and pick **Set speech key**. Without a key, calls are recorded but not transcribed.
3. Click the microphone, or press **Ctrl+Alt+R**. The button turns red while it records.

| | |
|---|---|
| Click, or Ctrl+Alt+R | Record, or stop and save |
| Middle-click, or Ctrl+Alt+M | Mark this moment |
| Right-click | Pause, copy the last transcript for an AI, open calls, dictionary, settings |

## Set up on Linux

Needs PipeWire (with `pipewire-pulse`) or PulseAudio, `libpulse`, and `wl-clipboard` for copying.
Put `earshot` in `~/.local/bin` and run `earshot key`. Then for Waybar:

```jsonc
"custom/earshot": {
  "exec": "earshot waybar", "return-type": "json", "interval": 1, "signal": 9,
  "on-click": "earshot toggle", "on-click-middle": "earshot mark", "on-click-right": "earshot copy"
}
```
```css
#custom-earshot.recording { background: #f38ba8; color: #11111b; }
```
And for Hyprland: `bind = CTRL ALT, R, exec, earshot toggle`

## What you get

Each call gets a folder in `Documents/Calls`:

- `transcript.md` to read, or paste into any AI (`earshot copy` does that)
- `transcript.json` with exactly what was heard and how sure the engine was of each word
- `audio.flac` with you on the left and everyone else on the right

To keep calls on Google Drive, set `copy_to` in the settings to a folder that Drive for desktop syncs,
or `rclone_to` to an rclone remote.

## Discord bot (optional)

Discord sends a bot each person's voice separately, so names are exact. It also works when you're on your phone.

1. Make an application at [discord.com/developers](https://discord.com/developers/applications), add a bot, and copy its token.
2. Run `earshot-discord token`, paste it, then run `earshot-discord`. It prints an invite link.
3. Join a voice channel and use `/listen`, `/mark` and `/stop`. Only the bot's owner can.

It posts a notice before it records, and won't record if it can't post. Anyone can use `/optout`, and their
voice is dropped before it's saved or sent anywhere. The bot only works while it's running on your PC or a server.

## Good to know

- **Tell people you're recording.** The menu copies a ready-made message. In many places you need everyone's agreement.
- **Wear headphones.** Otherwise your microphone hears the others too. Earshot sets repeated lines apart, but not perfectly.
- **Everything your PC plays is recorded**, music and notifications included.
- **Outside the Discord bot, other people are "Speaker 1", "Speaker 2".** After a dropped connection the numbers start fresh.
- **Cost.** Soniox lists $0.12 per hour for live audio. The call's sound is one stream, and your microphone is a second
  one that only runs while you talk.

## Privacy

Audio goes to Soniox over an encrypted connection and nowhere else, unless you set a copy folder. Keys are kept in Windows
Credential Manager or your Linux keyring, never in a file. The control channel is a local pipe, not a network port.
Recordings on your disk are not encrypted by Earshot.

## Build

`cargo build --release` (the Discord bot needs CMake). `tests/linux.sh` records a pretend call against a stand-in speech server.

| | |
|---|---|
| `core/` | Settings, dictionary, live transcription, transcript, saving |
| `app/` | The recorder: audio capture, commands, status for the bar |
| `discord/` | The Discord bot |
