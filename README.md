# Earshot

Records your calls and writes down who said what, in English, Hindi, or both in one sentence.
Works with Discord, Google Meet, Zoom, Teams and anything else that makes sound, on Windows and Linux.

- **One click or key.** Start and stop from [TopBar](https://github.com/MehulKumars/topbar), Waybar, or a shortcut.
- **No bot joins your call.** Earshot records your microphone and what your speakers play, separately.
- **Free and private.** Transcription runs on your own computer. A paid, instant service is optional.
- **Runs only when needed.** Nothing waits in the background, and the graphics card is used only while a transcript is written.
- **It never guesses in silence.** Words it wasn't sure of are kept as heard and marked `[unsure: ...]`.
  Your dictionary fixes known mishearings and lists every fix.
- **Crash-safe.** Audio and transcript are saved every 10 seconds. If the internet drops, it catches up.

## Set up on Windows

1. Download `earshot-windows` from the newest green build of `main` under [Actions](https://github.com/MehulKumars/earshot/actions/workflows/build.yml?query=branch%3Amain),
   unzip it, open a terminal there and run `.\earshot.exe install`.
2. Right-click the microphone in TopBar and pick **Set up free transcription** (or run `earshot setup`).
   It downloads the speech models once, about 0.6 GB, and checks them.
3. Click the microphone, or press **Ctrl+Alt+R**. The button turns red while it records.

| | |
|---|---|
| Click, or Ctrl+Alt+R | Record, or stop and save |
| Middle-click, or Ctrl+Alt+M | Mark this moment |
| Right-click | Pause, copy the last transcript for an AI, open calls, dictionary, settings |

## Set up on Linux

Needs PipeWire (with `pipewire-pulse`) or PulseAudio, `libpulse`, and `wl-clipboard` for copying.
Put `earshot` and `earshot-local` in `~/.local/bin` and run `earshot setup`. Then for Waybar:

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

## What writes the transcript

| | Free, on your computer | Soniox |
|---|---|---|
| Set up | `earshot setup` | `earshot key` |
| Cost | Nothing | $0.12 per hour for the call, and as much again for the time you talk |
| When | After you stop, or during the call (`local_when = "live"`) | Instantly |
| Where your audio goes | Nowhere | To Soniox, encrypted |
| Needs | A graphics card with about 2 GB free. Works without one, but slowly | Internet |

The free model is [Oriserve's Hindi2Hinglish Apex](https://huggingface.co/Oriserve/Whisper-Hindi2Hinglish-Apex), a Whisper trained on
Indian speech that writes everything in English letters. For Devanagari there is
[Trelis' Hinglish Whisper](https://huggingface.co/Trelis/whisper-hinglish-preview) (`earshot setup hinglish`). [Silero](https://github.com/snakers4/silero-vad) skips
sounds that aren't speech, and [WeSpeaker](https://github.com/wenet-e2e/wespeaker) tells voices apart.

Measured on recorded Hinglish from [HiACC](https://huggingface.co/datasets/Trelis/hiacc-adult-test-eval), comparing words by
sound so that the two scripts are judged alike. Small samples, so take them as a rough guide:

| | Words wrong, 48 clips | Words wrong, first 24 |
|---|---|---|
| Oriserve Apex (default) | 14% | 13% |
| Trelis Hinglish | 18% | 11% |
| Plain Whisper large-v3-turbo | not run | 36% |

In a made-up call of clear English speakers taking turns, it matched 14 of 14 turns to the right person with two people and
20 of 20 with four. Real calls, with noise and people talking over each other, will be harder.

The `[unsure: ...]` marks catch only about a quarter of the free model's mistakes, so read important parts yourself.

Repeat it from the Actions tab with "try models".
## Good to know

- **Tell people you're recording.** The menu copies a ready-made message. In many places you need everyone's agreement.
- **Wear headphones.** Otherwise your microphone hears the others too. Earshot sets repeated lines apart, but not perfectly.
- **Everything your PC plays is recorded**, music and notifications included.
- **Outside the Discord bot, other people are "Speaker 1", "Speaker 2".** After a dropped connection the numbers start fresh.
- **Times are approximate with the free models**, right to within a second or two inside a long sentence.

## Privacy

With the free models, audio never leaves your computer unless you set a copy folder. With Soniox, it goes to them over an
encrypted connection. Keys are kept in Windows
Credential Manager or your Linux keyring, never in a file. The control channel is a local pipe, not a network port.
Recordings on your disk are not encrypted by Earshot.

## Build

`bash scripts/check.sh` runs every test. It is what GitHub runs, and it runs before every push once you have done
`git config core.hooksPath .githooks`.

`cargo build --release` (needs CMake). Add `--features earshot-local/vulkan` and the Vulkan SDK for graphics card support. `tests/linux.sh` records a pretend call against a stand-in speech server.

| | |
|---|---|
| `core/` | Settings, dictionary, live transcription, transcript, saving |
| `app/` | The recorder: audio capture, commands, status for the bar |
| `local/` | Runs the free speech models, as a separate program |
| `discord/` | The Discord bot |
