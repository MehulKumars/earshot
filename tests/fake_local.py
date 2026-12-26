#!/usr/bin/env python3
"""A stand-in for earshot-local: names each piece by its length, and two voices by loudness."""
import json, struct, sys, time, os
if os.environ.get("FAIL_GPU") and "--cpu" not in sys.argv: print(json.dumps({"error": "out of memory"})); sys.exit(1)
print(json.dumps({"ready": "processor" if "--cpu" in sys.argv else "Test card"}), flush=True)
while line := sys.stdin.buffer.readline():
    q = json.loads(line); n = q["samples"]; s = struct.unpack(f"<{n}h", sys.stdin.buffer.read(n * 2))
    time.sleep(float(os.environ.get("SLOW", "0.3")))
    high = max(map(abs, s)) > 15000
    print(json.dumps({"words": [["नमस्ते", 0.9], [f"piece{round(n/16000,1)}", 0.4], ["hyper", 0.9], ["land.", 0.9]],
                      "voice": ([1, 0.1] if high else [0.1, 1]) if q["voice"] else None}), flush=True)
