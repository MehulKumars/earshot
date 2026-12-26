//! Transcribes a saved recording: after each call with the free engine, or later for calls made
//! offline or before anything was set up.
use crate::{config::{self, Config}, dict::Dict, session::{Session, When}, stt::Engine, transcript::Token};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

fn recording(dir: &Path) -> Result<std::path::PathBuf> {
    ["audio.flac", "audio.wav"].iter().map(|f| dir.join(f)).find(|p| p.exists()).with_context(|| format!("there's no recording in {}", dir.display()))
}
fn old(dir: &Path) -> Value {
    std::fs::read(dir.join("transcript.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
/// Carries over what a new transcript can't know: when the call was, and what you marked.
fn restore(s: &mut Session, old: &Value) {
    s.dict = Dict::load();
    if let Some(t) = old["started"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()) {
        s.started = t.into();
    }
    s.length = old["length"].as_u64().unwrap_or(0) * 1000;
    for m in old["marks"].as_array().into_iter().flatten() {
        s.t.marks.push(crate::transcript::Mark { at: m["at"].as_u64().unwrap_or(0), note: m["note"].as_str().unwrap_or("").into() });
    }
}
/// Keeps an earlier transcript that has words in it.
fn keep_live(dir: &Path, old: &Value) -> Result<()> {
    let live = dir.join("transcript.live.md");
    if !live.exists() && old["turns"].as_array().is_some_and(|t| !t.is_empty()) && dir.join("transcript.md").exists() {
        std::fs::rename(dir.join("transcript.md"), live)?;
    }
    Ok(())
}

/// Calls `f` with stretches of audio, one Vec per channel.
fn read_audio(path: &Path, mut f: impl FnMut(Vec<Vec<i16>>)) -> Result<()> {
    let split = |v: &[i16], ch: usize| (0..ch).map(|c| v.iter().skip(c).step_by(ch).copied().collect()).collect::<Vec<Vec<i16>>>();
    if path.extension().is_some_and(|e| e == "wav") {
        let mut r = hound::WavReader::open(path)?;
        let ch = r.spec().channels as usize;
        let mut it = r.samples::<i16>().map_while(|s| s.ok());
        loop {
            let v: Vec<i16> = it.by_ref().take(16_000 * ch).collect();
            if v.is_empty() { return Ok(()) }
            f(split(&v, ch));
        }
    }
    let mut r = claxon::FlacReader::open(path)?;
    let ch = r.streaminfo().channels as usize;
    let mut blocks = r.blocks();
    let mut buf = vec![];
    while let Some(b) = blocks.read_next_or_eof(buf)? {
        f((0..ch).map(|c| b.channel(c as u32).iter().map(|&x| x as i16).collect()).collect());
        buf = b.into_buffer();
    }
    Ok(())
}

/// Transcribes with whatever engine is set up. `progress` gets 0 to 100.
pub fn run(cfg: &Config, dir: &Path, mut progress: impl FnMut(u64, &Session)) -> Result<Session> {
    let audio = recording(dir)?;
    let old = old(dir);
    let mut s = Session::new(cfg, When::Now);
    if s.audio_only() { bail!("{}", s.problem.unwrap_or_default()) }
    if s.is_soniox() {
        return soniox(cfg, config::soniox_key().context("add your key first: earshot key")?, dir);
    }
    restore(&mut s, &old);
    let mut tracks = vec![];
    let (mut at, total) = (0u64, crate::samples(s.length).max(1));
    read_audio(&audio, |chans| {
        if tracks.is_empty() {
            // Two channels are you and the call. The Discord bot saves one, with everybody.
            if chans.len() == 2 { tracks.push(s.track(Some(cfg.my_name.clone()))) }
            tracks.push(s.track(None));
            if let [me, them] = tracks[..] { s.echo = Some((me, them)) }
        }
        let n = chans[0].len() as u64;
        for (t, c) in tracks.iter().zip(chans) { s.push(*t, at, c) }
        at += n;
        // Reading is much faster than transcribing, so don't pile up the whole call in memory.
        while s.waiting() > 20 {
            std::thread::sleep(Duration::from_millis(50));
            s.poll();
            progress((at * 100 / total).min(99), &s);
        }
    })?;
    if s.length == 0 { s.length = crate::ms(at) }
    let left = s.waiting().max(1) as u64;
    s.end(|s| progress(100 - (s.waiting() as u64 * 10 / left).clamp(1, 10), s));
    if s.t.words() == 0 && !s.t.missing.is_empty() { bail!("{}", s.problem.unwrap_or("the speech model failed".into())) }
    keep_live(dir, &old)?;
    s.save(dir, old["title"].as_str().unwrap_or("Call"))?;
    Ok(s)
}

fn soniox(cfg: &Config, key: String, dir: &Path) -> Result<Session> {
    let audio = recording(dir)?;
    let old = old(dir);
    let mut s = Session::new(&Config { engine: "soniox".into(), ..cfg.clone() }, When::Now);
    restore(&mut s, &old);
    let e = Engine::new(cfg, &s.dict, key);
    let auth = format!("Bearer {}", e.key());
    let api = e.rest();
    let http: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(10))).build().into();
    let form = ureq::unversioned::multipart::Form::new().file("file", &audio)?;
    let file: Value = http.post(format!("{api}/v1/files")).header("Authorization", &auth).send(form)
        .context("the upload failed")?.body_mut().read_json()?;
    let file = file["id"].as_str().context("the upload wasn't accepted")?.to_string();
    let mut job = None;
    let r = (|| -> Result<Value> {
        let mut req = e.request("stt-async-v6", true);
        req["file_id"] = json!(file);
        let j: Value = http.post(format!("{api}/v1/transcriptions")).header("Authorization", &auth).send_json(&req)?.body_mut().read_json()?;
        let id = j["id"].as_str().context("the speech service didn't start")?.to_string();
        job = Some(id.clone());
        loop {
            let s: Value = http.get(format!("{api}/v1/transcriptions/{id}")).header("Authorization", &auth).call()?.body_mut().read_json()?;
            match s["status"].as_str() {
                Some("completed") => break,
                Some("error") => bail!("{}", s["error_message"].as_str().unwrap_or("transcription failed")),
                _ => std::thread::sleep(Duration::from_secs(1)),
            }
        }
        Ok(http.get(format!("{api}/v1/transcriptions/{id}/transcript")).header("Authorization", &auth).call()?
            .body_mut().with_config().limit(200 << 20).read_json()?)
    })();
    // Whatever happened, don't leave the call on their servers.
    if let Some(id) = job {
        let _ = http.delete(format!("{api}/v1/transcriptions/{id}")).header("Authorization", &auth).call();
    }
    let _ = http.delete(format!("{api}/v1/files/{file}")).header("Authorization", &auth).call();
    for k in r?["tokens"].as_array().into_iter().flatten() {
        let n = |f: &str| k[f].as_f64().unwrap_or(0.0);
        let speaker = k["speaker"].as_str().map(String::from).or_else(|| k["speaker"].as_u64().map(|n| n.to_string()));
        s.t.add(0, 0, None, Token { text: k["text"].as_str().unwrap_or("").into(), conf: k["confidence"].as_f64().unwrap_or(1.0) as f32, start: n("start_ms") as u64, end: n("end_ms") as u64, speaker });
    }
    keep_live(dir, &old)?;
    s.save(dir, old["title"].as_str().unwrap_or("Call"))?;
    Ok(s)
}
