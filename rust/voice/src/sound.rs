//! The microphone, WAV files, and the few sums done on sound: 16 kHz, mono,
//! -1…1, a tenth of a second at a time.

use crate::sherpa::SR;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use veloguard::sys;

pub const CHUNK: usize = SR / 10;
pub const STEP: f64 = CHUNK as f64 / SR as f64;

/// PipeWire/PulseAudio (parecord), else ALSA (arecord) — or WAV files (tests),
/// in real time unless `fast`.
pub enum Mic { Recorder(Child), Files { chunks: std::vec::IntoIter<Vec<f32>>, fast: bool } }

impl Mic {
    pub fn open() -> Result<Mic, String> {
        let rate = SR.to_string();
        let ways: [&[&str]; 2] = [
            &["parecord", "--raw", "--format=s16le", &format!("--rate={rate}"), "--channels=1", "--latency-msec=100", "--client-name=VeloGuard voice"],
            &["arecord", "-q", "-t", "raw", "-f", "S16_LE", "-r", &rate, "-c", "1"],
        ];
        let argv = ways.into_iter().find(|w| sys::which(w[0]).is_some()).ok_or("no microphone recorder (parecord or arecord)")?;
        Command::new(argv[0]).args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
            .map(Mic::Recorder).map_err(|e| format!("{}: {e}", argv[0]))
    }

    pub fn files(files: &[String], fast: bool) -> Result<Mic, String> {
        let mut all = vec![];
        for f in files {
            for c in heard(f)?.chunks(CHUNK) {
                let mut c = c.to_vec();
                c.resize(CHUNK, 0.0);
                all.push(c);
            }
        }
        Ok(Mic::Files { chunks: all.into_iter(), fast })
    }

    /// None: the recorder ended (or the files did).
    pub fn chunk(&mut self) -> Option<Vec<f32>> {
        match self {
            Mic::Recorder(p) => {
                let mut b = [0u8; CHUNK * 2];
                p.stdout.as_mut()?.read_exact(&mut b).ok()?;
                Some(b.chunks_exact(2).map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0).collect())
            }
            Mic::Files { chunks, fast } => {
                let c = chunks.next()?;
                if !*fast { std::thread::sleep(Duration::from_secs_f64(STEP)); }
                Some(c)
            }
        }
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        if let Mic::Recorder(p) = self { let _ = p.kill(); let _ = p.wait(); }
    }
}

/// A recording to listen to: it has to be 16 kHz.
pub fn heard(file: &str) -> Result<Vec<f32>, String> {
    let (a, rate) = read_wav(Path::new(file)).map_err(|e| format!("{file}: {e}"))?;
    if rate as usize != SR { return Err(format!("{file}: {rate} Hz, need {SR}")); }
    Ok(a)
}

/// To SR: a windowed sinc, cut off below the lower of the two rates' half.
pub fn resample(a: &[f32], rate: u32) -> Vec<f32> {
    use std::f64::consts::PI;
    if rate as usize == SR || rate == 0 { return a.to_vec(); }
    let step = f64::from(rate) / SR as f64;
    let cut = (1.0 / step).min(1.0);
    let reach = 16.0 / cut;
    (0..(a.len() as f64 / step) as usize).map(|i| {
        let at = i as f64 * step;
        let (from, to) = ((at - reach).ceil().max(0.0) as usize, ((at + reach) as usize + 1).min(a.len()));
        let (mut sum, mut all) = (0.0, 0.0);
        for (j, &x) in a.iter().enumerate().take(to).skip(from) {
            let d = j as f64 - at;
            let w = if d == 0.0 { 1.0 } else { (PI * cut * d).sin() / (PI * cut * d) } * (0.5 + 0.5 * (PI * d / reach).cos());
            (sum, all) = (sum + w * f64::from(x), all + w);
        }
        if all == 0.0 { 0.0 } else { (sum / all) as f32 }
    }).collect()
}

/// (samples, rate); more channels become one.
pub fn read_wav(p: &Path) -> Result<(Vec<f32>, u32), String> {
    let data = std::fs::read(p).map_err(|e| e.to_string())?;
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WAVE" { return Err("not a WAV file".into()); }
    let u16_at = |b: &[u8], i: usize| b.get(i..i + 2).map(|x| u16::from_le_bytes([x[0], x[1]])).unwrap_or(0);
    let (mut at, mut fmt) = (12, None);
    while let Some(head) = data.get(at..at + 8) {
        let n = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let body = &data[at + 8..data.len().min(at + 8 + n)];
        if &head[..4] == b"fmt " && body.len() >= 16 {
            let kind = if u16_at(body, 0) == 0xfffe { u16_at(body, 24) } else { u16_at(body, 0) };
            fmt = Some((kind, u16_at(body, 2).max(1) as usize, u32::from_le_bytes([body[4], body[5], body[6], body[7]]), u16_at(body, 14)));
        } else if &head[..4] == b"data" {
            let (kind, channels, rate, bits) = fmt.ok_or("no format before the sound")?;
            let one = |b: &[u8]| -> f32 { match (kind, bits) {
                (1, 8) => (f32::from(b[0]) - 128.0) / 128.0,
                (1, 16) => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
                (1, 24) => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.0,
                (1, 32) => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2147483648.0,
                _ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            } };
            if !matches!((kind, bits), (1, 8 | 16 | 24 | 32) | (3, 32)) { return Err(format!("a kind of WAV this doesn't read (format {kind}, {bits} bits)")); }
            let size = bits as usize / 8;
            let samples = body.chunks_exact(size * channels).map(|f| f.chunks_exact(size).map(one).sum::<f32>() / channels as f32).collect();
            return Ok((samples, rate));
        }
        at += 8 + n + (n & 1);
    }
    Err("no sound in it".into())
}

pub fn write_wav(p: &Path, audio: &[f32], rate: u32) -> std::io::Result<()> {
    let n = (audio.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + audio.len() * 2);
    b.extend(b"RIFF"); b.extend((36 + n).to_le_bytes()); b.extend(b"WAVEfmt "); b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(rate.to_le_bytes()); b.extend((rate * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes()); b.extend(16u16.to_le_bytes()); b.extend(b"data"); b.extend(n.to_le_bytes());
    for s in audio { b.extend(((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()); }
    std::fs::write(p, b)
}

pub fn loudness(a: &[f32]) -> f32 { if a.is_empty() { 0.0 } else { (a.iter().map(|x| x * x).sum::<f32>() / a.len() as f32).sqrt() } }

/// The voiced stretch of a recording (energy over the noise floor) — what the
/// speaker model should hear, without the silence around it.
pub fn speech_part(a: &[f32]) -> &[f32] {
    const FRAME: usize = 320;
    let rms: Vec<f32> = a.chunks_exact(FRAME).map(loudness).collect();
    if rms.len() < 3 { return a; }
    let mut sorted = rms.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[(sorted.len() - 1) / 5];
    let loud = |x: &f32| *x > (floor * 4.0).max(0.01);
    let (Some(from), Some(to)) = (rms.iter().position(loud), rms.iter().rposition(loud)) else { return a };
    &a[from.saturating_sub(2) * FRAME..(to + 3).min(rms.len()) * FRAME]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_files_there_and_back() {
        let d = sys::TempDir::new("vg-wav-").unwrap();
        let f = d.join("a.wav");
        let a: Vec<f32> = (0..CHUNK + 7).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
        write_wav(&f, &a, SR as u32).unwrap();
        let (b, rate) = read_wav(&f).unwrap();
        assert_eq!((b.len(), rate), (a.len(), SR as u32));
        assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-4));
        let name = f.to_string_lossy().into_owned();
        let mut m = Mic::files(std::slice::from_ref(&name), true).unwrap();
        assert_eq!((m.chunk().map(|c| c.len()), m.chunk().map(|c| (c.len(), c[7])), m.chunk()), (Some(CHUNK), Some((CHUNK, 0.0)), None)); // the last one filled up
        write_wav(&f, &a, 8000).unwrap();
        assert!(heard(&name).unwrap_err().contains("8000 Hz"));
        std::fs::write(&f, "hello").unwrap();
        assert!(read_wav(&f).unwrap_err().contains("not a WAV"));
    }

    #[test]
    fn resampled_sound_keeps_its_length_and_pitch() {
        let tone = |rate: usize| (0..rate).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin()).collect::<Vec<_>>();
        let (got, want) = (resample(&tone(22050), 22050), tone(SR));
        assert_eq!(got.len(), SR);
        assert!(got[100..SR - 100].iter().zip(&want[100..]).all(|(a, b)| (a - b).abs() < 0.01));
        assert_eq!(resample(&want, SR as u32), want);
    }

    #[test]
    fn stereo_and_float_files() {
        let d = sys::TempDir::new("vg-wav-").unwrap();
        let mut b: Vec<u8> = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x03\0\x02\0\x80\x3e\0\0\0\xf4\x01\0\x08\0\x20\0LIST\x01\0\0\0x\0data\x10\0\0\0".to_vec();
        for s in [0.5f32, 0.25, -1.0, 0.0] { b.extend(s.to_le_bytes()); }
        std::fs::write(d.join("s.wav"), b).unwrap();
        assert_eq!(read_wav(&d.join("s.wav")).unwrap(), (vec![0.375, -0.5], 16000));
    }

    #[test]
    fn the_silence_around_speech_is_cut() {
        let mut a = vec![0.001f32; SR];
        for x in &mut a[6400..9600] { *x = 0.3; }
        let s = speech_part(&a);
        assert_eq!((s.len(), s[640]), (3200 + 4 * 320, 0.3)); // two frames either side
        assert_eq!(speech_part(&a[..4000]).len(), 4000, "nothing said: as it is");
        assert_eq!(speech_part(&[0.5; 10]).len(), 10);
    }
}
