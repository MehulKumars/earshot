//! The free speech models: where they come from, and a download that checks what arrived.
use crate::config;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::{io::{Read, Write}, path::PathBuf, time::Duration};

pub struct File {
    pub name: &'static str,
    url: &'static str,
    pub size: u64,
    sha256: &'static str,
}

/// Trelis' Hinglish Whisper: Hindi in Devanagari, English in English letters. Apache 2.0.
const HINGLISH: File = File {
    name: "hinglish-q5.bin",
    url: "https://huggingface.co/flickwise/whisper-hinglish-preview-ggml/resolve/main/ggml-whisper-hinglish-preview-q5_0.bin",
    size: 1_081_140_203,
    sha256: "ec99a44643648ae7a4c0da658af838b8923a6372e1e06c080e527fe694e07e6e",
};
/// Oriserve's Hindi2Hinglish Apex: everything in English letters. Smaller and faster. Apache 2.0.
const ROMAN: File = File {
    name: "roman-q5.bin",
    url: "https://huggingface.co/bhullar17noor/whisper-hindi2hinglish-apex-ggml/resolve/main/whisper-hindi2hinglish-apex-q5_0.bin",
    size: 574_041_195,
    sha256: "9d877151b15cec1feb9110cfbc0a3162cf377bcc0ab1935174226f461cf60f13",
};
/// Silero, which tells speech from other sounds. MIT.
const SPEECH: File = File {
    name: "speech.bin",
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v6.2.0.bin",
    size: 885_098,
    sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
};
/// WeSpeaker's ResNet34, which tells voices apart. CC BY 4.0.
const VOICES: File = File {
    name: "voices.onnx",
    url: "https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM/resolve/main/voxceleb_resnet34_LM.onnx",
    size: 26_530_309,
    sha256: "7bb2f06e9df17cdf1ef14ee8a15ab08ed28e8d0ef5054ee135741560df2ec068",
};

/// Without this, the Devanagari model spells English words in Hindi letters too.
const MIXED: &str = "मुझे यह favourite movie बहुत अच्छी लगी, और next weekend हम old city घूमने जाएंगे।";

pub struct Set {
    pub speech_model: PathBuf,
    pub vad: PathBuf,
    pub voices: PathBuf,
    pub lang: &'static str,
    /// An example that shows the model how to write.
    pub example: Option<&'static str>,
}
fn files(kind: &str) -> [&'static File; 3] {
    [if kind == "roman" { &ROMAN } else { &HINGLISH }, &SPEECH, &VOICES]
}
fn path(f: &File) -> PathBuf {
    config::home().join("models").join(f.name)
}
fn have(f: &File) -> bool {
    std::fs::metadata(path(f)).is_ok_and(|m| m.len() == f.size)
}

/// None until everything is downloaded.
pub fn installed(kind: &str) -> Option<Set> {
    let [m, s, v] = files(kind);
    // The Roman model was trained to treat its output as English.
    [m, s, v].iter().all(|f| have(f)).then(|| Set { speech_model: path(m), vad: path(s), voices: path(v), lang: if kind == "roman" { "en" } else { "hi" }, example: (kind != "roman").then_some(MIXED) })
}

/// Downloads what's missing and picks up where a broken download stopped.
pub fn install(kind: &str, mut progress: impl FnMut(&str, u64, u64)) -> Result<()> {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    std::fs::create_dir_all(config::home().join("models"))?;
    let http: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(15))).build().into();
    for f in files(kind) {
        if have(f) { continue }
        let part = path(f).with_extension("part");
        let mut tries = 0;
        loop {
            match fetch(&http, f, &part, &mut progress) {
                Ok(()) => break,
                Err(e) if tries < 4 && std::fs::metadata(&part).is_ok_and(|m| m.len() < f.size) => {
                    tries += 1;
                    eprintln!("\nConnection trouble, trying again: {e:#}");
                    std::thread::sleep(Duration::from_secs(tries * 2));
                }
                Err(e) => return Err(e),
            }
        }
        let mut h = Sha256::new();
        let mut file = std::fs::File::open(&part)?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 { break }
            h.update(&buf[..n]);
        }
        let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != f.sha256 {
            let _ = std::fs::remove_file(&part);
            bail!("{} isn't the file I expected, so I deleted it. Try again later", f.name);
        }
        std::fs::rename(&part, path(f))?;
    }
    Ok(())
}

fn fetch(http: &ureq::Agent, f: &File, part: &PathBuf, progress: &mut impl FnMut(&str, u64, u64)) -> Result<()> {
    let mut at = std::fs::metadata(part).map_or(0, |m| m.len());
    if at > f.size { std::fs::remove_file(part)?; at = 0 }
    if at == f.size { return Ok(()) }
    let mut r = http.get(f.url).header("Range", format!("bytes={at}-")).call().context("the download failed")?;
    if r.status() != 206 { at = 0 }
    let mut out = std::fs::OpenOptions::new().create(true).write(true).append(at > 0).truncate(at == 0).open(part)?;
    let mut body = r.body_mut().with_config().limit(f.size + 1).reader();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 { break }
        out.write_all(&buf[..n])?;
        at += n as u64;
        progress(f.name, at, f.size);
    }
    if at != f.size { bail!("the download stopped early") }
    Ok(())
}
