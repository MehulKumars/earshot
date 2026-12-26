//! Shared by the desktop recorder and the Discord bot: settings, dictionary, live
//! transcription, building the transcript, and saving a call.
pub mod audio;
pub mod config;
pub mod dict;
pub mod local;
pub mod models;
pub mod refill;
pub mod session;
pub mod stt;
pub mod transcript;

/// Everything runs at 16 kHz mono, which is what speech models use.
pub const RATE: u64 = 16_000;
pub fn ms(samples: u64) -> u64 {
    samples * 1000 / RATE
}
pub fn samples(ms: u64) -> u64 {
    ms * RATE / 1000
}
/// "4:07" or "1:02:09"
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
/// Write through a temporary file, so a crash never leaves half a file behind.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}
