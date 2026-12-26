use crate::{clock, dict::{norm, Dict}};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Serialize)]
pub struct Word {
    pub w: String,
    /// How sure the engine was, 0 to 1.
    pub c: f32,
    #[serde(skip)]
    pub s: u64,
    #[serde(skip)]
    pub e: u64,
}

/// A finished piece of text from the speech engine. Often less than a word.
#[derive(Clone, Debug)]
pub struct Token {
    pub text: String,
    pub conf: f32,
    pub start: u64,
    pub end: u64,
    pub speaker: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Seg {
    pub track: usize,
    pub speaker: String,
    pub start: u64,
    pub end: u64,
    pub words: Vec<Word>,
}

#[derive(Clone, Serialize)]
pub struct Mark {
    pub at: u64,
    pub note: String,
}

#[derive(Default)]
pub struct Transcript {
    pub segs: Vec<Seg>,
    pub marks: Vec<Mark>,
    open: HashMap<usize, usize>,
    voices: HashMap<(usize, u32, String), String>,
    pub missing: Vec<(u64, u64)>,
}

impl Transcript {
    pub fn clear_words(&mut self) {
        self.segs.clear();
        self.open.clear();
        self.voices.clear();
    }
    /// `name` is who the track belongs to, or None when it holds several people.
    pub fn add(&mut self, track: usize, session: u32, name: Option<&str>, t: Token) {
        if t.text.starts_with('<') && t.text.ends_with('>') {
            return; // <end> and friends
        }
        let speaker = match name {
            Some(n) => n.to_string(),
            None => {
                let next = self.voices.len() + 1;
                let k = (track, session, t.speaker.clone().unwrap_or_default());
                self.voices.entry(k).or_insert_with(|| format!("Speaker {next}")).clone()
            }
        };
        let new_word = t.text.starts_with(char::is_whitespace);
        let text = t.text.trim();
        let cur = self.open.get(&track).copied().filter(|&i| {
            let s = &self.segs[i];
            let full = s.words.len() >= 40 && s.words.last().is_some_and(|w| w.w.ends_with(['.', '?', '!', '।']));
            s.speaker == speaker && (!new_word || (t.start.saturating_sub(s.end) < 1500 && !full))
        });
        if text.is_empty() {
            return;
        }
        let i = cur.unwrap_or_else(|| {
            self.segs.push(Seg { track, speaker, start: t.start, end: t.end, words: vec![] });
            self.open.insert(track, self.segs.len() - 1);
            self.segs.len() - 1
        });
        let s = &mut self.segs[i];
        s.end = s.end.max(t.end);
        let conf = if norm(text).is_empty() { 1.0 } else { t.conf };
        for (n, part) in text.split_whitespace().enumerate() {
            match s.words.last_mut() {
                Some(w) if n == 0 && !new_word => {
                    w.w.push_str(part);
                    w.c = w.c.min(conf);
                    w.e = t.end;
                }
                _ => s.words.push(Word { w: part.into(), c: conf, s: t.start, e: t.end }),
            }
        }
    }

    /// Without headphones the microphone also hears the call. Lines on `mic` that repeat what
    /// `call` said at the same moment are set apart, so nobody seems to say everything twice.
    fn split_echo(&self, mic_call: Option<(usize, usize)>) -> (Vec<&Seg>, Vec<&Seg>) {
        let Some((mic, call)) = mic_call else { return (self.segs.iter().collect(), vec![]) };
        self.segs.iter().partition(|s| {
            if s.track != mic || s.words.len() < 4 {
                return true;
            }
            let near: HashSet<String> = self.segs.iter()
                .filter(|o| o.track == call && o.start < s.end + 1500 && s.start < o.end + 1500)
                .flat_map(|o| &o.words)
                .filter(|w| w.s < s.end + 1500 && s.start < w.e + 1500)
                .map(|w| norm(&w.w)).collect();
            let same = s.words.iter().filter(|w| near.contains(&norm(&w.w))).count();
            same * 5 < s.words.len() * 4
        })
    }

    /// In time order, joining what one person said in a row.
    fn turns(segs: &[&Seg]) -> Vec<Seg> {
        let mut v = segs.to_vec();
        v.sort_by_key(|s| s.start);
        let mut out: Vec<Seg> = vec![];
        for s in v {
            match out.last_mut() {
                Some(l) if l.speaker == s.speaker && s.start < l.end + 15_000 && l.words.len() < 60 => {
                    l.end = l.end.max(s.end);
                    l.words.extend(s.words.iter().cloned());
                }
                _ => out.push(s.clone()),
            }
        }
        out
    }

    pub fn words(&self) -> usize {
        self.segs.iter().map(|s| s.words.len()).sum()
    }

    pub fn markdown(&self, title: &str, when: &str, dict: &Dict, echo: Option<(usize, usize)>) -> String {
        let (keep, _) = self.split_echo(echo);
        let turns = Self::turns(&keep);
        let (mut body, mut fixes, mut unsure) = (String::new(), vec![], 0);
        for t in &turns {
            let line: Vec<String> = dict.apply(&t.words).into_iter().map(|p| {
                if let Some(h) = p.heard {
                    fixes.push(format!("- {} heard \"{h}\", written as {}", clock(t.start), p.text));
                }
                if p.unsure { unsure += 1; format!("[unsure: {}]", p.text) } else { p.text }
            }).collect();
            body += &format!("[{}] {}: {}\n", clock(t.start), t.speaker, line.join(" "));
        }
        let mut o = format!("# {title} ({when})\n\n");
        if unsure > 0 {
            o += "\"[unsure: ...]\" marks words that may have been misheard. Don't treat them as fact.\n";
        }
        if !dict.terms.is_empty() {
            o += &format!("Terms used: {}\n", dict.hints().join(", "));
        }
        if !self.marks.is_empty() {
            o += "\n## Marked moments\n\n";
            for m in &self.marks {
                o += &format!("- {}{}{}\n", clock(m.at), if m.note.is_empty() { "" } else { " " }, m.note);
            }
        }
        for (a, b) in &self.missing {
            o += &format!("\nNot transcribed: {} to {}. The audio is saved.\n", clock(*a), clock(*b));
        }
        o += &format!("\n## Transcript\n\n{}", if body.is_empty() { "Nothing was transcribed.\n" } else { &body });
        if !fixes.is_empty() {
            o += &format!("\n## Fixed from your dictionary\n\n{}\n", fixes.join("\n"));
        }
        o
    }

    /// Exactly what was heard, with the engine's confidence in each word.
    pub fn json(&self, title: &str, started: &str, length_ms: u64, echo: Option<(usize, usize)>) -> serde_json::Value {
        let (keep, echoes) = self.split_echo(echo);
        let turn = |s: &Seg| serde_json::json!({"speaker": s.speaker, "start": s.start as f64 / 1000.0, "end": s.end as f64 / 1000.0, "words": s.words});
        serde_json::json!({
            "title": title, "started": started, "length": length_ms / 1000,
            "turns": Self::turns(&keep).iter().map(turn).collect::<Vec<_>>(),
            "echoes": echoes.into_iter().map(turn).collect::<Vec<_>>(),
            "marks": self.marks, "missing": self.missing,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn say(t: &mut Transcript, track: usize, name: Option<&str>, sp: &str, at: u64, text: &str) {
        for (i, w) in text.split(' ').enumerate() {
            let s = at + i as u64 * 300;
            t.add(track, 0, name, Token { text: format!(" {w}"), conf: 0.9, start: s, end: s + 250, speaker: Some(sp.into()) });
        }
    }
    #[test]
    fn joins_pieces_into_words_and_keeps_the_lowest_confidence() {
        let mut t = Transcript::default();
        for (x, c) in [(" Hypr", 0.9), ("land", 0.4), (".", 0.1), ("<end>", 1.0), (" ठीक", 0.9)] {
            t.add(0, 0, Some("Me"), Token { text: x.into(), conf: c, start: 0, end: 100, speaker: None });
        }
        let w = &t.segs[0].words;
        assert_eq!((w[0].w.as_str(), w[0].c, w[1].w.as_str()), ("Hyprland.", 0.4, "ठीक"));
    }
    #[test]
    fn echo_is_set_apart_but_real_replies_stay() {
        let mut t = Transcript::default();
        say(&mut t, 1, None, "1", 0, "kal ka build ready hai kya");
        say(&mut t, 0, Some("Me"), "", 200, "kal ka build ready hai kya");
        say(&mut t, 0, Some("Me"), "", 4000, "haan build ready hai bas review chahiye");
        let md = t.markdown("Call", "today", &Dict::default(), Some((0, 1)));
        assert_eq!(md.matches("Me:").count(), 1, "{md}");
        assert!(md.contains("Me: haan build"));
        assert_eq!(t.json("", "", 0, Some((0, 1)))["echoes"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn people_talking_over_each_other_stay_in_time_order() {
        let mut t = Transcript::default();
        say(&mut t, 0, Some("Neha"), "", 0, "one two");
        say(&mut t, 1, Some("Kabir"), "", 5000, "three");
        say(&mut t, 0, Some("Neha"), "", 3000, "four");
        let md = t.markdown("Call", "", &Dict::default(), None);
        assert!(md.contains("[0:00] Neha: one two four\n[0:05] Kabir: three"), "{md}");
    }
}
