//! Voice ID — your voiceprint: the mean of your samples' embeddings, and a
//! threshold calibrated on them (how alike YOUR samples are to it, minus a
//! margin, within sane bounds). Kept only here, readable only by you.

use serde_json::{Value, json};
use std::path::PathBuf;
use veloguard::sys;

const MODEL: &str = "campplus-voxceleb-16k";

/// Scaled to length 1.
pub fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 { for x in &mut v { *x /= n; } }
    v
}

fn alike(a: &[f32], b: &[f32]) -> f32 { if a.len() == b.len() { a.iter().zip(b).map(|(x, y)| x * y).sum() } else { 0.0 } }

/// (the voiceprint, its threshold, how alike each sample is to it)
fn calibrate(samples: &[Vec<f32>]) -> (Vec<f32>, f32, Vec<f32>) {
    let dim = samples.first().map_or(0, Vec::len);
    let print = unit((0..dim).map(|i| samples.iter().filter_map(|s| s.get(i)).sum::<f32>() / samples.len() as f32).collect());
    let sims: Vec<f32> = samples.iter().map(|s| alike(s, &print)).collect();
    let mean = sims.iter().sum::<f32>() / sims.len().max(1) as f32;
    (print, (mean - 0.3).clamp(0.42, 0.62), sims)
}

fn round(x: f32, digits: i32) -> f64 { let k = 10f64.powi(digits); (f64::from(x) * k).round() / k }

pub struct VoiceId { file: PathBuf, print: Option<Vec<f32>>, pub threshold: f32 }

impl VoiceId {
    pub fn yours() -> VoiceId {
        let data = std::env::var("XDG_DATA_HOME").ok().filter(|d| d.starts_with('/')).unwrap_or_else(|| format!("{}/.local/share", sys::home()));
        VoiceId::at(PathBuf::from(data).join("veloguard/voiceprint.json"))
    }

    pub fn at(file: PathBuf) -> VoiceId {
        let mut v = VoiceId { file, print: None, threshold: 0.5 };
        if let Some(d) = std::fs::read(&v.file).ok().and_then(|t| serde_json::from_slice::<Value>(&t).ok()).filter(|d| d["model"] == MODEL)
            && let (Some(e), Some(t)) = (d["embedding"].as_array(), d["threshold"].as_f64()) {
            v.print = Some(e.iter().filter_map(|x| x.as_f64().map(|x| x as f32)).collect());
            v.threshold = t as f32;
        }
        v
    }

    pub fn enrolled(&self) -> bool { self.print.is_some() }

    /// Yours? And how alike it is. Not enrolled: anyone's is.
    pub fn accepts(&self, voice: &[f32]) -> (bool, f32) {
        let Some(p) = &self.print else { return (true, 1.0) };
        let s = alike(voice, p);
        (s >= self.threshold, s)
    }

    pub fn save(&mut self, samples: &[Vec<f32>]) -> Result<f32, String> {
        let (print, threshold, sims) = calibrate(samples);
        let d = json!({"model": MODEL, "embedding": print.iter().map(|x| round(*x, 6)).collect::<Vec<_>>(), "threshold": threshold, "samples": samples.len(),
                       "sample_scores": sims.iter().map(|x| round(*x, 3)).collect::<Vec<_>>(), "enrolled": sys::strftime("%Y-%m-%dT%H:%M:%S%z", sys::now())});
        if let Some(d) = self.file.parent() { std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?; }
        sys::write_file(&self.file, d.to_string().as_bytes(), 0o600).map_err(|e| format!("{}: {e}", self.file.display()))?;
        (self.print, self.threshold) = (Some(print), threshold);
        Ok(threshold)
    }

    pub fn forget(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        self.print = None;
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Numbers that look random and are the same every time.
    pub fn noise(seed: u64, n: usize) -> Vec<f32> {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 40) as f32 / 8388608.0 - 1.0 }).collect()
    }

    fn near(base: &[f32], seed: u64, by: f32) -> Vec<f32> { unit(base.iter().zip(noise(seed, base.len())).map(|(a, b)| a + b * by).collect()) }

    #[test]
    fn the_threshold_stays_within_bounds() {
        let base = noise(7, 192);
        let tight: Vec<_> = (1..6).map(|i| near(&base, i, 0.05)).collect();
        let loose: Vec<_> = (1..6).map(|i| unit(noise(i, 192))).collect();
        for s in [&tight, &loose] {
            let (print, t, sims) = calibrate(s);
            assert!((0.42..=0.62).contains(&t) && sims.len() == 5 && print.len() == 192, "{t}");
        }
        assert_eq!(calibrate(&tight).1, 0.62);
    }

    #[test]
    fn a_voiceprint_is_private_recognises_you_and_is_forgotten() {
        let d = sys::TempDir::new("vg-vp-").unwrap();
        let f = d.join("deep/voiceprint.json");
        let base = noise(1, 192);
        let you: Vec<_> = (1..6).map(|i| near(&base, i, 0.2)).collect();
        let mut v = VoiceId::at(f.clone());
        assert!(!v.enrolled() && v.accepts(&you[0]).0, "not enrolled: anyone");
        v.save(&you).unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        let mut again = VoiceId::at(f.clone());
        assert!(again.enrolled() && again.accepts(&you[2]).0 && again.accepts(&near(&base, 99, 0.2)).0);
        assert!(!again.accepts(&unit(noise(42, 192))).0, "not you");
        assert!(!again.accepts(&[]).0, "nothing to tell from");
        again.forget();
        assert!(!f.exists() && !again.enrolled());
    }

    /// One written by the Python daemon of before.
    #[test]
    fn a_voiceprint_from_before_is_read() {
        let d = sys::TempDir::new("vg-vp-").unwrap();
        let f = d.join("v.json");
        std::fs::write(&f, r#"{"model": "campplus-voxceleb-16k", "embedding": [0.6, 0.8], "threshold": 0.55, "samples": 5, "enrolled": "2026-11-20T10:00:00+00:00"}"#).unwrap();
        let v = VoiceId::at(f.clone());
        assert_eq!((v.enrolled(), v.threshold, v.accepts(&[0.6, 0.8]).0), (true, 0.55, true));
        std::fs::write(&f, r#"{"model": "another", "embedding": [0.6, 0.8], "threshold": 0.55}"#).unwrap();
        assert!(!VoiceId::at(f).enrolled());
    }
}
