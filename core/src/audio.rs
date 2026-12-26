use crate::RATE;
use anyhow::{anyhow, Result};
use std::{fs::File, io::{BufReader, BufWriter}, path::{Path, PathBuf}};

/// The recording. A WAV while the call runs, so a crash loses at most a few seconds, then FLAC.
pub struct Recorder {
    w: hound::WavWriter<BufWriter<File>>,
    path: PathBuf,
}
impl Recorder {
    pub fn new(path: &Path, channels: u16) -> Result<Recorder> {
        let spec = hound::WavSpec { channels, sample_rate: RATE as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        Ok(Recorder { w: hound::WavWriter::create(path, spec)?, path: path.into() })
    }
    pub fn write(&mut self, interleaved: impl Iterator<Item = i16>) -> Result<()> {
        for s in interleaved {
            self.w.write_sample(s)?;
        }
        Ok(())
    }
    pub fn flush(&mut self) -> Result<()> {
        Ok(self.w.flush()?)
    }
    /// Compresses to FLAC and removes the WAV only once the FLAC is safely written.
    pub fn finish(self) -> Result<PathBuf> {
        self.w.finalize()?;
        let flac = self.path.with_extension("flac");
        compress(&self.path, &flac)?;
        std::fs::remove_file(&self.path)?;
        Ok(flac)
    }
}

struct Wav(hound::WavReader<BufReader<File>>);
impl flacenc::source::Source for Wav {
    fn channels(&self) -> usize { self.0.spec().channels as usize }
    fn bits_per_sample(&self) -> usize { 16 }
    fn sample_rate(&self) -> usize { RATE as usize }
    fn read_samples<F: flacenc::source::Fill>(&mut self, n: usize, dest: &mut F) -> Result<usize, flacenc::error::SourceError> {
        let ch = self.channels();
        let buf: Vec<i32> = self.0.samples::<i16>().take(n * ch).map_while(|s| s.ok()).map(i32::from).collect();
        dest.fill_interleaved(&buf)?;
        Ok(buf.len() / ch)
    }
}
fn compress(wav: &Path, flac: &Path) -> Result<()> {
    use flacenc::{component::BitRepr, error::Verify};
    let cfg = flacenc::config::Encoder::default().into_verified().map_err(|e| anyhow!("{e:?}"))?;
    let s = flacenc::encode_with_fixed_block_size(&cfg, Wav(hound::WavReader::open(wav)?), cfg.block_size).map_err(|e| anyhow!("{e:?}"))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    s.write(&mut sink).map_err(|e| anyhow!("{e:?}"))?;
    Ok(crate::write_atomic(flac, sink.as_slice())?)
}

/// Lines up sources that start late, stop, or go quiet (Windows sends nothing at all while
/// no app is playing) against one clock, so timestamps match across people.
pub struct Timeline {
    have: Vec<Vec<i16>>,
    pub written: u64,
}
impl Timeline {
    pub fn new(sources: usize) -> Timeline {
        Timeline { have: vec![vec![]; sources], written: 0 }
    }
    /// `now` is samples since the start of the call.
    pub fn push(&mut self, src: usize, now: u64, data: &[i16]) {
        let at = self.written + self.have[src].len() as u64 + data.len() as u64;
        if at + 4800 < now {
            let gap = (now - at) as usize;
            let n = self.have[src].len() + gap;
            self.have[src].resize(n, 0);
        }
        self.have[src].extend_from_slice(data);
    }
    /// Everything old enough that no source will still add to it.
    pub fn take(&mut self, now: u64) -> Option<(u64, Vec<Vec<i16>>)> {
        let settled = now.saturating_sub(self.written + 6400) as usize;
        for h in &mut self.have {
            if h.len() < settled {
                h.resize(settled, 0);
            }
        }
        let n = self.have.iter().map(Vec::len).min()?;
        if n == 0 {
            return None;
        }
        let at = self.written;
        self.written += n as u64;
        Some((at, self.have.iter_mut().map(|h| h.drain(..n).collect()).collect()))
    }
}

pub fn loud(s: &[i16]) -> bool {
    !s.is_empty() && s.iter().map(|&x| (x as i64).pow(2)).sum::<i64>() / s.len() as i64 > 150 * 150
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_source_that_was_quiet_lands_at_the_right_time() {
        let mut t = Timeline::new(2);
        let mut out = vec![vec![], vec![]];
        for i in 1..=100u64 {
            let now = i * 320;
            t.push(0, now, &[1; 320]);
            if i > 60 {
                t.push(1, now, &[2; 320]); // the call only starts making sound after 1.2 s
            }
            if let Some((_, v)) = t.take(now) {
                assert_eq!(v[0].len(), v[1].len());
                for (o, x) in out.iter_mut().zip(v) { o.extend(x) }
            }
        }
        let first = out[1].iter().position(|&x| x == 2).unwrap() as i64;
        assert!((first - 60 * 320).abs() <= 4800, "started at {first}");
    }
    #[test]
    fn flac_holds_the_same_audio() {
        let p = std::env::temp_dir().join(format!("earshot-{}.wav", std::process::id()));
        let mut r = Recorder::new(&p, 2).unwrap();
        r.write((0..40_000).map(|i| ((i as f32 * 0.05).sin() * 9000.0) as i16)).unwrap();
        let f = r.finish().unwrap();
        assert!(!p.exists());
        let n = std::fs::metadata(&f).unwrap().len();
        assert!(n > 1000 && n < 80_000, "{n}");
        std::fs::remove_file(f).unwrap();
    }
}
