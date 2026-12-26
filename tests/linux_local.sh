#!/usr/bin/env bash
# The free path: records, transcribes after the call, and starts a second call meanwhile.
# Needs: pulseaudio, pulseaudio-utils, espeak-ng, python3 with websockets.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d); mkdir -p $tmp/bin; cp target/debug/earshot $tmp/bin; cp tests/fake_local.py $tmp/bin/earshot-local; bin=$tmp/bin/earshot
export EARSHOT_HOME=$tmp/home XDG_RUNTIME_DIR=$tmp/run
mkdir -p "$EARSHOT_HOME" "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
pulseaudio --daemonize=no --exit-idle-time=-1 -n -L "module-native-protocol-unix" -L "module-null-sink sink_name=speakers" \
  -L "module-null-sink sink_name=micsink" -L "module-remap-source source_name=mic master=micsink.monitor" >"$tmp/pulse.log" 2>&1 & pulse=$!
trap 'kill $pulse 2>/dev/null || true' EXIT
for _ in $(seq 50); do pactl info >/dev/null 2>&1 && break; sleep 0.1; done
pactl set-default-sink speakers; pactl set-default-source mic
printf 'languages = ["en", "hi"]\nmy_name = "Mehul"\ncalls_folder = "%s/calls"\ncopy_to = "%s/drive"\n' "$tmp" "$tmp" > "$EARSHOT_HOME/settings.toml"
echo 'Hyprland: hyper land' > "$EARSHOT_HOME/dictionary.txt"
espeak-ng -w "$tmp/a.wav" "The build is ready and we can test it tonight"; espeak-ng -w "$tmp/b.wav" "Sure, I will review the pull request now"
mkdir -p "$EARSHOT_HOME/models"
truncate -s 1081140203 "$EARSHOT_HOME/models/hinglish-q5.bin"; truncate -s 885098 "$EARSHOT_HOME/models/speech.bin"; truncate -s 26530309 "$EARSHOT_HOME/models/voices.onnx"
wait_for() { for _ in $(seq 200); do "$bin" status | grep -q "$1" && return; sleep 0.1; done; echo "never became $1"; "$bin" status; exit 1; }
"$bin" toggle; wait_for recording
paplay -d speakers "$tmp/a.wav"; sleep 0.8; paplay -d micsink "$tmp/b.wav"; sleep 0.8; paplay --volume=20000 -d speakers "$tmp/a.wav"; "$bin" mark hello; "$bin" status
"$bin" toggle; sleep 0.15; "$bin" toggle; sleep 1.5; echo "second call: $("$bin" status | head -1)"
sleep 1; "$bin" toggle; for _ in $(seq 8); do "$bin" waybar; sleep 0.4; done
wait_for saved; "$bin" status
for c in "$tmp"/calls/*/; do echo "== $c"; ls "$c"; cat "$c/transcript.md"; done
echo "== again on the processor"; FAIL_GPU=1 "$bin" transcribe "$(ls -d "$tmp"/calls/*/ | head -1)"
