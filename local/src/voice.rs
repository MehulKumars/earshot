//! A voiceprint per piece of speech, to tell people apart. Runs on the processor.
use anyhow::Result;
use realfft::{num_complex::Complex, RealFftPlanner, RealToComplex};
use std::sync::Arc;
use tract_onnx::prelude::*;

const BINS: usize = 80;
const FRAMES: usize = 200; // two seconds
const WIN: usize = 400;
const HOP: usize = 160;
const FFT: usize = 512;

/// The same features Kaldi computes, which is what the voice model was trained on.
pub struct Fbank {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    mel: Vec<(usize, Vec<f32>)>,
}
impl Fbank {
    pub fn new() -> Fbank {
        let mel = |f: f32| 1127.0 * (1.0 + f / 700.0).ln();
        let (lo, hi) = (mel(20.0), mel(8000.0));
        let step = (hi - lo) / (BINS + 1) as f32;
        let bank = (0..BINS).map(|b| {
            let (l, c, r) = (lo + b as f32 * step, lo + (b + 1) as f32 * step, lo + (b + 2) as f32 * step);
            let w: Vec<(usize, f32)> = (0..FFT / 2).filter_map(|i| {
                let m = mel(i as f32 * 16000.0 / FFT as f32);
                (m > l && m < r).then(|| (i, if m <= c { (m - l) / (c - l) } else { (r - m) / (r - c) }))
            }).collect();
            (w.first().map_or(0, |x| x.0), w.into_iter().map(|x| x.1).collect())
        }).collect();
        let window = (0..WIN).map(|i| 0.54 - 0.46 * (2.0 * std::f32::consts::PI * i as f32 / (WIN - 1) as f32).cos()).collect();
        Fbank { fft: RealFftPlanner::new().plan_fft_forward(FFT), window, mel: bank }
    }
    pub fn compute(&self, s: &[i16]) -> Vec<[f32; BINS]> {
        let mut spec = vec![Complex::default(); FFT / 2 + 1];
        (0..(s.len() + HOP).saturating_sub(WIN) / HOP).map(|n| {
            let mut x: Vec<f32> = s[n * HOP..n * HOP + WIN].iter().map(|&v| v as f32).collect();
            let mean = x.iter().sum::<f32>() / WIN as f32;
            x.iter_mut().for_each(|v| *v -= mean);
            for i in (1..WIN).rev() { x[i] -= 0.97 * x[i - 1] }
            x[0] -= 0.97 * x[0];
            x.iter_mut().zip(&self.window).for_each(|(v, w)| *v *= w);
            x.resize(FFT, 0.0);
            self.fft.process(&mut x, &mut spec).expect("sizes are fixed");
            let mut out = [0.0; BINS];
            for (o, (at, w)) in out.iter_mut().zip(&self.mel) {
                let e: f32 = w.iter().zip(&spec[*at..]).map(|(w, c)| w * c.norm_sqr()).sum();
                *o = e.max(f32::EPSILON).ln();
            }
            out
        }).collect()
    }
}

pub struct Voice {
    fbank: Fbank,
    model: Arc<TypedRunnableModel>,
}
impl Voice {
    pub fn load(path: &str) -> Result<Voice> {
        let model = tract_onnx::onnx().model_for_path(path)?
            .with_input_fact(0, f32::fact([1, FRAMES, BINS]).into())?
            .into_optimized()?.into_runnable()?;
        Ok(Voice { fbank: Fbank::new(), model })
    }
    /// None when there's too little speech to judge by.
    pub fn print(&self, s: &[i16]) -> Result<Option<Vec<f32>>> {
        let mut f = self.fbank.compute(s);
        if f.len() < 40 { return Ok(None) }
        for b in 0..BINS {
            let mean = f.iter().map(|r| r[b]).sum::<f32>() / f.len() as f32;
            f.iter_mut().for_each(|r| r[b] -= mean);
        }
        let mut sum = vec![0.0f32; 0];
        // Up to three windows spread over the piece. Short pieces repeat to fill one.
        let last = f.len().saturating_sub(FRAMES);
        let starts: Vec<usize> = if last == 0 { vec![0] } else if last < FRAMES { vec![0, last] } else { vec![0, last / 2, last] };
        for at in starts {
            let x = tract_ndarray::Array3::from_shape_fn((1, FRAMES, BINS), |(_, t, b)| f[(at + t) % f.len()][b]);
            let out = self.model.run(tvec!(x.into_tensor().into()))?;
            let v: Vec<f32> = out[0].to_plain_array_view::<f32>()?.iter().copied().collect();
            let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
            sum.resize(v.len(), 0.0);
            sum.iter_mut().zip(&v).for_each(|(a, b)| *a += b / n);
        }
        let n = sum.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
        Ok(Some(sum.into_iter().map(|x| x / n).collect()))
    }
}
