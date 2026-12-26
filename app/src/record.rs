//! One recording, from start to saved files. This process exists only while a call is recorded.
use crate::{capture::{self, Sound, CALL, MIC}, ipc, status};
use anyhow::Result;
use earshot_core::{audio::{loud, Recorder, Timeline}, clock, config::{soniox_key, Config}, ms, samples, session::{copy_out, folder, Session}, transcript::Mark};
use std::{path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering}, mpsc::channel, Arc}, time::{Duration, Instant}};

pub fn run() -> Result<()> {
    let (cmd_tx, cmds) = channel();
    if ipc::listen(cmd_tx).is_err() {
        return Ok(()); // a double click: the first one is already recording
    }
    let r = go(&cmds);
    if let Err(e) = &r {
        status::write(&[("state", "error".into()), ("problem", format!("{e:#}"))]);
        status::announce();
    }
    r
}

fn go(cmds: &std::sync::mpsc::Receiver<String>) -> Result<()> {
    // Listen first, read settings second, so the first word isn't lost.
    let t0 = Instant::now();
    let now = || samples(t0.elapsed().as_millis() as u64);
    let (tx, sound) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    capture::start(MIC, tx.clone(), stop.clone());
    capture::start(CALL, tx, stop.clone());

    let cfg = Config::load()?;
    let mut s = Session::new(&cfg, soniox_key());
    let me = s.track(Some(cfg.my_name.clone()));
    let them = s.track(None);
    s.echo = Some((me, them));
    let mut title = "Call".to_string();
    let mut dir = folder(&cfg, &s.started, &title);
    std::fs::create_dir_all(&dir)?;
    let mut wav = Recorder::new(&dir.join("audio.wav"), 2)?;

    let mut line = Timeline::new(2);
    let mut paused = false;
    let mut trouble: [Option<String>; 2] = [None, None];
    let (mut mic_heard, mut last_sound, mut call_seen, mut call_gone) = (false, Instant::now(), false, None::<Instant>);
    let (mut next_status, mut next_save, mut next_call) = (Instant::now(), Instant::now() + Duration::from_secs(10), Instant::now());
    let mut why = "";

    'rec: loop {
        let mut m = sound.recv_timeout(Duration::from_millis(20)).ok();
        while let Some(x) = m {
            match x {
                Sound::Data(src, d) => {
                    if src == MIC && !mic_heard { mic_heard = d.iter().any(|&v| v.unsigned_abs() > 8) }
                    line.push(src, now(), &d);
                }
                Sound::Problem(src, p) => trouble[src] = p,
            }
            m = sound.try_recv().ok();
        }
        if let Some((at, mut v)) = line.take(now()) {
            if paused { v.iter_mut().for_each(|x| x.fill(0)) }
            if loud(&v[MIC]) || loud(&v[CALL]) { last_sound = Instant::now() }
            wav.write(v[MIC].iter().zip(&v[CALL]).flat_map(|(&a, &b)| [a, b]))?;
            let c = v.pop().unwrap();
            s.push(me, at, v.pop().unwrap());
            s.push(them, at, c);
        }
        s.poll();
        s.length = ms(line.written);

        let mut changed = false;
        while let Ok(c) = cmds.try_recv() {
            changed = true;
            let (verb, note) = c.split_once(' ').unwrap_or((&c, ""));
            match verb {
                "stop" => break 'rec,
                "pause" => paused = !paused,
                "mark" => s.t.marks.push(Mark { at: s.length, note: note.trim().into() }),
                _ => {}
            }
        }
        if Instant::now() >= next_call {
            next_call = Instant::now() + Duration::from_secs(4);
            match capture::current_call() {
                Some(n) => { title = n.into(); call_seen = true; call_gone = None }
                None if call_seen => { call_gone.get_or_insert_with(Instant::now); }
                None => {}
            }
            let quiet = last_sound.elapsed();
            if cfg.auto_stop && !paused {
                if call_gone.is_some_and(|t| t.elapsed().min(quiet) > Duration::from_secs(60)) { why = "The call ended"; break }
                if quiet > Duration::from_secs(20 * 60) { why = "Nobody spoke for 20 minutes"; break }
            }
        }
        if changed || Instant::now() >= next_status {
            next_status = Instant::now() + Duration::from_secs(1);
            let warn = trouble[MIC].clone().or(trouble[CALL].clone())
                .or_else(|| (!mic_heard && t0.elapsed() > Duration::from_secs(8)).then(|| "Your microphone is silent".into()))
                .or_else(|| s.problem.clone().map(|p| format!("Recording audio only: {p}")));
            status::write(&[
                ("state", if paused { "paused" } else { "recording" }.into()),
                ("elapsed", (s.length / 1000).to_string()), ("title", title.clone()), ("live", s.latest()),
                ("marks", s.t.marks.len().to_string()), ("words", s.t.words().to_string()),
                ("problem", warn.unwrap_or_default()), ("key", if soniox_ready(&s) { "1" } else { "0" }.into()),
                ("folder", dir.display().to_string()),
            ]);
            if changed || s.length < 1500 { status::announce() }
        }
        if Instant::now() >= next_save {
            next_save = Instant::now() + Duration::from_secs(10);
            wav.flush()?;
            s.autosave(&dir, &title)?;
        }
    }

    stop.store(true, Ordering::Relaxed);
    let saving = |s: &Session| status::write(&[("state", "saving".into()), ("elapsed", (s.length / 1000).to_string()), ("title", title.clone())]);
    saving(&s);
    status::announce();
    let mut last = Instant::now();
    let snapshot = (s.length / 1000).to_string();
    s.end(|| if last.elapsed() > Duration::from_secs(1) {
        last = Instant::now();
        status::write(&[("state", "saving".into()), ("elapsed", snapshot.clone()), ("title", title.clone())]);
    });
    s.save(&dir, &title)?;
    let mut problem = trouble[CALL].as_ref().map(|p| format!("The other people weren't recorded: {p}")).unwrap_or_default();
    if cfg.keep_audio || !s.t.missing.is_empty() || !soniox_ready(&s) {
        // Audio that was never transcribed is always kept.
        if let Err(e) = wav.finish() { problem = format!("Couldn't compress the audio, kept as WAV: {e:#}") }
    } else {
        drop(wav);
        std::fs::remove_file(dir.join("audio.wav"))?;
    }
    dir = rename(&cfg, &s, &dir, &title);
    let _ = std::fs::write(earshot_core::config::home().join("last.txt"), dir.display().to_string());
    let missing: u64 = s.t.missing.iter().map(|(a, b)| b - a).sum();
    if missing > 0 { problem = format!("{} wasn't transcribed. Run: earshot transcribe", clock(missing)) }
    if !soniox_ready(&s) { problem = "Saved the audio only. Run: earshot key".into() }
    let done = |state: &str, problem: &str| {
        status::write(&[("state", state.into()), ("title", title.clone()), ("elapsed", snapshot.clone()), ("words", s.t.words().to_string()),
            ("why", why.into()), ("problem", problem.into()), ("folder", dir.display().to_string())]);
        status::announce();
    };
    done("saved", &problem);
    if let Err(e) = copy_out(&cfg, &dir) { done("saved", &format!("Not copied: {e:#}")) }
    Ok(())
}

fn soniox_ready(s: &Session) -> bool {
    s.problem.as_deref() != Some("no speech key yet")
}
/// The folder starts as "Call" and takes the app's name once we know it.
fn rename(cfg: &Config, s: &Session, dir: &Path, title: &str) -> PathBuf {
    if title == "Call" { return dir.into() }
    let to = folder(cfg, &s.started, title);
    if std::fs::rename(dir, &to).is_ok() { to } else { dir.into() }
}
