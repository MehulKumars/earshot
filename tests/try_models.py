"""Measures the free models on real recorded Hinglish and on several people talking in turn.
Runs on GitHub (workflow "try models"), because the models are too big for every build."""
import io, json, os, re, struct, subprocess, sys, tarfile, time, unicodedata, urllib.request, wave
import numpy as np, soundfile as sf, pyarrow.parquet as pq
from huggingface_hub import hf_hub_download, list_repo_files
BIN, WHAT = sys.argv[1], sys.argv[2]; HOME = os.environ["EARSHOT_HOME"]; CLIPS = int(os.environ.get("CLIPS", "30"))

class Worker:
    def __init__(s, model, lang, *more):
        s.p = subprocess.Popen([f"{BIN}/earshot-local", "--model", model, "--vad", f"{HOME}/models/speech.bin", "--voice", f"{HOME}/models/voices.onnx", "--lang", lang, "--cpu", *more], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        print("  ", s.p.stdout.readline().decode().strip())
    def ask(s, x):
        b = (np.clip(x, -1, 1) * 32767).astype("<i2").tobytes()
        s.p.stdin.write((json.dumps({"samples": len(b) // 2, "voice": True}) + "\n").encode() + b); s.p.stdin.flush()
        return json.loads(s.p.stdout.readline())

def load(b):
    x, r = sf.read(io.BytesIO(b), dtype="float32", always_2d=True); x = x.mean(1)
    return x if r == 16000 else np.interp(np.arange(0, len(x), r / 16000), np.arange(len(x)), x).astype("float32")

# Hindi letters to rough English sounds, so the two scripts can be compared by ear.
C = dict(zip("कखगघङचछजझञटठडढणतथदधनपफबभमयरलवशषसहळ", "k k g g n c c j j n t t d d n t t d d n p f b b m y r l v s s s h l".split()))
def sound(w):
    w = unicodedata.normalize("NFD", w.lower()); o = "".join(C.get(ch, "n" if ch in "ंँ" else ch if ch.isascii() else "") for ch in w)
    for a, b in (("sh", "s"), ("ch", "c"), ("ph", "f"), ("ck", "k"), ("q", "k"), ("w", "v"), ("z", "j"), ("x", "ks")): o = o.replace(a, b)
    o = re.sub(r"(?<=[kgcjtdpb])h", "", o); o = re.sub(r"[aeiouy]", "", o); return re.sub(r"(.)\1+", r"\1", o) or "a"
def words(t): return [w for w in re.sub(r"[^\w\u0900-\u097f ]", " ", unicodedata.normalize("NFC", t.lower())).split()]
def align(r, h):
    d = np.zeros((len(r) + 1, len(h) + 1), int); d[:, 0] = range(len(r) + 1); d[0] = range(len(h) + 1)
    for i in range(1, len(r) + 1):
        for j in range(1, len(h) + 1): d[i, j] = min(d[i-1, j] + 1, d[i, j-1] + 1, d[i-1, j-1] + (r[i-1] != h[j-1]))
    ok = set(); i, j = len(r), len(h)
    while i and j:
        if d[i, j] == d[i-1, j-1] + (r[i-1] != h[j-1]): (r[i-1] == h[j-1]) and ok.add(j-1); i -= 1; j -= 1
        elif d[i, j] == d[i-1, j] + 1: i -= 1
        else: j -= 1
    return d[-1, -1], ok

if WHAT != "people":
  repo = "Trelis/hiacc-adult-test-eval"
  f = next(x for x in list_repo_files(repo, repo_type="dataset") if x.endswith(".parquet"))
  t = pq.read_table(hf_hub_download(repo, f, repo_type="dataset")); print(repo, t.num_rows, t.column_names)
  textcol = next(c for c in ("text", "transcript", "transcription", "sentence", "reference") if c in t.column_names)
  step = max(1, t.num_rows // CLIPS); pick = list(range(0, t.num_rows, step))[:CLIPS]; pick += [i + step // 2 for i in pick for _ in [0] if "short" in WHAT and i + step // 2 < t.num_rows]; rows = t.take(pick).to_pylist()
  clips = [(load(r["audio"]["bytes"]), r[textcol]) for r in rows]; secs = sum(len(x) for x, _ in clips) / 16000
  print(f"{len(clips)} clips, {secs:.0f} s of speech")
  base = hf_hub_download("ggerganov/whisper.cpp", "ggml-large-v3-turbo-q5_0.bin")
  MODELS = dict(hinglish=("Trelis Hinglish", f"{HOME}/models/hinglish-q5.bin", "hi"), roman=("Oriserve Roman", f"{HOME}/models/roman-q5.bin", "en"), plain=("plain Whisper large-v3-turbo", base, "hi"))
  for name, model, lang in [MODELS[WHAT.split("-")[0]]]:
      more = (["--short"] if "short" in WHAT else []) + (["--prompt", "मुझे यह favourite movie बहुत अच्छी लगी, और next weekend हम old city घूमने जाएंगे।"] if "mixed" in WHAT else [])
      print("\n##", name, WHAT); w = Worker(model, lang, *more); t0 = time.time(); n = e = es = 0; conf = []
      for i, (x, ref) in enumerate(clips):
          t1 = time.time(); a = w.ask(x)["words"]; hyp = " ".join(q[0] for q in a); r, h = words(ref), words(hyp)
          e += align(r, h)[0]; d, ok = align([sound(q) for q in r], [sound(q) for q in h]); es += d; n += len(r)
          flat = [(p, len(words(q))) for q, p in a]; j = 0
          for p, k in flat:
              for _ in range(k): conf.append((p, j in ok)); j += 1
          print(f"  {i+1}: {len(x)/16000:.0f} s of speech took {time.time()-t1:.0f} s")
          if i == CLIPS - 1: print(f"  after {CLIPS}: words wrong: {100*e/n:.1f}% as written, {100*es/n:.1f}% by sound")
          if i < 8: print("  said :", ref[:150]); print("  heard:", " ".join(f"[{q}?]" if p < 0.6 else q for q, p in a)[:190])
      print(f"  words wrong: {100*e/n:.1f}% as written, {100*es/n:.1f}% by sound. {time.time()-t0:.0f} s on the processor")
      for th in (0.4, 0.5, 0.6, 0.7, 0.8):
          low = [ok for p, ok in conf if p < th]; bad = sum(not ok for _, ok in conf)
          print(f"  marking below {th}: {100*len(low)/len(conf):.0f}% of words marked, {100*sum(not o for o in low)/max(1,len(low)):.0f}% of those wrong, catches {100*sum(not o for o in low)/max(1,bad):.0f}% of mistakes")
      w.p.kill()

if WHAT != "people": sys.exit()
print("\n## Telling people apart (LibriSpeech, taking turns)")
raw = urllib.request.urlopen("https://www.openslr.org/resources/31/dev-clean-2.tar.gz").read(); by = {}
with tarfile.open(fileobj=io.BytesIO(raw)) as tar:
    for m in tar:
        if m.name.endswith(".flac"): by.setdefault(m.name.split("/")[-1].split("-")[0], []).append(tar.extractfile(m).read())
for people, turns in ((2, 14), (4, 20)):
    ids = sorted(by)[people:2 * people]; rng = np.random.default_rng(1); them, truth, at = [], [], 0
    for i in range(turns):
        who = ids[i % people]; x = load(by[who][i // people]); x = x[: int(rng.uniform(1.5, 7) * 16000)]
        gap = np.zeros(int(rng.uniform(0.6, 1.4) * 16000), "float32"); truth.append((at / 16000, (at + len(x)) / 16000, who)); them += [x, gap]; at += len(x) + len(gap)
    call = np.concatenate(them); d = f"{HOME}/talk{people}"; os.makedirs(d, exist_ok=True)
    s = np.stack([np.zeros_like(call), call], 1); sf.write(f"{d}/audio.wav", s, 16000, subtype="PCM_16")
    print(subprocess.run([f"{BIN}/earshot", "transcribe", d], capture_output=True, text=True).stdout.split("\r")[-1].strip())
    turnsout = json.load(open(f"{d}/transcript.json"))["turns"]; pair = {}
    for a, b, who in truth:
        got = {}
        for q in turnsout: got[q["speaker"]] = got.get(q["speaker"], 0) + max(0, min(b, q["end"]) - max(a, q["start"]))
        if got and max(got.values()) > 0: k = max(got, key=got.get); pair[(k, who)] = pair.get((k, who), 0) + 1
    found = sorted({k for k, _ in pair}); right = sum(max((c for (k, _), c in pair.items() if k == g), default=0) for g in found)
    print(f"{people} people: found {len(set(q['speaker'] for q in turnsout))}, {right} of {turns} turns grouped correctly", pair)
