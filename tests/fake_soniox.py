"""A stand-in for Soniox, for tests. Every 300 ms of sound becomes a word whose text says which
connection and which moment it heard, so a test can check nothing is lost, doubled or moved."""
import asyncio, http, json, os, struct, sys
import websockets
DROP = [float(x) for x in os.environ.get("DROP_AT", "").split(",") if x]  # seconds of audio
KEY = "test-key"
n = 0

async def serve(ws):
    global n
    n += 1; me = n
    assert ws.request.headers["Authorization"] == f"Bearer {KEY}"
    start = json.loads(await ws.recv())
    print("START", me, json.dumps(start), flush=True)
    if os.environ.get("REJECT"):
        await ws.send(json.dumps({"tokens": [], "error_code": 401, "error_message": "bad key"})); return
    many = start["enable_speaker_diarization"]
    buf, at = b"", 0
    drop = DROP.pop(0) if many and DROP else None
    async for m in ws:
        if isinstance(m, str):
            if m == "":
                await ws.send(json.dumps({"tokens": [], "final_audio_proc_ms": at, "finished": True}))
                print("END", me, at, flush=True); return
            continue
        buf += m; toks = []
        while len(buf) >= 9600:
            s = struct.unpack("<4800h", buf[:9600]); buf = buf[9600:]
            if sum(x * x for x in s) / 4800 > 200 ** 2:
                toks.append({"text": f" {'call' if many else 'mic'}{at}", "is_final": True, "confidence": 0.4 if at % 900 == 0 else 0.95,
                             "start_ms": at, "end_ms": at + 300, "speaker": "1" if many else None})
            at += 300
        if toks or at % 1500 == 0:
            await ws.send(json.dumps({"tokens": toks + [{"text": " maybe", "is_final": False}], "final_audio_proc_ms": at, "total_audio_proc_ms": at}))
        if drop and at >= drop * 1000:
            print("DROP", me, at, flush=True); ws.transport.abort(); return

async def main():
    async with websockets.serve(serve, "127.0.0.1", int(sys.argv[1]), max_size=None):
        await asyncio.Future()
asyncio.run(main())
