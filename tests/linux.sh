#!/usr/bin/env bash
# Records a pretend call through a real sound server and checks the transcript.
# Needs: pulseaudio, pulseaudio-utils, espeak-ng, python3 with websockets.
set -euo pipefail
cd "$(dirname "$0")/.."
bin=$PWD/target/debug/earshot; tmp=$(mktemp -d)
export EARSHOT_HOME=$tmp/home XDG_RUNTIME_DIR=$tmp/run SONIOX_API_KEY=test-key EARSHOT_TEST_SERVER=127.0.0.1:8791
mkdir -p "$EARSHOT_HOME" "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
pulseaudio --daemonize=no --exit-idle-time=-1 -n -L "module-native-protocol-unix" -L "module-null-sink sink_name=speakers" \
  -L "module-null-sink sink_name=micsink" -L "module-remap-source source_name=mic master=micsink.monitor" >"$tmp/pulse.log" 2>&1 & pulse=$!
trap 'kill $pulse ${server:-} 2>/dev/null || true' EXIT
for _ in $(seq 50); do pactl info >/dev/null 2>&1 && break; sleep 0.1; done
pactl set-default-sink speakers; pactl set-default-source mic
printf 'languages = ["en", "hi"]\nmy_name = "Mehul"\ncalls_folder = "%s/calls"\ncopy_to = "%s/drive"\n' "$tmp" "$tmp" > "$EARSHOT_HOME/settings.toml"
echo 'Hyprland: hyper land' > "$EARSHOT_HOME/dictionary.txt"
DROP_AT=${DROP_AT-4} python3 tests/fake_soniox.py 8791 > "$tmp/server.log" 2>&1 & server=$!
espeak-ng -w "$tmp/a.wav" "The build is ready and we can test it tonight"; espeak-ng -w "$tmp/b.wav" "Sure, I will review the pull request now"
sleep 0.5
"$bin" toggle; sleep 1.5
paplay -d speakers "$tmp/a.wav"; sleep 0.5; paplay -d micsink "$tmp/b.wav"
"$bin" mark check the date
"$bin" status; "$bin" waybar
paplay -d speakers "$tmp/a.wav"
"$bin" pause; sleep 0.3; paplay -d speakers "$tmp/b.wav"; "$bin" status; "$bin" pause; sleep 0.8
pid=$(pgrep -f "earshot record"); echo "cpu ticks $(awk '{print $14+$15}' /proc/$pid/stat), memory $(awk '/VmRSS/{print $2}' /proc/$pid/status) kB, after $(ps -o etimes= -p $pid) s"
"$bin" toggle
for _ in $(seq 100); do "$bin" status | grep -q saved && break; sleep 0.1; done
"$bin" status
grep -v '^START' "$tmp/server.log" || true; grep -m1 START "$tmp/server.log"
cat "$tmp"/calls/*/transcript.md; ls -l "$tmp"/calls/* "$tmp"/drive/*
flac -t -s "$tmp"/calls/*/audio.flac && echo "flac ok"
echo "$tmp"
