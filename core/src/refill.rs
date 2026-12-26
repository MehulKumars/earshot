//! Transcribes a saved recording, for calls made offline or before a key was added.
use crate::{config::Config, dict::Dict, session::Session, stt::Engine, transcript::Token};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

pub fn run(cfg: &Config, key: String, dir: &Path) -> Result<()> {
    let flac = dir.join("audio.flac");
    let audio = if flac.exists() { flac } else { dir.join("audio.wav") };
    if !audio.exists() {
        bail!("there's no recording in {}", dir.display());
    }
    let old: Value = std::fs::read(dir.join("transcript.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut s = Session::new(cfg, None);
    s.dict = Dict::load();
    if let Some(t) = old["started"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()) {
        s.started = t.into();
    }
    s.length = old["length"].as_u64().unwrap_or(0) * 1000;
    for m in old["marks"].as_array().into_iter().flatten() {
        s.t.marks.push(crate::transcript::Mark { at: m["at"].as_u64().unwrap_or(0), note: m["note"].as_str().unwrap_or("").into() });
    }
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
    // The live version knew which words were yours, so keep it.
    let live = dir.join("transcript.live.md");
    if !live.exists() && dir.join("transcript.md").exists() {
        std::fs::rename(dir.join("transcript.md"), live)?;
    }
    s.save(dir, old["title"].as_str().unwrap_or("Call"))
}
