//! Free transcription on this computer. Cuts each track into pieces of speech, hands them to
//! `earshot-local`, and works out who is who from the sound of each voice.
use crate::{audio::loud, models::Set, ms, stt::{Event, Input}, transcript::Token, RATE};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{atomic::{AtomicUsize, Ordering}, mpsc::{Receiver, Sender}, Arc},
};

const FRAME: usize = 480; // 30 ms
const PAUSE: usize = 16; // frames, about half a second
const LEAD: usize = 10;
const LONG: usize = 24 * RATE as usize; // the models take up to 30 s at once

pub struct Piece {
    pub track: usize,
    pub at: u64,
    pub pcm: Vec<i16>,
}

/// Cuts a stream of audio at the pauses.
pub struct Cutter {
    track: usize,
    buf: Vec<i16>,
    at: u64,
    done: usize,
    speech: usize,
    quiet: usize,
    floor: f32,
}
impl Cutter {
    pub fn new(track: usize) -> Cutter {
        Cutter { track, buf: vec![], at: 0, done: 0, speech: 0, quiet: 0, floor: 60.0 }
    }
    pub fn push(&mut self, pos: u64, data: &[i16], mut out: impl FnMut(Piece)) {
        let next = self.at + self.buf.len() as u64;
        if pos > next {
            let gap = (pos - next) as usize;
            if gap > RATE as usize * 2 {
                self.finish(&mut out);
                self.at = pos;
            } else {
                self.buf.resize(self.buf.len() + gap, 0);
            }
        }
        self.buf.extend_from_slice(data);
        while self.done + FRAME <= self.buf.len() {
            let f = &self.buf[self.done..self.done + FRAME];
            let rms = (f.iter().map(|&x| (x as f32).powi(2)).sum::<f32>() / FRAME as f32).sqrt();
            // Follows the room: a fan raises the bar slowly, a quiet moment lowers it at once.
            self.floor = if rms < self.floor { self.floor * 0.8 + rms * 0.2 } else { self.floor * 1.002 + 0.02 };
            let loud = rms > (self.floor * 3.0).clamp(90.0, 900.0);
            self.done += FRAME;
            if loud { self.speech += 1; self.quiet = 0 } else { self.quiet += 1 }
            if self.speech == 0 {
                self.drop_front(self.done.saturating_sub(LEAD * FRAME));
            } else if self.quiet >= PAUSE {
                if self.speech >= 4 { self.cut(self.done - (PAUSE - LEAD) * FRAME, &mut out) }
                else { self.drop_front(self.done - LEAD * FRAME) }
                self.speech = 0;
            } else if self.done >= LONG {
                // Nobody paused: cut at the quietest moment of the last six seconds.
                let from = self.done - 6 * RATE as usize;
                let at = (from..self.done - FRAME).step_by(FRAME).min_by_key(|&i| self.buf[i..i + FRAME].iter().map(|&x| (x as i64).pow(2)).sum::<i64>()).unwrap_or(from);
                self.cut(at + FRAME / 2, &mut out);
                self.speech = 4;
            }
        }
    }
    fn drop_front(&mut self, n: usize) {
        self.buf.drain(..n);
        self.at += n as u64;
        self.done -= n;
    }
    fn cut(&mut self, n: usize, out: &mut impl FnMut(Piece)) {
        out(Piece { track: self.track, at: self.at, pcm: self.buf[..n].to_vec() });
        self.drop_front(n);
    }
    pub fn finish(&mut self, out: &mut impl FnMut(Piece)) {
        if self.speech >= 4 { let n = self.buf.len(); self.done = n; self.cut(n, out) }
        self.at += self.buf.len() as u64;
        self.buf.clear();
        (self.done, self.speech, self.quiet) = (0, 0, 0);
    }
}

/// Per track: audio in, pieces out.
pub fn cut_track(track: usize, rx: Receiver<Input>, jobs: Sender<Piece>, waiting: Arc<AtomicUsize>) {
    let mut c = Cutter::new(track);
    let mut send = |p: Piece| { waiting.fetch_add(1, Ordering::Relaxed); let _ = jobs.send(p); };
    while let Ok(Input::Audio(pos, data)) = rx.recv() { c.push(pos, &data, &mut send) }
    c.finish(&mut send);
}

struct Worker {
    p: Child,
    i: ChildStdin,
    o: BufReader<ChildStdout>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.p.kill();
        let _ = self.p.wait();
    }
}
pub fn program() -> PathBuf {
    std::env::current_exe().unwrap_or_default().with_file_name(if cfg!(windows) { "earshot-local.exe" } else { "earshot-local" })
}
impl Worker {
    fn start(set: &Set, cpu: bool) -> Result<(Worker, String)> {
        let mut c = Command::new(program());
        c.arg("--model").arg(&set.speech_model).arg("--vad").arg(&set.vad).arg("--voice").arg(&set.voices).args(["--lang", set.lang, "--short"]);
        if let Some(e) = set.example { c.args(["--prompt", e]); }
        if cpu { c.arg("--cpu"); }
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000 | 0x0000_4000); // no window, yields to other apps
        let mut p = c.spawn().context("earshot-local is missing")?;
        let mut w = Worker { i: p.stdin.take().unwrap(), o: BufReader::new(p.stdout.take().unwrap()), p };
        let v = w.read()?;
        Ok((w, v["ready"].as_str().unwrap_or("").to_string()))
    }
    fn read(&mut self) -> Result<Value> {
        let mut l = String::new();
        if self.o.read_line(&mut l)? == 0 { bail!("the speech model stopped") }
        let v: Value = serde_json::from_str(&l)?;
        if let Some(e) = v["error"].as_str() { bail!("{e}") }
        Ok(v)
    }
    fn ask(&mut self, pcm: &[i16], voice: bool) -> Result<Value> {
        writeln!(self.i, "{}", json!({"samples": pcm.len(), "voice": voice}))?;
        self.i.write_all(&pcm.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<u8>>())?;
        self.i.flush()?;
        self.read()
    }
}

struct Said {
    track: usize,
    from: u64,
    to: u64,
    words: Vec<(String, f32)>,
    voice: Option<Vec<f32>>,
}
impl Said {
    /// The models give no times, so words share the piece by length. Good to a second or so.
    fn tokens(&self, speaker: &str) -> impl Iterator<Item = (usize, Token)> + '_ {
        let all: usize = self.words.iter().map(|w| w.0.chars().count() + 1).sum::<usize>().max(1);
        let (span, mut n, speaker) = (self.to - self.from, 0, speaker.to_string());
        self.words.iter().map(move |(w, c)| {
            let start = self.from + span * n as u64 / all as u64;
            n += w.chars().count() + 1;
            (self.track, Token { text: format!(" {w}"), conf: *c, start, end: self.from + span * n as u64 / all as u64, speaker: Some(speaker.clone()) })
        })
    }
}

/// Runs until every track has ended. `many[track]` says whether it holds several people.
pub fn run(set: Set, many: impl Fn(usize) -> bool, jobs: Receiver<Piece>, tx: Sender<Event>, waiting: Arc<AtomicUsize>) {
    let mut worker: Option<Worker> = None;
    let (mut cpu, mut dead) = (false, false);
    let mut said: Vec<Said> = vec![];
    let mut known: Vec<(Vec<f32>, f32)> = vec![]; // voices so far, for the live view
    while let Ok(p) = jobs.recv() {
        let (from, to) = (ms(p.at), ms(p.at + p.pcm.len() as u64));
        let mut answer = None;
        while answer.is_none() && !dead {
            let r = (|| {
                if worker.is_none() {
                    let (w, device) = Worker::start(&set, cpu)?;
                    let _ = tx.send(Event::Device(device));
                    worker = Some(w);
                }
                worker.as_mut().unwrap().ask(&p.pcm, many(p.track))
            })();
            match r {
                Ok(v) => answer = Some(v),
                Err(e) => {
                    worker = None;
                    // Usually the graphics card is out of memory. The processor is slower but works.
                    if cpu { dead = true; let _ = tx.send(Event::Offline(p.track, format!("{e:#}"))); }
                    cpu = true;
                }
            }
        }
        waiting.fetch_sub(1, Ordering::Relaxed);
        let Some(v) = answer else { let _ = tx.send(Event::Missing(from, to)); continue };
        let _ = tx.send(Event::Online(p.track));
        let words: Vec<(String, f32)> = v["words"].as_array().into_iter().flatten()
            .filter_map(|w| Some((w[0].as_str()?.to_string(), w[1].as_f64()? as f32 * SURE))).collect();
        if words.is_empty() { continue }
        let voice = v["voice"].as_array().map(|a| a.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect::<Vec<_>>());
        let s = Said { track: p.track, from, to, words, voice };
        let who = nearest(&mut known, s.voice.as_deref());
        for (track, token) in s.tokens(&who) { let _ = tx.send(Event::Final { track, session: 0, token }); }
        said.push(s);
    }
    // With the whole call heard, sorting the voices again gets more of them right.
    let who = people(&said.iter().map(|s| (s.voice.as_deref(), s.to - s.from)).collect::<Vec<_>>());
    let mut order: Vec<usize> = (0..said.len()).collect();
    order.sort_by_key(|&i| said[i].from);
    let _ = tx.send(Event::Rebuild(order.into_iter().flat_map(|i| said[i].tokens(&who[i].to_string()).collect::<Vec<_>>()).collect()));
}

fn like(a: &[f32], b: &[f32]) -> f32 {
    let d: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let n = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    d / n(a) / n(b)
}
const SAME: f32 = 0.42;
/// These models are too sure of themselves. In tests, marking words below 0.7 caught about twice as
/// many mistakes as 0.6, so 0.7 here becomes the 0.6 that the transcript marks at.
const SURE: f32 = 0.6 / 0.7;

fn nearest(known: &mut Vec<(Vec<f32>, f32)>, v: Option<&[f32]>) -> String {
    let Some(v) = v else { return known.len().saturating_sub(1).to_string() };
    let best = known.iter().enumerate().map(|(i, k)| (i, like(&k.0, v))).max_by(|a, b| a.1.total_cmp(&b.1));
    match best {
        Some((i, s)) if s > SAME => {
            known[i].0.iter_mut().zip(v).for_each(|(a, b)| *a += b);
            i.to_string()
        }
        _ => { known.push((v.to_vec(), 1.0)); (known.len() - 1).to_string() }
    }
}

/// Which person said each piece. Long pieces decide who exists; short ones join the closest.
pub fn people(v: &[(Option<&[f32]>, u64)]) -> Vec<usize> {
    let solid: Vec<usize> = (0..v.len()).filter(|&i| v[i].0.is_some() && v[i].1 >= 1500).collect();
    let solid = if solid.is_empty() { (0..v.len()).filter(|&i| v[i].0.is_some()).collect() } else { solid };
    // Every group starts as one piece. Keep joining the two most alike.
    let mut groups: Vec<(Vec<f32>, Vec<usize>)> = solid.iter().map(|&i| (v[i].0.unwrap().to_vec(), vec![i])).collect();
    let mut sim: Vec<Vec<f32>> = groups.iter().map(|a| groups.iter().map(|b| like(&a.0, &b.0)).collect()).collect();
    loop {
        let mut best = (SAME, 0, 0);
        for i in 0..groups.len() { for j in 0..i { if sim[i][j] > best.0 { best = (sim[i][j], i, j) } } }
        let (_, i, j) = best;
        if i == j { break }
        let (gi, gj) = (groups[i].1.len() as f32, groups[j].1.len() as f32);
        // Average likeness of the members, so one odd piece can't chain two people together.
        for k in 0..groups.len() {
            let s = (sim[i][k] * gi + sim[j][k] * gj) / (gi + gj);
            sim[j][k] = s;
            sim[k][j] = s;
        }
        let g = groups.swap_remove(i);
        groups[j].0.iter_mut().zip(&g.0).for_each(|(a, b)| *a += b);
        groups[j].1.extend(g.1);
        sim.swap_remove(i);
        sim.iter_mut().for_each(|r| { r.swap_remove(i); });
    }
    let mut who: Vec<usize> = vec![0; v.len()];
    let mut last = 0;
    for i in 0..v.len() {
        if let Some(e) = v[i].0 {
            let own = groups.iter().position(|g| g.1.contains(&i));
            last = own.or_else(|| groups.iter().enumerate().max_by(|a, b| like(&a.1.0, e).total_cmp(&like(&b.1.0, e))).map(|x| x.0)).unwrap_or(0);
        }
        who[i] = last;
    }
    who
}

/// Any speech at all, to skip loading the model for a silent recording.
pub fn any_sound(s: &[i16]) -> bool {
    s.chunks(1600).any(loud)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sound(parts: &[(f32, f32)]) -> Vec<i16> {
        let mut seed = 1u32;
        parts.iter().flat_map(|&(secs, amp)| (0..(secs * 16000.0) as usize).map(move |_| amp).collect::<Vec<_>>()).map(|amp| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 16) as f32 / 32768.0 - 1.0) * amp
        }).map(|x| x as i16).collect()
    }
    fn cut(s: &[i16]) -> Vec<(f32, f32)> {
        let (mut c, mut v) = (Cutter::new(0), vec![]);
        for (i, d) in s.chunks(700).enumerate() { c.push(i as u64 * 700, d, |p| v.push(p)) }
        c.finish(&mut |p| v.push(p));
        v.iter().map(|p| (p.at as f32 / 16000.0, p.pcm.len() as f32 / 16000.0)).collect()
    }
    #[test]
    fn cuts_at_pauses_and_keeps_times() {
        let v = cut(&sound(&[(2.0, 40.0), (3.0, 4000.0), (1.5, 40.0), (0.05, 5000.0), (2.0, 40.0), (1.0, 3000.0), (1.0, 40.0)]));
        assert_eq!(v.len(), 2, "{v:?}");
        assert!((v[0].0 - 1.7).abs() < 0.1 && (v[0].1 - 3.6).abs() < 0.2, "{v:?}");
        assert!((v[1].0 - 8.25).abs() < 0.1, "{v:?}");
    }
    #[test]
    fn long_talk_is_split_without_losing_any() {
        let v = cut(&sound(&[(1.0, 30.0), (70.0, 4000.0), (1.0, 30.0)]));
        assert!(v.len() >= 3 && v.iter().all(|p| p.1 <= 24.1), "{v:?}");
        for w in v.windows(2) { assert!((w[0].0 + w[0].1 - w[1].0).abs() < 0.001, "{v:?}") }
        assert!(v.iter().map(|p| p.1).sum::<f32>() > 70.0);
    }
    #[test]
    fn a_noisy_room_is_not_one_endless_sentence() {
        let v = cut(&sound(&[(40.0, 400.0), (3.0, 6000.0), (5.0, 400.0)]));
        assert!(v.iter().any(|p| p.0 > 39.0 && p.1 < 4.5), "{v:?}");
    }
    #[test]
    fn voices_are_grouped_by_likeness() {
        let mk = |a: f32, b: f32, c: f32| vec![a, b, c];
        let (a1, a2, b1, b2, s) = (mk(1.0, 0.1, 0.0), mk(0.9, 0.2, 0.1), mk(0.0, 1.0, 0.1), mk(0.1, 0.9, 0.0), mk(0.5, 0.8, 0.0));
        let w = people(&[(Some(&a1), 3000), (Some(&b1), 3000), (Some(&a2), 2000), (None, 200), (Some(&s), 500), (Some(&b2), 4000)]);
        assert_eq!((w[0], w[1]), (w[2], w[5]));
        assert_ne!(w[0], w[1]);
        assert_eq!((w[3], w[4]), (w[0], w[1]));
    }
}
