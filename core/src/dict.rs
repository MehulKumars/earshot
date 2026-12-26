//! Your words. Terms are sent along as hints, and known mishearings are fixed in the
//! readable transcript. The original always stays in transcript.json.
use crate::transcript::Word;

pub const DEFAULT: &str = "\
# Names, tools and jargon Earshot should know. One per line.
# After a colon, list ways it gets misheard. Those are fixed for you, and every fix is listed
# at the end of the transcript.
#
# Hyprland: hyper land, hyperland
# Supabase: super base
";

#[derive(Default, Clone)]
pub struct Dict {
    pub terms: Vec<String>,
    /// (what was heard, normalised and split into words; the right term). Longest first.
    heard: Vec<(Vec<String>, String)>,
}

pub struct Piece {
    pub text: String,
    /// Set when the dictionary changed it.
    pub heard: Option<String>,
    pub unsure: bool,
}

fn is_core(c: char) -> bool {
    // Hindi vowel signs aren't "alphanumeric", so treat the whole Devanagari block as letters
    // apart from its full stops.
    c.is_alphanumeric() || (('\u{900}'..='\u{97F}').contains(&c) && c != '।' && c != '॥')
}
/// The word without the punctuation around it, as (before, core, after).
fn split(w: &str) -> (&str, &str, &str) {
    let Some(a) = w.find(is_core) else { return (w, "", "") };
    let b = w.char_indices().rev().find(|(_, c)| is_core(*c)).map(|(i, c)| i + c.len_utf8()).unwrap();
    (&w[..a], &w[a..b], &w[b..])
}
pub fn norm(w: &str) -> String {
    split(w).1.to_lowercase()
}

impl Dict {
    pub fn parse(text: &str) -> Dict {
        let mut d = Dict::default();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (term, heard) = line.split_once(':').unwrap_or((line, ""));
            let term = term.trim().to_string();
            if term.is_empty() {
                continue;
            }
            for h in heard.split(',') {
                let ws: Vec<String> = h.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect();
                if !ws.is_empty() {
                    d.heard.push((ws, term.clone()));
                }
            }
            d.terms.push(term);
        }
        d.heard.sort_by_key(|(w, _)| std::cmp::Reverse(w.len()));
        d
    }
    pub fn load() -> Dict {
        Dict::parse(&std::fs::read_to_string(crate::config::dictionary_file()).unwrap_or_default())
    }
    /// Soniox accepts about 10,000 characters of context.
    pub fn hints(&self) -> Vec<&str> {
        let mut n = 0;
        self.terms.iter().map(String::as_str).take_while(|t| { n += t.len() + 4; n < 9_000 }).collect()
    }
    pub fn apply(&self, words: &[Word]) -> Vec<Piece> {
        let n: Vec<String> = words.iter().map(|w| norm(&w.w)).collect();
        let (mut out, mut i) = (Vec::new(), 0);
        while i < words.len() {
            if let Some((h, term)) = self.heard.iter().find(|(h, _)| n[i..].starts_with(h)) {
                let last = i + h.len() - 1;
                let raw: Vec<&str> = words[i..=last].iter().map(|w| w.w.as_str()).collect();
                let raw = raw.join(" ");
                let text = format!("{}{}{}", split(&words[i].w).0, term, split(&words[last].w).2);
                out.push(Piece { heard: (text != raw).then(|| split(&raw).1.to_string()), text, unsure: false });
                i = last + 1;
            } else {
                let w = &words[i];
                // A known term is right even when the engine wasn't sure.
                let known = self.terms.iter().any(|t| t.to_lowercase() == n[i]);
                out.push(Piece { text: w.w.clone(), heard: None, unsure: w.c < 0.6 && !known && n[i].chars().count() > 1 });
                i += 1;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(s: &str) -> Vec<Word> {
        s.split(' ').map(|x| Word { w: x.trim_end_matches('?').into(), c: if x.ends_with('?') { 0.3 } else { 0.9 }, s: 0, e: 0 }).collect()
    }
    fn show(d: &Dict, s: &str) -> String {
        d.apply(&w(s)).iter().map(|p| if p.unsure { format!("<{}>", p.text) } else { p.text.clone() }).collect::<Vec<_>>().join(" ")
    }
    #[test]
    fn fixes_known_mishearings_and_keeps_punctuation() {
        let d = Dict::parse("Hyprland: hyper land, hyper\nकुबेर: कुबे र\n# no\nWaybar");
        assert_eq!(show(&d, "मैं Hyper land, पर हूँ"), "मैं Hyprland, पर हूँ");
        assert_eq!(show(&d, "कुबे र। theek"), "कुबेर। theek");
        assert_eq!(d.apply(&w("(hyper land)"))[0].heard.as_deref(), Some("hyper land"));
    }
    #[test]
    fn never_changes_an_unknown_word_only_marks_it() {
        let d = Dict::parse("Waybar");
        assert_eq!(show(&d, "waybar? zorblax? hai"), "waybar <zorblax> hai");
    }
}
