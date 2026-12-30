//! sherpa-onnx's C library, which runs every voice model: the keyword spotter,
//! the voice activity detector, the speaker embedding, Whisper and Piper. Loaded
//! when it's needed, from the models' own folder (voice-models/lib, where
//! install-voice.sh puts it): nothing is linked, and a system without voice has
//! nothing to miss.
//!
//! The structures are the C header's (c-api.h) of exactly VERSION, field by
//! field up to the ones used here, the rest zero — which means "the default".
//! Their sizes and offsets are checked below against what a C compiler says for
//! that header, and another version of the library is refused: a structure that
//! grew would be read past its end.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::{offset_of, size_of, transmute, zeroed};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;

/// The last one with espeak-ng inside, which Piper reads text with: from 2.0 on,
/// a voice needs a pronunciation of every word handed to it.
pub const VERSION: &str = "1.13.8";
pub const SR: usize = 16000;

type Obj = *const c_void;
type Str = *const c_char;

#[repr(C)]
struct Features { rate: i32, dim: i32 }

/// SherpaOnnxKeywordSpotterConfig
#[repr(C)]
struct KwsConfig {
    features: Features,
    encoder: Str,
    decoder: Str,
    joiner: Str,
    _models: [usize; 3],
    tokens: Str,
    threads: i32,
    provider: Str,
    _model: [usize; 8],
    paths: i32,
    trailing_blanks: i32,
    score: f32,
    threshold: f32,
    _keywords_file: Str,
    keywords: Str,
    keywords_len: i32,
}

/// SherpaOnnxKeywordResult, its first field
#[repr(C)]
struct KwsResult { keyword: Str }

/// SherpaOnnxOnlineRecognizerConfig
#[repr(C)]
struct AsrConfig {
    features: Features,
    encoder: Str,
    decoder: Str,
    joiner: Str,
    _models: [usize; 3],
    tokens: Str,
    threads: i32,
    provider: Str,
    _model: [usize; 8],
    decoding: Str,
    paths: i32,
    endpoint: i32,
    _rest: [usize; 14],
}

/// SherpaOnnxOnlineRecognizerResult, up to its count
#[repr(C)]
struct AsrResult { _text: Str, _tokens: Str, pieces: *const Str, _times: *const f32, count: i32, _json: Str }

/// SherpaOnnxSpeakerEmbeddingExtractorConfig
#[repr(C)]
struct SpeakerConfig { model: Str, threads: i32, debug: i32, provider: Str }

/// SherpaOnnxVadModelConfig
#[repr(C)]
struct VadConfig {
    model: Str,
    threshold: f32,
    min_silence: f32,
    min_speech: f32,
    window: i32,
    max_speech: f32,
    _pad: i32, // silero's own part ends here
    rate: i32,
    threads: i32,
    provider: Str,
    debug: i32,
    _ten: [usize; 4],
}

/// SherpaOnnxOfflineRecognizerConfig
#[repr(C)]
struct SttConfig {
    features: Features,
    _models: [usize; 5],
    encoder: Str,
    decoder: Str,
    language: Str,
    task: Str,
    tail_paddings: i32,
    _whisper: [i32; 3],
    _tdnn: Str,
    tokens: Str,
    threads: i32,
    debug: i32,
    provider: Str,
    _model: [usize; 50],
    decoding: Str,
    paths: i32,
    _rest: [usize; 8],
}

/// SherpaOnnxOfflineRecognizerResult, its first field
#[repr(C)]
struct SttResult { text: Str }

/// SherpaOnnxOfflineTtsConfig
#[repr(C)]
struct TtsConfig {
    model: Str,
    _lexicon: Str,
    tokens: Str,
    data_dir: Str,
    noise: f32,
    noise_w: f32,
    length: f32,
    _dict: Str,
    threads: i32,
    debug: i32,
    provider: Str,
    _models: [usize; 44],
    sentences: i32,
    _fars: Str,
    silence: f32,
}

/// SherpaOnnxGeneratedAudio
#[repr(C)]
struct Sound { samples: *const f32, n: i32, rate: i32 }

const _: () = {
    assert!(size_of::<KwsConfig>() == 184 && offset_of!(KwsConfig, encoder) == 8 && offset_of!(KwsConfig, tokens) == 56);
    assert!(offset_of!(KwsConfig, threads) == 64 && offset_of!(KwsConfig, provider) == 72 && offset_of!(KwsConfig, paths) == 144);
    assert!(offset_of!(KwsConfig, threshold) == 156 && offset_of!(KwsConfig, keywords) == 168 && offset_of!(KwsConfig, keywords_len) == 176);
    assert!(size_of::<AsrConfig>() == 272 && offset_of!(AsrConfig, encoder) == 8 && offset_of!(AsrConfig, tokens) == 56);
    assert!(offset_of!(AsrConfig, threads) == 64 && offset_of!(AsrConfig, provider) == 72 && offset_of!(AsrConfig, decoding) == 144);
    assert!(offset_of!(AsrConfig, paths) == 152 && offset_of!(AsrConfig, endpoint) == 156);
    assert!(size_of::<AsrResult>() == 48 && offset_of!(AsrResult, pieces) == 16 && offset_of!(AsrResult, count) == 32);
    assert!(size_of::<SpeakerConfig>() == 24 && offset_of!(SpeakerConfig, provider) == 16);
    assert!(size_of::<VadConfig>() == 88 && offset_of!(VadConfig, rate) == 32 && offset_of!(VadConfig, provider) == 40 && offset_of!(VadConfig, _ten) == 56);
    assert!(size_of::<SttConfig>() == 608 && offset_of!(SttConfig, encoder) == 48 && offset_of!(SttConfig, task) == 72);
    assert!(offset_of!(SttConfig, tail_paddings) == 80 && offset_of!(SttConfig, tokens) == 104 && offset_of!(SttConfig, threads) == 112);
    assert!(offset_of!(SttConfig, provider) == 120 && offset_of!(SttConfig, decoding) == 528 && offset_of!(SttConfig, paths) == 536);
    assert!(size_of::<TtsConfig>() == 448 && offset_of!(TtsConfig, tokens) == 16 && offset_of!(TtsConfig, data_dir) == 24);
    assert!(offset_of!(TtsConfig, noise) == 32 && offset_of!(TtsConfig, length) == 40 && offset_of!(TtsConfig, threads) == 56);
    assert!(offset_of!(TtsConfig, provider) == 64 && offset_of!(TtsConfig, sentences) == 424 && offset_of!(TtsConfig, silence) == 440);
    assert!(size_of::<Sound>() == 16);
};

macro_rules! functions {
    ($($name:ident: $symbol:literal ($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Api { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?),* }
        impl Api {
            /// SAFETY: `lib` is the library of VERSION: these are its functions' types.
            unsafe fn of(lib: *mut c_void) -> Result<Api, String> {
                Ok(Api { $($name: unsafe { transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(symbol(lib, $symbol)?) }),* })
            }
        }
    };
}

functions! {
    kws_new: c"SherpaOnnxCreateKeywordSpotter" (*const KwsConfig) -> Obj;
    kws_free: c"SherpaOnnxDestroyKeywordSpotter" (Obj);
    kws_stream: c"SherpaOnnxCreateKeywordStream" (Obj) -> Obj;
    kws_ready: c"SherpaOnnxIsKeywordStreamReady" (Obj, Obj) -> c_int;
    kws_decode: c"SherpaOnnxDecodeKeywordStream" (Obj, Obj);
    kws_result: c"SherpaOnnxGetKeywordResult" (Obj, Obj) -> *const KwsResult;
    kws_result_free: c"SherpaOnnxDestroyKeywordResult" (*const KwsResult);
    asr_new: c"SherpaOnnxCreateOnlineRecognizer" (*const AsrConfig) -> Obj;
    asr_free: c"SherpaOnnxDestroyOnlineRecognizer" (Obj);
    asr_stream: c"SherpaOnnxCreateOnlineStream" (Obj) -> Obj;
    asr_ready: c"SherpaOnnxIsOnlineStreamReady" (Obj, Obj) -> c_int;
    asr_decode: c"SherpaOnnxDecodeOnlineStream" (Obj, Obj);
    asr_result: c"SherpaOnnxGetOnlineStreamResult" (Obj, Obj) -> *const AsrResult;
    asr_result_free: c"SherpaOnnxDestroyOnlineRecognizerResult" (*const AsrResult);
    stream_feed: c"SherpaOnnxOnlineStreamAcceptWaveform" (Obj, i32, *const f32, i32);
    stream_end: c"SherpaOnnxOnlineStreamInputFinished" (Obj);
    stream_free: c"SherpaOnnxDestroyOnlineStream" (Obj);
    spk_new: c"SherpaOnnxCreateSpeakerEmbeddingExtractor" (*const SpeakerConfig) -> Obj;
    spk_free: c"SherpaOnnxDestroySpeakerEmbeddingExtractor" (Obj);
    spk_dim: c"SherpaOnnxSpeakerEmbeddingExtractorDim" (Obj) -> i32;
    spk_stream: c"SherpaOnnxSpeakerEmbeddingExtractorCreateStream" (Obj) -> Obj;
    spk_ready: c"SherpaOnnxSpeakerEmbeddingExtractorIsReady" (Obj, Obj) -> i32;
    spk_compute: c"SherpaOnnxSpeakerEmbeddingExtractorComputeEmbedding" (Obj, Obj) -> *const f32;
    spk_result_free: c"SherpaOnnxSpeakerEmbeddingExtractorDestroyEmbedding" (*const f32);
    vad_new: c"SherpaOnnxCreateVoiceActivityDetector" (*const VadConfig, f32) -> Obj;
    vad_free: c"SherpaOnnxDestroyVoiceActivityDetector" (Obj);
    vad_feed: c"SherpaOnnxVoiceActivityDetectorAcceptWaveform" (Obj, *const f32, i32);
    vad_speech: c"SherpaOnnxVoiceActivityDetectorDetected" (Obj) -> i32;
    vad_clear: c"SherpaOnnxVoiceActivityDetectorClear" (Obj);
    vad_reset: c"SherpaOnnxVoiceActivityDetectorReset" (Obj);
    stt_new: c"SherpaOnnxCreateOfflineRecognizer" (*const SttConfig) -> Obj;
    stt_free: c"SherpaOnnxDestroyOfflineRecognizer" (Obj);
    stt_stream: c"SherpaOnnxCreateOfflineStream" (Obj) -> Obj;
    stt_stream_free: c"SherpaOnnxDestroyOfflineStream" (Obj);
    stt_feed: c"SherpaOnnxAcceptWaveformOffline" (Obj, i32, *const f32, i32);
    stt_decode: c"SherpaOnnxDecodeOfflineStream" (Obj, Obj);
    stt_result: c"SherpaOnnxGetOfflineStreamResult" (Obj) -> *const SttResult;
    stt_result_free: c"SherpaOnnxDestroyOfflineRecognizerResult" (*const SttResult);
    tts_new: c"SherpaOnnxCreateOfflineTts" (*const TtsConfig) -> Obj;
    tts_free: c"SherpaOnnxDestroyOfflineTts" (Obj);
    tts_say: c"SherpaOnnxOfflineTtsGenerate" (Obj, Str, i32, f32) -> *const Sound;
    tts_sound_free: c"SherpaOnnxDestroyOfflineTtsGeneratedAudio" (*const Sound);
}

fn dl_error() -> String {
    let e = unsafe { libc::dlerror() };
    if e.is_null() { "unknown error".into() } else { unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned() }
}

unsafe fn symbol(lib: *mut c_void, name: &CStr) -> Result<*mut c_void, String> {
    let p = unsafe { libc::dlsym(lib, name.as_ptr()) };
    if p.is_null() { Err(format!("the voice library has no {}", name.to_string_lossy())) } else { Ok(p) }
}

fn api(models: &Path) -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let file = models.join("lib/libsherpa-onnx-c-api.so");
        let lib = unsafe { libc::dlopen(path(&file)?.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if lib.is_null() { return Err(format!("the voice library didn't load: {}", dl_error())); }
        let v = unsafe { transmute::<*mut c_void, unsafe extern "C" fn() -> Str>(symbol(lib, c"SherpaOnnxGetVersionStr")?)() };
        let v = unsafe { CStr::from_ptr(v) }.to_string_lossy();
        if v != VERSION { return Err(format!("the voice library is sherpa-onnx {v}, this needs {VERSION}")); }
        unsafe { Api::of(lib) }
    }).as_ref().map_err(String::clone)
}

fn path(p: &Path) -> Result<CString, String> {
    if p.metadata().is_err() { return Err(format!("{} is missing", p.display())); }
    CString::new(p.as_os_str().as_bytes()).map_err(|_| "a NUL in a path".into())
}

/// One of the library's objects, freed with it. They have no thread of their own.
struct Thing { p: Obj, free: unsafe extern "C" fn(Obj) }

unsafe impl Send for Thing {}

impl Thing {
    fn new(p: Obj, free: unsafe extern "C" fn(Obj), what: &str) -> Result<Thing, String> {
        if p.is_null() { Err(format!("{what} didn't load")) } else { Ok(Thing { p, free }) }
    }
}

impl Drop for Thing {
    fn drop(&mut self) { unsafe { (self.free)(self.p) } }
}

fn len(audio: &[f32]) -> i32 { i32::try_from(audio.len()).unwrap_or(i32::MAX) }

/// Sound on its way into the spotter.
pub struct Stream { api: &'static Api, s: Thing }

impl Stream {
    pub fn feed(&self, audio: &[f32]) { unsafe { (self.api.stream_feed)(self.s.p, SR as i32, audio.as_ptr(), len(audio)) } }
    pub fn end(&self) { unsafe { (self.api.stream_end)(self.s.p) } }
}

/// The spotter's model: its encoder, decoder, joiner and tokens.txt, in `kws`.
fn transducer(kws: &Path) -> Result<[CString; 4], String> {
    let part = |name: &str| {
        let f = std::fs::read_dir(kws).map_err(|e| format!("{}: {e}", kws.display()))?.flatten().map(|e| e.path())
            .find(|p| p.file_name().is_some_and(|n| { let n = n.to_string_lossy(); n.starts_with(&format!("{name}-")) && n.ends_with(".int8.onnx") }));
        path(&f.ok_or_else(|| format!("no {name} in {}", kws.display()))?)
    };
    Ok([part("encoder")?, part("decoder")?, part("joiner")?, path(&kws.join("tokens.txt"))?])
}

/// The keyword spotter: one phrase, as its tokens — in each way it may be heard.
pub struct Spotter { api: &'static Api, k: Thing }

impl Spotter {
    pub fn new(models: &Path, kws: &Path, spellings: &[Vec<String>], threshold: f32) -> Result<Spotter, String> {
        let api = api(models)?;
        let [encoder, decoder, joiner, list] = transducer(kws)?;
        let keywords: String = spellings.iter().map(|t| format!("{} @WAKE\n", t.join(" "))).collect();
        // SAFETY: plain data; zero is "the default" for what isn't set
        let mut c: KwsConfig = unsafe { zeroed() };
        c.features = Features { rate: SR as i32, dim: 80 };
        (c.encoder, c.decoder, c.joiner, c.tokens) = (encoder.as_ptr(), decoder.as_ptr(), joiner.as_ptr(), list.as_ptr());
        (c.threads, c.provider, c.paths, c.trailing_blanks) = (1, c"cpu".as_ptr(), 4, 1);
        (c.score, c.threshold) = (1.0, threshold);
        (c.keywords, c.keywords_len) = (keywords.as_ptr().cast(), keywords.len() as i32);
        let k = Thing::new(unsafe { (api.kws_new)(&c) }, api.kws_free, "the wake phrase spotter")?;
        Ok(Spotter { api, k })
    }

    pub fn stream(&self) -> Stream {
        let p = unsafe { (self.api.kws_stream)(self.k.p) };
        assert!(!p.is_null(), "the spotter gave no stream");
        Stream { api: self.api, s: Thing { p, free: self.api.stream_free } }
    }

    /// Is the phrase in what this stream has been fed so far?
    pub fn heard(&self, s: &Stream) -> bool {
        unsafe {
            while (self.api.kws_ready)(self.k.p, s.s.p) != 0 {
                (self.api.kws_decode)(self.k.p, s.s.p);
                let r = (self.api.kws_result)(self.k.p, s.s.p);
                if r.is_null() { continue; }
                let hit = !(*r).keyword.is_null() && *(*r).keyword != 0;
                (self.api.kws_result_free)(r);
                if hit { return true; }
            }
        }
        false
    }
}

/// The spotter's model, asked what it hears instead: any words, as its pieces.
pub struct Hearing { api: &'static Api, r: Thing }

impl Hearing {
    pub fn new(models: &Path, kws: &Path) -> Result<Hearing, String> {
        let api = api(models)?;
        let [encoder, decoder, joiner, list] = transducer(kws)?;
        let mut c: AsrConfig = unsafe { zeroed() };
        c.features = Features { rate: SR as i32, dim: 80 };
        (c.encoder, c.decoder, c.joiner, c.tokens) = (encoder.as_ptr(), decoder.as_ptr(), joiner.as_ptr(), list.as_ptr());
        (c.threads, c.provider, c.decoding) = (1, c"cpu".as_ptr(), c"greedy_search".as_ptr());
        Ok(Hearing { api, r: Thing::new(unsafe { (api.asr_new)(&c) }, api.asr_free, "the spotter's model")? })
    }

    pub fn pieces(&self, audio: &[f32]) -> Vec<String> {
        let p = unsafe { (self.api.asr_stream)(self.r.p) };
        if p.is_null() { return vec![]; }
        let s = Stream { api: self.api, s: Thing { p, free: self.api.stream_free } };
        s.feed(&vec![0.0; SR * 3 / 10]);
        s.feed(audio);
        s.feed(&vec![0.0; SR * 8 / 10]);
        s.end();
        unsafe {
            while (self.api.asr_ready)(self.r.p, s.s.p) != 0 { (self.api.asr_decode)(self.r.p, s.s.p); }
            let r = (self.api.asr_result)(self.r.p, s.s.p);
            if r.is_null() { return vec![]; }
            let n = if (*r).pieces.is_null() { 0 } else { (*r).count.max(0) as usize };
            // the result writes tokens.txt's ▁ as a plain space
            let pieces = (0..n).map(|i| CStr::from_ptr(*(*r).pieces.add(i)).to_string_lossy().into_owned())
                .map(|t| t.strip_prefix(' ').map_or_else(|| t.clone(), |rest| format!("▁{rest}"))).collect();
            (self.api.asr_result_free)(r);
            pieces
        }
    }
}

/// Is someone speaking?
pub struct Vad { api: &'static Api, v: Thing }

impl Vad {
    pub fn new(models: &Path) -> Result<Vad, String> {
        let api = api(models)?;
        let model = path(&models.join("vad/silero_vad.onnx"))?;
        let mut c: VadConfig = unsafe { zeroed() };
        c.model = model.as_ptr();
        (c.threshold, c.min_silence, c.min_speech, c.window, c.max_speech) = (0.5, 0.25, 0.15, 512, 20.0);
        (c.rate, c.threads, c.provider) = (SR as i32, 1, c"cpu".as_ptr());
        Ok(Vad { api, v: Thing::new(unsafe { (api.vad_new)(&c, 20.0) }, api.vad_free, "the voice activity detector")? })
    }

    pub fn speech(&self, chunk: &[f32]) -> bool {
        unsafe {
            (self.api.vad_feed)(self.v.p, chunk.as_ptr(), len(chunk));
            (self.api.vad_clear)(self.v.p); // the finished segments: not needed here
            (self.api.vad_speech)(self.v.p) != 0
        }
    }

    pub fn reset(&self) { unsafe { (self.api.vad_reset)(self.v.p) } }
}

/// Whose voice is it? A voice as numbers: alike for the same person.
pub struct Speaker { api: &'static Api, s: Thing }

impl Speaker {
    pub fn new(models: &Path) -> Result<Speaker, String> {
        let api = api(models)?;
        let model = path(&models.join("spk/campplus.onnx"))?;
        let c = SpeakerConfig { model: model.as_ptr(), threads: 1, debug: 0, provider: c"cpu".as_ptr() };
        Ok(Speaker { api, s: Thing::new(unsafe { (api.spk_new)(&c) }, api.spk_free, "the speaker model")? })
    }

    /// Of length 1; empty when there's too little to tell from.
    pub fn embedding(&self, audio: &[f32]) -> Vec<f32> {
        let p = unsafe { (self.api.spk_stream)(self.s.p) };
        if p.is_null() { return vec![]; }
        let s = Stream { api: self.api, s: Thing { p, free: self.api.stream_free } };
        s.feed(audio);
        s.end();
        unsafe {
            if (self.api.spk_ready)(self.s.p, s.s.p) == 0 { return vec![]; }
            let e = (self.api.spk_compute)(self.s.p, s.s.p);
            if e.is_null() { return vec![]; }
            let v = std::slice::from_raw_parts(e, (self.api.spk_dim)(self.s.p).max(0) as usize).to_vec();
            (self.api.spk_result_free)(e);
            crate::voiceid::unit(v)
        }
    }
}

/// Speech to text: Whisper.
pub struct Stt { api: &'static Api, r: Thing }

impl Stt {
    /// `dir`: NAME-encoder.int8.onnx, NAME-decoder.int8.onnx, NAME-tokens.txt.
    pub fn new(models: &Path, dir: &Path, name: &str) -> Result<Stt, String> {
        let api = api(models)?;
        let part = |p: &str| path(&dir.join(format!("{name}-{p}")));
        let (encoder, decoder, tokens) = (part("encoder.int8.onnx")?, part("decoder.int8.onnx")?, part("tokens.txt")?);
        let mut c: SttConfig = unsafe { zeroed() };
        c.features = Features { rate: SR as i32, dim: 80 };
        (c.encoder, c.decoder, c.tokens) = (encoder.as_ptr(), decoder.as_ptr(), tokens.as_ptr());
        (c.language, c.task) = (c"en".as_ptr(), c"transcribe".as_ptr());
        (c.threads, c.provider, c.decoding, c.paths) = (2, c"cpu".as_ptr(), c"greedy_search".as_ptr(), 4);
        Ok(Stt { api, r: Thing::new(unsafe { (api.stt_new)(&c) }, api.stt_free, "the speech-to-text model")? })
    }

    pub fn text(&self, audio: &[f32]) -> Result<String, String> {
        unsafe {
            let s = Thing::new((self.api.stt_stream)(self.r.p), self.api.stt_stream_free, "a recording")?;
            (self.api.stt_feed)(s.p, SR as i32, audio.as_ptr(), len(audio));
            (self.api.stt_decode)(self.r.p, s.p);
            let r = (self.api.stt_result)(s.p);
            if r.is_null() { return Err("no transcript".into()); }
            let text = if (*r).text.is_null() { String::new() } else { CStr::from_ptr((*r).text).to_string_lossy().trim().to_string() };
            (self.api.stt_result_free)(r);
            Ok(text)
        }
    }
}

/// Text to speech: a Piper voice.
pub struct Tts { api: &'static Api, t: Thing }

impl Tts {
    /// `voice`: its .onnx, with tokens.txt and espeak-ng-data beside it. `steady`:
    /// without the bit of chance that makes it lively, so it says a thing the same
    /// way every time, on every machine.
    pub fn new(models: &Path, voice: &Path, steady: bool) -> Result<Tts, String> {
        let api = api(models)?;
        let dir = voice.parent().unwrap_or(Path::new("."));
        let (model, tokens, data) = (path(voice)?, path(&dir.join("tokens.txt"))?, path(&dir.join("espeak-ng-data"))?);
        let mut c: TtsConfig = unsafe { zeroed() };
        (c.model, c.tokens, c.data_dir) = (model.as_ptr(), tokens.as_ptr(), data.as_ptr());
        (c.noise, c.noise_w, c.length) = if steady { (0.0, 0.0, 1.0) } else { (0.667, 0.8, 1.0) };
        (c.threads, c.provider, c.sentences, c.silence) = (2, c"cpu".as_ptr(), 1, 0.2);
        Ok(Tts { api, t: Thing::new(unsafe { (api.tts_new)(&c) }, api.tts_free, "the voice")? })
    }

    /// (the sound, its sample rate); speed 1.0 is the voice's own.
    pub fn say(&self, text: &str, speed: f32) -> Result<(Vec<f32>, u32), String> {
        let text = CString::new(text.replace('\0', " ")).unwrap_or_default();
        unsafe {
            let s = (self.api.tts_say)(self.t.p, text.as_ptr(), 0, speed);
            if s.is_null() { return Err("the voice said nothing".into()); }
            let audio = if (*s).samples.is_null() { vec![] } else { std::slice::from_raw_parts((*s).samples, (*s).n.max(0) as usize).to_vec() };
            let rate = (*s).rate.max(0) as u32;
            (self.api.tts_sound_free)(s);
            Ok((audio, rate))
        }
    }
}
