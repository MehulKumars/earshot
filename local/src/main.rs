//! Loads the speech model once, then answers requests on stdin until it closes. Earshot starts
//! this when there is something to transcribe, so the graphics memory is free the rest of the time.
//!
//! Request: one line of JSON {"samples": n, "voice": bool}, then n 16-bit samples at 16 kHz.
//! Answer: one line of JSON {"words": [[text, confidence], ...], "voice": [..] or null}
mod voice;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use whisper_rs::{whisper_rs_sys as sys, FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperVadContext, WhisperVadContextParams};

/// The real graphics card if there is one, not the small one inside the processor.
fn graphics() -> Option<(i32, String)> {
    let mut found: Vec<(bool, i32, String)> = vec![];
    unsafe {
        let mut n = 0;
        for i in 0..sys::ggml_backend_dev_count() {
            let d = sys::ggml_backend_dev_get(i);
            let kind = sys::ggml_backend_dev_type(d) as i32; // 1 = card, 2 = built into the processor
            if kind == 1 || kind == 2 {
                let name = std::ffi::CStr::from_ptr(sys::ggml_backend_dev_description(d)).to_string_lossy().into_owned();
                found.push((kind == 2, n, name));
                n += 1;
            }
        }
    }
    found.sort();
    found.into_iter().next().map(|(_, n, name)| (n, name))
}

fn main() {
    if let Err(e) = run() {
        println!("{}", json!({"error": format!("{e:#}")}));
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let cpu = args.iter().any(|a| a == "--cpu");
    let lang = get("--lang").unwrap_or("hi".into());
    let (short, prompt) = (args.iter().any(|a| a == "--short"), get("--prompt"));
    whisper_rs::install_logging_hooks(); // without a log feature this silences the engine
    let gpu = if cpu { None } else { graphics() };
    let threads = std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).max(n.get().min(4)).min(8)) as i32;

    let mut p = WhisperContextParameters::default();
    p.use_gpu(gpu.is_some());
    p.flash_attn(gpu.is_some());
    if let Some((n, _)) = &gpu { p.gpu_device(*n); }
    let ctx = WhisperContext::new_with_params(get("--model").context("--model is missing")?, p).context("couldn't load the speech model")?;
    let mut state = ctx.create_state().context("not enough memory for the speech model")?;
    let mut vad = match get("--vad") {
        Some(f) => {
            let mut p = WhisperVadContextParams::new();
            p.set_n_threads(threads.min(4));
            p.set_use_gpu(false);
            Some(WhisperVadContext::new(&f, p).context("couldn't load the speech detector")?)
        }
        None => None,
    };
    let voice = get("--voice").map(|f| voice::Voice::load(&f)).transpose().context("couldn't load the voice model")?;

    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", json!({"ready": gpu.map_or("processor".to_string(), |g| g.1)}))?;
    out.flush()?;
    let mut input = std::io::stdin().lock();
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 { return Ok(()) }
        let req: Value = serde_json::from_str(&line)?;
        let n = req["samples"].as_u64().unwrap_or(0) as usize;
        if n > 16_000 * 60 { bail!("piece too long") }
        let mut bytes = vec![0u8; n * 2];
        input.read_exact(&mut bytes)?;
        let pcm: Vec<i16> = bytes.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        let mut x: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();

        // Music, typing and pings aren't speech, and speech models invent words for them.
        if let Some(v) = &mut vad {
            v.detect_speech(&x)?;
            let heard = v.probabilities().iter().filter(|&&p| p > 0.5).count() * 32;
            if heard < 160 {
                writeln!(out, "{}", json!({"words": [], "voice": null}))?;
                out.flush()?;
                continue;
            }
        }
        // Quiet voices are read better when brought up to a normal level.
        let peak = x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        if peak > 0.0 && peak < 0.3 { x.iter_mut().for_each(|v| *v *= 0.5 / peak) }
        x.resize(x.len().max(17_600), 0.0); // it skips anything under a second

        let mut p = FullParams::new(SamplingStrategy::BeamSearch { beam_size: 5, patience: -1.0 });
        p.set_n_threads(threads);
        p.set_language(Some(&lang));
        p.set_no_context(true);
        if short {
            // The model normally looks at 30 seconds, mostly silence here. Look at what's there, and a bit more.
            p.set_audio_ctx(((x.len() / 320 + 100) as i32 / 64 * 64 + 64).clamp(384, 1500));
        }
        if let Some(t) = &prompt { p.set_initial_prompt(t) }
        p.set_no_timestamps(true);
        p.set_single_segment(true);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        state.full(p, &x).context("the speech model failed")?;

        // Tokens can end halfway through a Hindi letter, so words are built from bytes.
        let mut words: Vec<(Vec<u8>, f32, u32)> = vec![];
        for s in state.as_iter() {
            for t in (0..s.n_tokens()).filter_map(|i| s.get_token(i)).filter(|t| t.token_id() < ctx.token_eot()) {
                let b = t.to_bytes()?;
                let lp = t.token_probability().max(1e-6).ln();
                match words.last_mut() {
                    Some(w) if b.first() != Some(&b' ') => { w.0.extend(b); w.1 += lp; w.2 += 1 }
                    _ => words.push((b.to_vec(), lp, 1)),
                }
            }
        }
        let mut words: Vec<(String, f32)> = words.into_iter()
            .map(|(b, lp, n)| (String::from_utf8_lossy(&b).trim().to_string(), (lp / n as f32).exp()))
            .filter(|(w, _)| !w.is_empty() && w != "nan").collect();
        calm(&mut words);
        let print = match &voice {
            Some(v) if !words.is_empty() && req["voice"] == json!(true) => v.print(&pcm)?,
            _ => None,
        };
        writeln!(out, "{}", json!({"words": words, "voice": print}))?;
        out.flush()?;
    }
}

/// Speech models sometimes get stuck repeating themselves. Keep one copy, marked as unsure.
fn calm(words: &mut Vec<(String, f32)>) {
    for size in 1..=8 {
        let mut i = 0;
        while i + size * 4 <= words.len() {
            let same = |a: usize| (0..size).all(|k| words[i + k].0 == words[a + k].0);
            let mut end = i + size;
            while end + size <= words.len() && same(end) { end += size }
            if end - i >= size * 4 {
                words.drain(i + size..end);
                words[i..i + size].iter_mut().for_each(|w| w.1 = w.1.min(0.3));
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stuck_repeats_collapse_but_normal_emphasis_stays() {
        let mk = |s: &str| s.split(' ').map(|w| (w.to_string(), 0.9)).collect::<Vec<_>>();
        let show = |v: &[(String, f32)]| v.iter().map(|w| w.0.clone()).collect::<Vec<_>>().join(" ");
        let mut a = mk("ok theek hai theek hai theek hai theek hai theek hai bye");
        calm(&mut a);
        assert_eq!(show(&a), "ok theek hai bye");
        assert_eq!(a[1].1, 0.3);
        let mut b = mk("haan haan haan bolo");
        calm(&mut b);
        assert_eq!(show(&b), "haan haan haan bolo");
    }
    #[test]
    fn features_match_kaldi() {
        // tests/kaldi.txt was made by kaldi-native-fbank from this same signal.
        let s: Vec<i16> = (0..8000).map(|i| { let t = i as f64 / 16000.0; ((t * 1500.0 * (1.0 + t)).sin() * 8000.0 + (t * 9000.0).sin() * 1500.0) as i16 }).collect();
        let want: Vec<f32> = include_str!("../tests/kaldi.txt").split_whitespace().map(|x| x.parse().unwrap()).collect();
        let got = voice::Fbank::new().compute(&s);
        assert_eq!(got.len() * 80, want.len());
        let worst = got.iter().flatten().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(worst < 0.05, "off by {worst}");
    }
}
