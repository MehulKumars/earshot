//! One call: its tracks, the live transcript, and the files it leaves behind.
use crate::{config::Config, dict::Dict, stt::{self, Engine, Event, Input, Track}, transcript::Transcript, write_atomic};
use anyhow::Result;
use std::{path::{Path, PathBuf}, sync::{mpsc::{channel, Receiver, Sender}, Arc}, thread::JoinHandle};

struct Live {
    name: Option<String>,
    tx: Sender<Input>,
    join: JoinHandle<()>,
    partial: String,
}
pub struct Session {
    pub t: Transcript,
    pub dict: Dict,
    pub started: chrono::DateTime<chrono::Local>,
    /// None while transcription works.
    pub problem: Option<String>,
    /// (microphone track, call track), when echo is possible.
    pub echo: Option<(usize, usize)>,
    pub length: u64,
    engine: Option<Engine>,
    tracks: Vec<Live>,
    ev: (Sender<Event>, Receiver<Event>),
    saved: usize,
}

impl Session {
    /// Without a key the call is still recorded, just not transcribed.
    pub fn new(cfg: &Config, key: Option<String>) -> Session {
        #[allow(deprecated)] // ring builds everywhere without extra tools
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dict = Dict::load();
        let engine = key.map(|k| Engine::new(cfg, &dict, k));
        Session {
            t: Transcript::default(), dict, started: chrono::Local::now(),
            problem: engine.is_none().then(|| "no speech key yet".into()),
            echo: None, length: 0, engine, tracks: vec![], ev: channel(), saved: 0,
        }
    }
    /// `name` for one known person, None for a mix of people.
    pub fn track(&mut self, name: Option<String>) -> usize {
        let id = self.tracks.len();
        let (tx, rx) = channel();
        let (engine, out, many) = (self.engine.clone(), self.ev.0.clone(), name.is_none());
        let join = std::thread::spawn(move || match engine {
            Some(e) => stt::run(e, Track { id, many }, rx, out),
            None => while let Ok(Input::Audio(..)) = rx.recv() {},
        });
        self.tracks.push(Live { name, tx, join, partial: String::new() });
        id
    }
    pub fn push(&self, track: usize, pos: u64, data: Vec<i16>) {
        let _ = self.tracks[track].tx.send(Input::Audio(pos, Arc::new(data)));
    }
    pub fn poll(&mut self) {
        while let Ok(e) = self.ev.1.try_recv() {
            match e {
                Event::Final { track, session, token } => self.t.add(track, session, self.tracks[track].name.as_deref(), token),
                Event::Partial { track, text } => self.tracks[track].partial = text,
                Event::Online(_) => self.problem = None,
                Event::Offline(_, why) => self.problem = Some(why),
                Event::Missing(a, b) => match self.t.missing.last_mut() {
                    Some(l) if a <= l.1 && b >= l.0 => *l = (l.0.min(a), l.1.max(b)),
                    _ => self.t.missing.push((a, b)),
                },
            }
        }
    }
    /// The newest words, for the live view.
    pub fn latest(&self) -> String {
        let live = self.tracks.iter().rev().find(|t| !t.partial.trim().is_empty());
        let last = self.t.segs.iter().max_by_key(|s| s.end);
        let who = match (live, last) {
            (Some(l), _) if l.name.is_some() => l.name.clone().unwrap(),
            (_, Some(s)) => s.speaker.clone(),
            _ => String::new(),
        };
        let mut words: Vec<&str> = last.filter(|s| s.speaker == who).map(|s| s.words.iter().rev().take(14).rev().map(|w| w.w.as_str()).collect()).unwrap_or_default();
        words.extend(live.iter().flat_map(|l| l.partial.split_whitespace()));
        let from = words.len().saturating_sub(14);
        if words.is_empty() { String::new() } else if who.is_empty() { words[from..].join(" ") } else { format!("{who}: {}", words[from..].join(" ")) }
    }
    fn when(&self) -> String {
        format!("{}, {}", self.started.format("%-d %B %Y %H:%M"), crate::clock(self.length))
    }
    pub fn save(&mut self, dir: &Path, title: &str) -> Result<()> {
        let json = self.t.json(title, &self.started.to_rfc3339(), self.length, self.echo);
        write_atomic(&dir.join("transcript.json"), &serde_json::to_vec(&json)?)?;
        write_atomic(&dir.join("transcript.md"), self.t.markdown(title, &self.when(), &self.dict, self.echo).as_bytes())?;
        self.saved = self.t.words();
        Ok(())
    }
    /// Keeps the files current during the call, so a crash or power cut loses seconds.
    pub fn autosave(&mut self, dir: &Path, title: &str) -> Result<()> {
        if self.t.words() != self.saved { self.save(dir, title) } else { Ok(()) }
    }
    /// Waits for the last words.
    pub fn end(&mut self, mut waiting: impl FnMut()) {
        for t in &self.tracks {
            let _ = t.tx.send(Input::End);
        }
        while self.tracks.iter().any(|t| !t.join.is_finished()) {
            std::thread::sleep(std::time::Duration::from_millis(50));
            self.poll();
            waiting();
        }
        self.poll();
        for t in &mut self.tracks { t.partial.clear() }
        self.t.missing.sort();
    }
}

/// "2026-12-26 10.15 Discord", with characters Windows refuses taken out.
pub fn folder(cfg: &Config, started: &chrono::DateTime<chrono::Local>, title: &str) -> PathBuf {
    let clean: String = title.chars().filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c)).take(60).collect();
    let base = cfg.calls_dir().join(format!("{} {}", started.format("%Y-%m-%d %H.%M"), clean.trim().trim_end_matches('.')));
    let mut p = base.clone();
    let mut n = 2;
    while p.exists() {
        p = PathBuf::from(format!("{} {n}", base.display()));
        n += 1;
    }
    p
}

/// Copies a finished call to the second folder or rclone remote. Returns what went wrong, if anything.
pub fn copy_out(cfg: &Config, dir: &Path) -> Result<()> {
    let name = dir.file_name().unwrap_or_default();
    let to = cfg.copy_to.trim();
    if !to.is_empty() {
        let dest = Path::new(to).join(name);
        std::fs::create_dir_all(&dest)?;
        for f in std::fs::read_dir(dir)?.flatten().filter(|f| f.path().is_file()) {
            std::fs::copy(f.path(), dest.join(f.file_name()))?;
        }
    }
    let to = cfg.rclone_to.trim();
    if !to.is_empty() {
        let mut c = std::process::Command::new("rclone");
        c.arg("copy").arg(dir).arg(format!("{}/{}", to.trim_end_matches('/'), name.to_string_lossy()));
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // no console window
        let o = c.output().map_err(|e| anyhow::anyhow!("rclone didn't start: {e}"))?;
        anyhow::ensure!(o.status.success(), "rclone failed: {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or(""));
    }
    Ok(())
}
