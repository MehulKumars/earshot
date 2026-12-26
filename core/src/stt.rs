//! Live transcription over one WebSocket per track.
//!
//! Audio stays queued until the engine confirms it, so a dropped connection resumes where it
//! left off. A track only connects once somebody speaks, and single-speaker tracks disconnect
//! again when they go quiet, since the engine bills for connected time.
use crate::{audio::loud, config::Config, dict::Dict, ms, samples, transcript::Token};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    net::{TcpStream, ToSocketAddrs},
    sync::{mpsc::{Receiver, RecvTimeoutError, Sender}, Arc},
    time::{Duration, Instant},
};
use tungstenite::{client::IntoClientRequest, stream::MaybeTlsStream, Error as Ws, Message, WebSocket};

#[derive(Debug)]
pub enum Event {
    Final { track: usize, session: u32, token: Token },
    /// Words that may still change, for the live view.
    Partial { track: usize, text: String },
    Online(usize),
    Offline(usize, String),
    /// Audio that never got transcribed.
    Missing(u64, u64),
    /// What the free model runs on.
    Device(String),
    /// The whole transcript again, with people told apart better.
    Rebuild(Vec<(usize, Token)>),
}

pub enum Input {
    Audio(u64, Arc<Vec<i16>>),
    End,
}

#[derive(Clone)]
pub struct Engine {
    key: String,
    languages: Vec<String>,
    terms: Vec<String>,
    host: String,
}

/// Tests may point at a stand-in server, but only on this computer.
fn test_server() -> Option<String> {
    let a = std::env::var("EARSHOT_TEST_SERVER").ok()?;
    a.parse::<std::net::SocketAddr>().ok().filter(|s| s.ip().is_loopback()).map(|s| s.to_string())
}

impl Engine {
    pub fn new(cfg: &Config, dict: &Dict, key: String) -> Engine {
        let host = match cfg.region.as_str() {
            "" | "us" => "soniox.com".into(),
            r => format!("{}.soniox.com", r.chars().filter(char::is_ascii_alphanumeric).collect::<String>()),
        };
        Engine { key, languages: cfg.languages.clone(), terms: dict.hints().iter().map(|s| s.to_string()).collect(), host }
    }
    pub(crate) fn key(&self) -> &str {
        &self.key
    }
    pub(crate) fn rest(&self) -> String {
        test_server().map(|s| format!("http://{s}")).unwrap_or(format!("https://api.{}", self.host))
    }
    pub(crate) fn request(&self, model: &str, many: bool) -> Value {
        json!({
            "model": model, "language_hints": self.languages, "enable_language_identification": true,
            "enable_speaker_diarization": many,
            "context": { "general": [{"key": "setting", "value": "voice call"}], "terms": self.terms },
        })
    }
    fn connect(&self, many: bool) -> Result<WebSocket<MaybeTlsStream<TcpStream>>> {
        let (url, addr) = match test_server() {
            Some(s) => (format!("ws://{s}/transcribe-websocket"), s),
            None => (format!("wss://stt-rt.{}/transcribe-websocket", self.host), format!("stt-rt.{}:443", self.host)),
        };
        let mut last = anyhow!("no address for the speech service");
        for a in addr.to_socket_addrs().context("no internet connection")? {
            match TcpStream::connect_timeout(&a, Duration::from_secs(5)) {
                Ok(tcp) => {
                    tcp.set_nodelay(true)?;
                    tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
                    tcp.set_write_timeout(Some(Duration::from_secs(10)))?;
                    let mut req = url.as_str().into_client_request()?;
                    req.headers_mut().insert("Authorization", format!("Bearer {}", self.key).parse().context("the key has odd characters in it")?);
                    let (mut ws, _) = tungstenite::client_tls(req, tcp).map_err(|e| anyhow!("{e}"))?;
                    let mut start = self.request("stt-rt-v6", many);
                    start["audio_format"] = json!("pcm_s16le");
                    start["sample_rate"] = json!(crate::RATE);
                    start["num_channels"] = json!(1);
                    // Quicker final words, but it hurts telling voices apart, so only for one voice.
                    start["enable_endpoint_detection"] = json!(!many);
                    ws.send(Message::text(start.to_string()))?;
                    match ws.get_mut() {
                        MaybeTlsStream::Plain(s) => s.set_nonblocking(true)?,
                        MaybeTlsStream::Rustls(s) => s.sock.set_nonblocking(true)?,
                        _ => bail!("unexpected connection type"),
                    }
                    return Ok(ws);
                }
                Err(e) => last = anyhow!("can't reach the speech service: {e}"),
            }
        }
        Err(last)
    }
}

fn blocked(e: &Ws) -> bool {
    matches!(e, Ws::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock)
}

struct Conn {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    /// Call position of this connection's first sample, and of the next one to send.
    base: u64,
    sent: u64,
    opened: Instant,
    heard_back: Instant,
    pinged: Instant,
    closing: Option<Instant>,
    done: bool,
}
impl Conn {
    fn put(&mut self, m: Message) -> Result<()> {
        match self.ws.write(m) {
            Err(e) if !blocked(&e) => Err(e.into()),
            _ => Ok(()),
        }
    }
    fn flush(&mut self) -> Result<()> {
        match self.ws.flush() {
            Err(e) if !blocked(&e) => Err(e.into()),
            _ => Ok(()),
        }
    }
}

pub struct Track {
    pub id: usize,
    /// Several people share this track, so the engine tells voices apart.
    pub many: bool,
}

const QUIET: u64 = 8_000; // ms without speech before a single-speaker track disconnects
const LEAD: u64 = 600; // ms kept from before somebody starts speaking
const KEEP: u64 = 30 * 60_000; // ms of audio held in memory while offline

pub fn run(engine: Engine, track: Track, rx: Receiver<Input>, tx: Sender<Event>) {
    let mut q: VecDeque<(u64, Arc<Vec<i16>>)> = VecDeque::new();
    let mut conn: Option<Conn> = None;
    let (mut wanted, mut last_loud, mut newest, mut session) = (false, 0u64, 0u64, 0u32);
    let (mut wait, mut retry) = (1u64, Instant::now());
    let (mut ending, mut rejected) = (None::<Instant>, false);
    let end = |p: &(u64, Arc<Vec<i16>>)| p.0 + p.1.len() as u64;
    loop {
        // 1. Take in audio.
        let mut first = true;
        loop {
            let m = if first { rx.recv_timeout(Duration::from_millis(20)) } else { rx.try_recv().map_err(|_| RecvTimeoutError::Timeout) };
            first = false;
            match m {
                Ok(Input::Audio(pos, data)) => {
                    newest = pos + data.len() as u64;
                    if loud(&data) {
                        last_loud = newest;
                        wanted = true;
                    }
                    q.push_back((pos, data));
                }
                Ok(Input::End) | Err(RecvTimeoutError::Disconnected) => {
                    ending.get_or_insert_with(Instant::now);
                    break;
                }
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
        if !wanted && conn.is_none() {
            while q.front().is_some_and(|p| end(p) + samples(LEAD) < newest) { q.pop_front(); }
        }
        if let Some(from) = q.front().map(|p| p.0).filter(|f| newest - f > samples(KEEP)) {
            while q.front().is_some_and(|p| newest - p.0 > samples(KEEP - 60_000)) { q.pop_front(); }
            let _ = tx.send(Event::Missing(ms(from), ms(q.front().map_or(newest, |p| p.0))));
        }

        // 2. Connect when there is something to say.
        if conn.is_none() && wanted && !rejected && Instant::now() >= retry && !q.is_empty() {
            match engine.connect(track.many) {
                Ok(ws) => {
                    let (now, base) = (Instant::now(), q[0].0);
                    session += 1;
                    conn = Some(Conn { ws, base, sent: base, opened: now, heard_back: now, pinged: now, closing: None, done: false });
                }
                Err(e) => {
                    let _ = tx.send(Event::Offline(track.id, format!("{e:#}")));
                    retry = Instant::now() + Duration::from_secs(wait);
                    wait = (wait * 2).min(15);
                }
            }
        }

        // 3. Send, then read whatever has come back.
        if let Some(c) = &mut conn {
            let r = (|| -> Result<()> {
                if c.closing.is_none() {
                    // After a reconnect, catch up at three times normal speed.
                    let limit = c.base + samples(c.opened.elapsed().as_millis() as u64 * 3 + 3_000);
                    for (pos, data) in q.iter() {
                        if *pos < c.sent { continue }
                        if c.sent >= limit { break }
                        let mut bytes = vec![0u8; ((pos - c.sent) * 2).min(samples(60_000) * 2) as usize];
                        bytes.extend(data.iter().flat_map(|s| s.to_le_bytes()));
                        c.sent = pos + data.len() as u64;
                        c.put(Message::binary(bytes))?;
                    }
                    let all = c.sent >= newest;
                    let quiet = !track.many && newest.saturating_sub(last_loud) > samples(QUIET);
                    if all && (ending.is_some() || quiet) {
                        c.put(Message::text(""))?;
                        c.closing = Some(Instant::now());
                    }
                }
                if c.pinged.elapsed() > Duration::from_secs(5) {
                    c.pinged = Instant::now();
                    c.put(Message::Ping(Default::default()))?;
                }
                c.flush()?;
                loop {
                    let m = match c.ws.read() {
                        Ok(m) => m,
                        Err(e) if blocked(&e) => break,
                        Err(e) => return Err(e.into()),
                    };
                    c.heard_back = Instant::now();
                    let Message::Text(t) = m else { continue };
                    let v: Value = serde_json::from_str(&t)?;
                    if !v["error_code"].is_null() || !v["error_type"].is_null() {
                        let code = v["error_code"].as_u64().unwrap_or(0);
                        rejected = matches!(code, 400..=403);
                        bail!("{}", match code {
                            401 | 403 => "Soniox didn't accept the key".to_string(),
                            402 => "your Soniox balance is empty".to_string(),
                            _ => v["error_message"].as_str().unwrap_or("the speech service had a problem").to_string(),
                        });
                    }
                    if wait != 0 { wait = 0; let _ = tx.send(Event::Online(track.id)); }
                    let mut live = String::new();
                    for k in v["tokens"].as_array().into_iter().flatten() {
                        let text = k["text"].as_str().unwrap_or("").to_string();
                        if k["is_final"] == json!(true) {
                            let at = |f: &str| ms(c.base) + k[f].as_f64().unwrap_or(0.0) as u64;
                            let speaker = k["speaker"].as_str().map(String::from).or_else(|| k["speaker"].as_u64().map(|n| n.to_string()));
                            let conf = k["confidence"].as_f64().unwrap_or(1.0) as f32;
                            let token = Token { text, conf, start: at("start_ms"), end: at("end_ms"), speaker };
                            let _ = tx.send(Event::Final { track: track.id, session, token });
                        } else {
                            live += &text;
                        }
                    }
                    let _ = tx.send(Event::Partial { track: track.id, text: live });
                    let done = c.base + samples(v["final_audio_proc_ms"].as_f64().unwrap_or(0.0) as u64);
                    while q.front().is_some_and(|p| end(p) <= done) { q.pop_front(); }
                    if v["finished"] == json!(true) { c.done = true; return Ok(()) }
                }
                if c.closing.is_some_and(|t| t.elapsed() > Duration::from_secs(10)) || c.heard_back.elapsed() > Duration::from_secs(20) {
                    bail!("the speech service stopped answering");
                }
                Ok(())
            })();
            if c.done {
                let sent = c.sent;
                while q.front().is_some_and(|p| end(p) <= sent) { q.pop_front(); }
                conn = None;
                wanted = q.iter().any(|(_, d)| loud(d));
            } else if let Err(e) = r {
                let _ = tx.send(Event::Offline(track.id, format!("{e:#}")));
                conn = None;
                wait = wait.max(1);
                retry = Instant::now() + Duration::from_secs(wait);
                wait = (wait * 2).min(15);
            }
        }

        // 4. Finish. Without a connection, give it a few seconds, then say what's missing.
        if let Some(since) = ending {
            let left = wanted && !q.is_empty();
            if conn.is_none() && (!left || rejected || since.elapsed() > Duration::from_secs(6)) || since.elapsed() > Duration::from_secs(45) {
                if left {
                    let _ = tx.send(Event::Missing(ms(q[0].0), ms(newest)));
                }
                return;
            }
        }
    }
}
