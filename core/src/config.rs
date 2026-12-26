use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::PathBuf;

const DEFAULT: &str = r#"# Earshot settings. Used from the next recording on.

# What turns speech into text:
#   "local"  = free, on this computer. Nothing leaves it. Set up with: earshot setup
#   "soniox" = paid and instant. Set up with: earshot key
#   "auto"   = local once it's set up, otherwise Soniox if there's a key
engine = "auto"

# Free engine only. "after" transcribes when you stop, so games keep the graphics card.
# "live" transcribes during the call.
local_when = "after"

# Free engine only. "roman" writes everything in English letters: "city ke kinaare".
# "hinglish" writes in Devanagari, often English words too. Change it with: earshot setup hinglish
local_model = "roman"

# Languages spoken on your calls, for Soniox. Mixing them in one sentence is fine.
languages = ["en", "hi"]

# Your name in transcripts.
my_name = "Me"

# Where calls are saved. Empty = Documents/Calls
calls_folder = ""

# Keep the audio next to the transcript (about 60 MB an hour).
keep_audio = true

# Copy finished calls to a second folder, such as Google Drive for desktop:
# copy_to = 'G:\My Drive\Calls'
copy_to = ""

# Or upload them with rclone, such as "gdrive:Calls". rclone must be set up already.
rclone_to = ""

# Stop by itself a minute after Discord, Zoom or the browser lets go of the microphone.
auto_stop = true

# Where Soniox processes your audio: "us", "eu", "jp" or "in".
# The key must come from a Soniox project in that region.
region = "us"
"#;

#[derive(Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub engine: String,
    pub local_when: String,
    pub local_model: String,
    pub languages: Vec<String>,
    pub my_name: String,
    pub calls_folder: String,
    pub keep_audio: bool,
    pub copy_to: String,
    pub rclone_to: String,
    pub auto_stop: bool,
    pub region: String,
}

impl Default for Config {
    fn default() -> Self {
        toml::from_str::<Raw>(DEFAULT).unwrap().into()
    }
}

// The same fields without defaults, so DEFAULT above is the only place values live.
#[derive(Deserialize)]
struct Raw {
    engine: String,
    local_when: String,
    local_model: String,
    languages: Vec<String>,
    my_name: String,
    calls_folder: String,
    keep_audio: bool,
    copy_to: String,
    rclone_to: String,
    auto_stop: bool,
    region: String,
}
impl From<Raw> for Config {
    fn from(r: Raw) -> Self {
        Config {
            engine: r.engine,
            local_when: r.local_when,
            local_model: r.local_model,
            languages: r.languages,
            my_name: r.my_name,
            calls_folder: r.calls_folder,
            keep_audio: r.keep_audio,
            copy_to: r.copy_to,
            rclone_to: r.rclone_to,
            auto_stop: r.auto_stop,
            region: r.region,
        }
    }
}

/// Settings, dictionary and status: %LOCALAPPDATA%\Earshot or ~/.config/earshot
pub fn home() -> PathBuf {
    if let Some(p) = std::env::var_os("EARSHOT_HOME") {
        return p.into();
    }
    if cfg!(windows) {
        dirs::data_local_dir().unwrap_or_default().join("Earshot")
    } else {
        dirs::config_dir().unwrap_or_default().join("earshot")
    }
}
pub fn settings_file() -> PathBuf {
    home().join("settings.toml")
}
pub fn dictionary_file() -> PathBuf {
    home().join("dictionary.txt")
}

impl Config {
    /// Reads the settings, writing commented defaults the first time.
    pub fn load() -> Result<Config> {
        let dir = home();
        std::fs::create_dir_all(&dir).with_context(|| format!("can't create {}", dir.display()))?;
        let f = settings_file();
        if !f.exists() {
            std::fs::write(&f, DEFAULT)?;
        }
        let d = dictionary_file();
        if !d.exists() {
            std::fs::write(&d, crate::dict::DEFAULT)?;
        }
        let text = std::fs::read_to_string(&f)?;
        toml::from_str(text.trim_start_matches('\u{feff}')).with_context(|| format!("{} has a mistake in it", f.display()))
    }
    /// Changes one setting in the file and leaves the rest, comments included, as it was.
    pub fn set(key: &str, value: &str) -> Result<()> {
        Config::load()?;
        let f = settings_file();
        let text = std::fs::read_to_string(&f)?;
        let line = format!("{key} = \"{value}\"");
        let mut found = false;
        let mut out: Vec<String> = text.lines().map(|l| {
            if l.split_once('=').is_some_and(|(k, _)| k.trim() == key) { found = true; line.clone() } else { l.into() }
        }).collect();
        if !found { out.push(line) }
        crate::write_atomic(&f, (out.join("\n") + "\n").as_bytes())?;
        Ok(())
    }
    pub fn calls_dir(&self) -> PathBuf {
        if self.calls_folder.trim().is_empty() {
            dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default().join("Calls")
        } else {
            let p = self.calls_folder.trim();
            if cfg!(windows) { p.replace('/', "\\").into() } else { p.into() }
        }
    }
}

/// The key lives in Windows Credential Manager or the Linux secret service, never in a file.
fn entry(name: &str) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new("earshot", name)?)
}
pub fn save_secret(name: &str, value: &str) -> Result<()> {
    entry(name)?.set_password(value.trim()).context("your system's password store refused the key")
}
/// The environment variable wins, for servers without a password store.
pub fn secret(name: &str, env: &str) -> Option<String> {
    if let Ok(v) = std::env::var(env) {
        if !v.trim().is_empty() {
            return Some(v.trim().to_string());
        }
    }
    entry(name).ok()?.get_password().ok().filter(|s| !s.is_empty())
}
pub fn soniox_key() -> Option<String> {
    secret("soniox", "SONIOX_API_KEY")
}
