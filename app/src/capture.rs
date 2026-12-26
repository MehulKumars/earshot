//! Microphone and call audio, both as 16 kHz mono. No bot joins and nothing is injected into
//! other apps: this is the sound going to your speakers.
use std::{sync::{atomic::{AtomicBool, Ordering}, mpsc::Sender, Arc}, time::Duration};

pub const MIC: usize = 0;
pub const CALL: usize = 1;

pub enum Sound {
    Data(usize, Vec<i16>),
    /// Couldn't record this source. None when it works again.
    Problem(usize, Option<String>),
}

pub fn start(src: usize, tx: Sender<Sound>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut failed = false;
        while !stop.load(Ordering::Relaxed) {
            // Returns Ok when the device changed, such as when headphones are plugged in.
            let mut ok = || if failed { failed = false; let _ = tx.send(Sound::Problem(src, None)); };
            if let Err(e) = sys::pump(src, &tx, &stop, &mut ok) {
                failed = true;
                let _ = tx.send(Sound::Problem(src, Some(format!("{e:#}"))));
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    });
}

/// Turns a program's name into what you'd call the call. None for apps that aren't calls.
pub fn call_name(program: &str) -> Option<&'static str> {
    let p = program.to_lowercase();
    Some(match p.trim_end_matches(".exe") {
        x if x.contains("discord") || x == "vesktop" || x == "webcord" => "Discord",
        x if x.starts_with("zoom") || x == "cpthost" => "Zoom",
        x if x.contains("teams") => "Teams",
        x if x.starts_with("slack") => "Slack",
        x if x.starts_with("whatsapp") => "WhatsApp",
        x if x.starts_with("telegram") => "Telegram",
        "chrome" | "google-chrome" | "chromium" | "msedge" | "firefox" | "firefox-bin" | "brave" | "vivaldi" | "opera" | "zen" | "arc" => "Browser call",
        _ => return None,
    })
}
/// The call app using the microphone right now.
pub fn current_call() -> Option<&'static str> {
    let apps = sys::mic_apps();
    let mut names: Vec<_> = apps.iter().filter_map(|a| call_name(a)).collect();
    names.sort_by_key(|n| *n == "Browser call"); // a real call app beats a browser tab
    names.first().copied()
}

#[cfg(windows)]
mod sys {
    use super::*;
    use anyhow::{Context, Result};
    use std::collections::VecDeque;
    use wasapi::*;

    /// Programs with an active audio session on a device, such as "Discord.exe".
    fn programs(d: &Device) -> Vec<String> {
        let list = || -> Result<Vec<String>> {
            let sessions = d.get_iaudiosessionmanager()?.get_audiosessionenumerator()?;
            let mut v = vec![];
            for s in &sessions {
                let Ok(s) = s else { continue };
                if s.get_state().ok() == Some(SessionState::Active) {
                    // ...\Discord.exe%b{00000000-...}
                    let id = s.get_session_identifier().unwrap_or_default();
                    v.push(id.split("%b").next().unwrap_or("").rsplit('\\').next().unwrap_or("").to_string());
                }
            }
            Ok(v)
        };
        list().unwrap_or_default()
    }
    /// The device the call app is using, which isn't always the Windows default.
    fn pick(e: &DeviceEnumerator, dir: Direction) -> Result<Device> {
        if let Ok(all) = e.get_device_collection(dir) {
            for browser in [false, true] {
                for d in all.into_iter().flatten() {
                    if programs(&d).iter().filter_map(|p| call_name(p)).any(|n| (n == "Browser call") == browser) {
                        return Ok(d);
                    }
                }
            }
        }
        Ok(e.get_default_device(dir)?)
    }
    pub fn mic_apps() -> Vec<String> {
        let _ = initialize_mta().ok();
        let Ok(e) = DeviceEnumerator::new() else { return vec![] };
        let Ok(all) = e.get_device_collection(Direction::Capture) else { return vec![] };
        all.into_iter().flatten().flat_map(|d| programs(&d)).collect()
    }
    pub fn pump(src: usize, tx: &Sender<Sound>, stop: &AtomicBool, ok: &mut dyn FnMut()) -> Result<()> {
        let _ = initialize_mta().ok();
        let e = DeviceEnumerator::new()?;
        let dir = if src == MIC { Direction::Capture } else { Direction::Render };
        let what = if src == MIC { "no microphone found" } else { "no speakers or headphones found" };
        let dev = pick(&e, dir).context(what)?;
        let id = dev.get_id()?;
        let mut client = dev.get_iaudioclient()?;
        // Windows converts to 16 kHz mono itself. Capturing from an output device is its loopback mode.
        let fmt = WaveFormat::new(16, 16, SampleType::Int, 16_000, 1, None);
        let mode = StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 2_000_000 };
        client.initialize_client(&fmt, Direction::Capture, mode, None)
            .context(if src == MIC { "Windows blocked the microphone. Check Settings, Privacy, Microphone" } else { "can't record this output device" })?;
        let cap = client.get_audiocaptureclient()?;
        client.start_stream()?;
        ok();
        let mut buf: VecDeque<u8> = VecDeque::new();
        let mut n = 0u32;
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
            while cap.get_next_packet_size()?.unwrap_or(0) > 0 {
                cap.read_from_device_to_deque(&mut buf)?;
            }
            if buf.len() >= 2 {
                let even = buf.len() / 2 * 2;
                let b: Vec<u8> = buf.drain(..even).collect();
                let _ = tx.send(Sound::Data(src, b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()));
            }
            n += 1;
            if n % 100 == 0 && pick(&e, dir)?.get_id()? != id {
                break;
            }
        }
        let _ = client.stop_stream();
        Ok(())
    }
}

#[cfg(not(windows))]
mod sys {
    use super::*;
    use anyhow::{bail, Context, Result};
    use std::{io::Read, process::{Command, Stdio}};

    fn pactl(args: &[&str]) -> Option<String> {
        let o = Command::new("pactl").args(args).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }
    pub fn mic_apps() -> Vec<String> {
        let v: serde_json::Value = pactl(&["-f", "json", "list", "source-outputs"]).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        v.as_array().into_iter().flatten().filter_map(|o| {
            let p = &o["properties"];
            p["application.process.binary"].as_str().or(p["application.name"].as_str()).map(String::from)
        }).collect()
    }
    /// parec works on PipeWire and PulseAudio, and the sound server does the resampling.
    pub fn pump(src: usize, tx: &Sender<Sound>, stop: &AtomicBool, ok: &mut dyn FnMut()) -> Result<()> {
        let (query, dev) = if src == MIC { ("get-default-source", "@DEFAULT_SOURCE@") } else { ("get-default-sink", "@DEFAULT_MONITOR@") };
        let now = pactl(&[query]).context("no sound server found. Install pipewire-pulse and libpulse")?;
        let mut p = Command::new("parec")
            .args(["--raw", "--format=s16le", "--rate=16000", "--channels=1", "--latency-msec=40", "--client-name=earshot", "-d", dev])
            .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().context("parec is missing. Install libpulse")?;
        let mut out = p.stdout.take().unwrap();
        let (mut buf, mut half, mut n, mut checked) = ([0u8; 4096], None::<u8>, 0u32, std::time::Instant::now());
        let r = loop {
            if stop.load(Ordering::Relaxed) { break Ok(()) }
            let got = match out.read(&mut buf) { Ok(0) | Err(_) => break Err(()), Ok(g) => g };
            if n == 0 { ok() }
            n += 1;
            let bytes: Vec<u8> = half.take().into_iter().chain(buf[..got].iter().copied()).collect();
            if bytes.len() % 2 == 1 { half = bytes.last().copied() }
            let _ = tx.send(Sound::Data(src, bytes.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()));
            if checked.elapsed() > Duration::from_secs(2) {
                checked = std::time::Instant::now();
                if pactl(&[query]).is_some_and(|d| d != now) { break Ok(()) }
            }
        };
        let _ = p.kill();
        let _ = p.wait();
        if r.is_err() { bail!("{}", if src == MIC { "the microphone stopped" } else { "the output device stopped" }) }
        Ok(())
    }
}
