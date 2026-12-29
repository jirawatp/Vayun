//! Windows x64 streaming speech bindings for sherpa-onnx 2.0.4.
//! The matching c-api.h defines the layouts and ownership below. Resolve
//! the complete API before constructing a handle, and keep its DLL loaded
//! until the last native object has been destroyed.
use super::loader::Library;
use super::onnx;
use std::ffi::{c_char, CStr, CString};
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr;
use std::rc::Rc;

const RATE: i32 = 16_000;
const ABI_VERSION: &str = "2.0.4";
const LEAD: usize = 8_000;
const TAIL: usize = 7_680;
static SILENCE: [f32; LEAD] = [0.0; LEAD];

fn library(dll: &Path) -> Option<Library> {
    if !dll.is_absolute() {
        return None;
    }
    let lib = Library::open(dll)?;
    // SAFETY: GetVersionStr returns a static, NUL-terminated string owned
    // by this library. Do not use any version-specific entry points yet.
    let get: unsafe extern "C" fn() -> *const c_char =
        unsafe { lib.symbol(b"SherpaOnnxGetVersionStr\0")? };
    let version = unsafe { get() };
    if version.is_null() || unsafe { CStr::from_ptr(version) }.to_bytes() != ABI_VERSION.as_bytes()
    {
        return None;
    }
    Some(lib)
}

/// The checked speech library, for every detector and recognizer of one voice session. Reading and hashing its files is
/// most of what a detector costs, so it happens once. The last of them that is dropped unloads it.
#[derive(Clone)]
pub struct Runtime(Rc<Library>);

impl Runtime {
    pub fn open(dll: &Path) -> Option<Self> {
        library(dll).map(|lib| Self(Rc::new(lib)))
    }
}

fn model_file(path: &Path) -> Option<CString> {
    let info = fs::metadata(path).ok()?;
    if !info.is_file() || info.len() == 0 {
        return None;
    }
    CString::new(path.to_str()?).ok()
}

fn sample(value: i16) -> f32 {
    f32::from(value) / 32_768.0
}

fn flag(code: i32) -> Option<bool> {
    match code {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

// Each drain sees at most one second of new PCM plus the initial padding.
// Even one decode per 10 ms frame fits. Fail a stalled native queue instead
// of spinning or treating an incomplete transcript as a valid command.
const MAX_DRAIN: usize = 256;
fn drain(mut ready: impl FnMut() -> Option<bool>, mut step: impl FnMut()) -> Option<bool> {
    let mut count = 0;
    while ready()? {
        if count == MAX_DRAIN {
            return None;
        }
        step();
        count += 1;
    }
    Some(count != 0)
}

// Silero and Ten have the same fields in this ABI. Only Silero is enabled.
#[repr(C)]
struct DetectorConfig {
    model: *const c_char,
    threshold: f32,
    min_silence_duration: f32,
    min_speech_duration: f32,
    window_size: i32,
    max_speech_duration: f32,
}

#[repr(C)]
struct VadConfig {
    silero: DetectorConfig,
    sample_rate: i32,
    num_threads: i32,
    provider: *const c_char,
    debug: i32,
    ten: DetectorConfig,
}

fn vad_config(model: &CStr) -> VadConfig {
    VadConfig {
        silero: DetectorConfig {
            model: model.as_ptr(),
            threshold: 0.5,
            min_silence_duration: 0.032,
            min_speech_duration: 0.032,
            window_size: 512,
            max_speech_duration: 5.0,
        },
        sample_rate: RATE,
        num_threads: 1,
        provider: c"cpu".as_ptr(),
        debug: 0,
        // SAFETY: The C API specifies all zeroes for inactive configs.
        // The only fields here are raw pointers, floats and integers.
        ten: unsafe { std::mem::zeroed() },
    }
}

#[repr(C)]
struct Detector {
    _opaque: [u8; 0],
}

struct VadApi {
    create: unsafe extern "C" fn(*const VadConfig, f32) -> *const Detector,
    destroy: unsafe extern "C" fn(*const Detector),
    accept: unsafe extern "C" fn(*const Detector, *const f32, i32),
    empty: unsafe extern "C" fn(*const Detector) -> i32,
    pop: unsafe extern "C" fn(*const Detector),
    detected: unsafe extern "C" fn(*const Detector) -> i32,
    reset: unsafe extern "C" fn(*const Detector),
}

impl VadApi {
    fn load(lib: &Library) -> Option<Self> {
        // SAFETY: Signatures match c-api.h's voice activity detector API.
        // The caller keeps the pinned library alive.
        unsafe {
            Some(Self {
                create: lib.symbol(b"SherpaOnnxCreateVoiceActivityDetector\0")?,
                destroy: lib.symbol(b"SherpaOnnxDestroyVoiceActivityDetector\0")?,
                accept: lib.symbol(b"SherpaOnnxVoiceActivityDetectorAcceptWaveform\0")?,
                empty: lib.symbol(b"SherpaOnnxVoiceActivityDetectorEmpty\0")?,
                pop: lib.symbol(b"SherpaOnnxVoiceActivityDetectorPop\0")?,
                detected: lib.symbol(b"SherpaOnnxVoiceActivityDetectorDetected\0")?,
                reset: lib.symbol(b"SherpaOnnxVoiceActivityDetectorReset\0")?,
            })
        }
    }
}

pub struct Vad {
    api: VadApi,
    handle: *const Detector,
    _model: CString,
    _runtime: Runtime,
}

impl Vad {
    pub fn new(runtime: &Runtime, model: &Path) -> Option<Self> {
        let model = model_file(model)?;
        let api = VadApi::load(&runtime.0)?;
        let config = vad_config(&model);
        // SAFETY: Config and model path are live throughout creation.
        let handle = unsafe { (api.create)(&config, 10.0) };
        if handle.is_null() {
            return None;
        }
        Some(Self {
            api,
            handle,
            _model: model,
            _runtime: runtime.clone(),
        })
    }

    pub fn voiced(&mut self, pcm: &[i16; 320]) -> Option<bool> {
        let frame = pcm.map(sample);
        // SAFETY: One complete 20 ms frame. The detector consumes it during
        // this call. Pop only completed segments and never query a null handle.
        unsafe {
            (self.api.accept)(self.handle, frame.as_ptr(), frame.len() as i32);
            drain(
                || Some(!flag((self.api.empty)(self.handle))?),
                || (self.api.pop)(self.handle),
            )?;
            flag((self.api.detected)(self.handle))
        }
    }

    /// Forget all sound so far, as a new detector would: the model's memory, the part of a window that waits, the
    /// sample count and every segment. The threshold is set anew with each block. None when it still hears something.
    pub fn reset(&mut self) -> Option<()> {
        // SAFETY: The handle is live, and this borrow is the only one.
        let (empty, detected) = unsafe {
            (self.api.reset)(self.handle);
            (
                flag((self.api.empty)(self.handle))?,
                flag((self.api.detected)(self.handle))?,
            )
        };
        (empty && !detected).then_some(())
    }
}

impl Drop for Vad {
    fn drop(&mut self) {
        // SAFETY: Sole owner of a successfully created detector.
        unsafe { (self.api.destroy)(self.handle) }
    }
}

#[repr(C)]
struct OnlineModel {
    // Consecutive path pointers in the same order as the C substructures.
    transducer: [*const c_char; 3],
    paraformer: [*const c_char; 2],
    zipformer2_ctc: *const c_char,
    tokens: *const c_char,
    num_threads: i32,
    provider: *const c_char,
    debug: i32,
    model_type: *const c_char,
    modeling_unit: *const c_char,
    bpe_vocab: *const c_char,
    tokens_buf: *const c_char,
    tokens_buf_size: i32,
    nemo_ctc: *const c_char,
    t_one_ctc: *const c_char,
    kaldi: *const c_char,
}

#[repr(C)]
struct CtcDecoder {
    graph: *const c_char,
    max_active: i32,
}

#[repr(C)]
struct RecognizerConfig {
    sample_rate: i32,
    feature_dim: i32,
    model: OnlineModel,
    decoding_method: *const c_char,
    max_active_paths: i32,
    enable_endpoint: i32,
    rule1_min_trailing_silence: f32,
    rule2_min_trailing_silence: f32,
    rule3_min_utterance_length: f32,
    hotwords_file: *const c_char,
    hotwords_score: f32,
    ctc_fst_decoder: CtcDecoder,
    rule_fsts: *const c_char,
    rule_fars: *const c_char,
    blank_penalty: f32,
    hotwords_buf: *const c_char,
    hotwords_buf_size: i32,
    homophone_replacer: [*const c_char; 3],
}

#[repr(C)]
struct Recognition {
    text: *const c_char,
    tokens: *const c_char,
    tokens_arr: *const *const c_char,
    timestamps: *mut f32,
    count: i32,
    json: *const c_char,
}

// Same order as sorted Windows Path.glob(stem + "*.int8.onnx") followed
// by sorted Path.glob(stem + "*.onnx"). Retain only the three winners.
#[derive(Default)]
struct Models([Option<(bool, String, PathBuf)>; 3]);

impl Models {
    fn consider(&mut self, path: PathBuf) {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        let name = name.to_lowercase();
        if !name.ends_with(".onnx") {
            return;
        }
        let Some(index) = ["encoder", "decoder", "joiner"]
            .into_iter()
            .position(|stem| name.starts_with(stem))
        else {
            return;
        };
        let candidate = (!name.ends_with(".int8.onnx"), name, path);
        if self.0[index]
            .as_ref()
            .is_none_or(|prior| &candidate < prior)
        {
            self.0[index] = Some(candidate);
        }
    }
}

struct Paths {
    transducer: [CString; 3],
    tokens: CString,
    /// What the encoder says that it is. Without it Sherpa loads the encoder twice.
    model_type: Option<&'static CStr>,
}

impl Paths {
    fn read(directory: &Path) -> Option<Self> {
        let tokens = model_file(&directory.join("tokens.txt"))?;
        let mut models = Models::default();
        for entry in fs::read_dir(directory).ok()? {
            models.consider(entry.ok()?.path());
        }
        let [encoder, decoder, joiner] = models.0;
        let encoder = encoder?.2;
        Some(Self {
            transducer: [
                model_file(&encoder)?,
                model_file(&decoder?.2)?,
                model_file(&joiner?.2)?,
            ],
            tokens,
            model_type: onnx::model_type(&encoder),
        })
    }

    fn config(&self) -> RecognizerConfig {
        // SAFETY: The header specifies zero initialization for unused
        // features. Every field is a raw pointer or a C numeric type.
        let mut config: RecognizerConfig = unsafe { std::mem::zeroed() };
        config.sample_rate = RATE;
        config.feature_dim = 80;
        config.model.transducer = self.transducer.each_ref().map(|path| path.as_ptr());
        config.model.tokens = self.tokens.as_ptr();
        config.model.provider = c"cpu".as_ptr();
        // One step over 160 ms of sound is too small to share: a second thread mostly waits, awake, for the first.
        config.model.num_threads = 1;
        config.model.model_type = self.model_type.map_or(ptr::null(), CStr::as_ptr);
        config.model.modeling_unit = c"cjkchar".as_ptr();
        config.decoding_method = c"greedy_search".as_ptr();
        config.max_active_paths = 4;
        config.rule1_min_trailing_silence = 2.4;
        config.rule2_min_trailing_silence = 1.2;
        config.rule3_min_utterance_length = 20.0;
        config.hotwords_score = 1.5;
        config
    }
}

#[repr(C)]
struct Recognizer {
    _opaque: [u8; 0],
}

#[repr(C)]
struct Stream {
    _opaque: [u8; 0],
}

struct AsrApi {
    create: unsafe extern "C" fn(*const RecognizerConfig) -> *const Recognizer,
    destroy: unsafe extern "C" fn(*const Recognizer),
    stream: unsafe extern "C" fn(*const Recognizer) -> *const Stream,
    close: unsafe extern "C" fn(*const Stream),
    accept: unsafe extern "C" fn(*const Stream, i32, *const f32, i32),
    finish: unsafe extern "C" fn(*const Stream),
    ready: unsafe extern "C" fn(*const Recognizer, *const Stream) -> i32,
    decode: unsafe extern "C" fn(*const Recognizer, *const Stream),
    result: unsafe extern "C" fn(*const Recognizer, *const Stream) -> *const Recognition,
    release: unsafe extern "C" fn(*const Recognition),
}

impl AsrApi {
    fn load(lib: &Library) -> Option<Self> {
        // SAFETY: The entry points and signatures match the pinned
        // streaming recognizer ABI. Spotter keeps the library loaded.
        unsafe {
            Some(Self {
                create: lib.symbol(b"SherpaOnnxCreateOnlineRecognizer\0")?,
                destroy: lib.symbol(b"SherpaOnnxDestroyOnlineRecognizer\0")?,
                stream: lib.symbol(b"SherpaOnnxCreateOnlineStream\0")?,
                close: lib.symbol(b"SherpaOnnxDestroyOnlineStream\0")?,
                accept: lib.symbol(b"SherpaOnnxOnlineStreamAcceptWaveform\0")?,
                finish: lib.symbol(b"SherpaOnnxOnlineStreamInputFinished\0")?,
                ready: lib.symbol(b"SherpaOnnxIsOnlineStreamReady\0")?,
                decode: lib.symbol(b"SherpaOnnxDecodeOnlineStream\0")?,
                result: lib.symbol(b"SherpaOnnxGetOnlineStreamResult\0")?,
                release: lib.symbol(b"SherpaOnnxDestroyOnlineRecognizerResult\0")?,
            })
        }
    }
}

struct Snapshot<'a> {
    api: &'a AsrApi,
    raw: *const Recognition,
}

impl Drop for Snapshot<'_> {
    fn drop(&mut self) {
        // SAFETY: Every non-null result is released once, including when
        // the transcript is missing or cannot be decoded as UTF-8.
        unsafe { (self.api.release)(self.raw) }
    }
}

pub struct Spotter {
    api: AsrApi,
    handle: *const Recognizer,
    stream: *const Stream,
    text: String,
    samples: Vec<f32>,
    _paths: Paths,
    _runtime: Runtime,
}

impl Spotter {
    pub fn new(runtime: &Runtime, directory: &Path) -> Option<Self> {
        let paths = Paths::read(directory)?;
        let api = AsrApi::load(&runtime.0)?;
        // SAFETY: The config borrows paths from the owned CString buffers.
        let handle = unsafe { (api.create)(&paths.config()) };
        if handle.is_null() {
            return None;
        }
        Some(Self {
            api,
            handle,
            stream: ptr::null(),
            text: String::new(),
            samples: Vec::new(),
            _paths: paths,
            _runtime: runtime.clone(),
        })
    }

    fn close(&mut self) {
        if !self.stream.is_null() {
            let stream = std::mem::replace(&mut self.stream, ptr::null());
            // SAFETY: This stream belongs to the still-live recognizer.
            unsafe { (self.api.close)(stream) }
        }
    }

    pub fn begin(&mut self) -> Option<()> {
        self.close();
        self.text.clear();
        // SAFETY: Create one independent stream for this utterance.
        self.stream = unsafe { (self.api.stream)(self.handle) };
        if self.stream.is_null() {
            return None;
        }
        // SAFETY: SILENCE contains LEAD mono f32 samples.
        unsafe { (self.api.accept)(self.stream, RATE, SILENCE.as_ptr(), LEAD as i32) }
        Some(())
    }

    fn decode(&mut self) -> Option<()> {
        // SAFETY: Called only with a live stream under an exclusive borrow.
        // Decode exactly when Sherpa reports enough new frames.
        let changed = unsafe {
            drain(
                || flag((self.api.ready)(self.handle, self.stream)),
                || (self.api.decode)(self.handle, self.stream),
            )?
        };
        if changed {
            // SAFETY: Snapshot owns the result until the text has been copied.
            let raw = unsafe { (self.api.result)(self.handle, self.stream) };
            if raw.is_null() {
                return None;
            }
            let result = Snapshot {
                api: &self.api,
                raw,
            };
            let text = unsafe { (*result.raw).text };
            if text.is_null() {
                return None;
            }
            let text = unsafe { CStr::from_ptr(text) }.to_str().ok()?;
            self.text.clear();
            self.text.push_str(
                text.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')),
            );
        }
        Some(())
    }

    pub fn accept(&mut self, pcm: &[i16]) -> Option<&str> {
        if self.stream.is_null() || pcm.is_empty() {
            return Some(&self.text);
        }
        for block in pcm.chunks(RATE as usize) {
            self.samples.clear();
            self.samples.extend(block.iter().copied().map(sample));
            // SAFETY: Samples remain valid until Sherpa has consumed them.
            // Each chunk is capped at RATE, so its length fits in int32_t.
            unsafe {
                (self.api.accept)(self.stream, RATE, self.samples.as_ptr(), block.len() as i32)
            }
            self.samples.fill(0.0);
            if self.decode().is_none() {
                self.close();
                self.text.clear();
                return None;
            }
        }
        Some(&self.text)
    }

    pub fn finish(&mut self) -> Option<&str> {
        if self.stream.is_null() {
            return Some("");
        }
        // SAFETY: Supply the last 480 ms of padding before marking the
        // stream finished. No more input is accepted on this stream.
        unsafe {
            (self.api.accept)(self.stream, RATE, SILENCE.as_ptr(), TAIL as i32);
            (self.api.finish)(self.stream);
        }
        let decoded = self.decode();
        self.close();
        if decoded.is_none() {
            self.text.clear();
            return None;
        }
        Some(&self.text)
    }
}

impl Drop for Spotter {
    fn drop(&mut self) {
        self.close();
        // SAFETY: Every stream has been released before its recognizer.
        unsafe { (self.api.destroy)(self.handle) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn c_api_2_0_4_x64_layout() {
        use std::mem::{align_of, offset_of, size_of};
        assert_eq!(size_of::<DetectorConfig>(), 32);
        assert_eq!(offset_of!(DetectorConfig, window_size), 20);
        assert_eq!(size_of::<VadConfig>(), 88);
        assert_eq!(offset_of!(VadConfig, sample_rate), 32);
        assert_eq!(offset_of!(VadConfig, provider), 40);
        assert_eq!(offset_of!(VadConfig, ten), 56);
        assert_eq!(size_of::<OnlineModel>(), 144);
        assert_eq!(offset_of!(OnlineModel, tokens), 48);
        assert_eq!(offset_of!(OnlineModel, num_threads), 56);
        assert_eq!(offset_of!(OnlineModel, provider), 64);
        assert_eq!(offset_of!(OnlineModel, modeling_unit), 88);
        assert_eq!(offset_of!(OnlineModel, kaldi), 136);
        assert_eq!(size_of::<CtcDecoder>(), 16);
        assert_eq!(align_of::<RecognizerConfig>(), 8);
        assert_eq!(size_of::<RecognizerConfig>(), 280);
        assert_eq!(offset_of!(RecognizerConfig, model), 8);
        assert_eq!(offset_of!(RecognizerConfig, decoding_method), 152);
        assert_eq!(offset_of!(RecognizerConfig, enable_endpoint), 164);
        assert_eq!(offset_of!(RecognizerConfig, hotwords_file), 184);
        assert_eq!(offset_of!(RecognizerConfig, ctc_fst_decoder), 200);
        assert_eq!(offset_of!(RecognizerConfig, homophone_replacer), 256);
        assert_eq!(size_of::<Recognition>(), 48);
        assert_eq!(offset_of!(Recognition, text), 0);
        assert_eq!(offset_of!(Recognition, count), 32);
        assert_eq!(offset_of!(Recognition, json), 40);
    }

    #[test]
    fn pcm_and_model_defaults_match_the_streaming_worker() {
        assert_eq!(
            [i16::MIN, 0, 16_384, i16::MAX].map(sample),
            [-1.0, 0.0, 0.5, 32767.0 / 32768.0]
        );
        let vad = vad_config(c"silero.onnx");
        assert_eq!(
            (vad.sample_rate, vad.num_threads, vad.debug),
            (16_000, 1, 0)
        );
        assert_eq!((vad.silero.threshold, vad.silero.window_size), (0.5, 512));
        assert_eq!(vad.silero.min_silence_duration, 0.032);
        assert_eq!(vad.silero.min_speech_duration, 0.032);
        assert_eq!(vad.silero.max_speech_duration, 5.0);
        assert!(vad.ten.model.is_null());
        let files = Paths {
            transducer: [c"encoder", c"decoder", c"joiner"].map(CStr::to_owned),
            tokens: c"tokens.txt".to_owned(),
            model_type: None,
        };
        assert!(files.config().model.model_type.is_null());
        let files = Paths {
            model_type: Some(c"zipformer2"),
            ..files
        };
        let cfg = files.config();
        assert_eq!(cfg.model.tokens, files.tokens.as_ptr());
        assert_eq!(
            cfg.model.transducer,
            files.transducer.each_ref().map(|p| p.as_ptr())
        );
        assert_eq!(
            (cfg.sample_rate, cfg.feature_dim, cfg.model.num_threads),
            (16_000, 80, 1)
        );
        assert_eq!(cfg.enable_endpoint, 0);
        assert!(cfg.hotwords_file.is_null());
        // SAFETY: Each pointer was just assigned a static C string above.
        unsafe {
            assert_eq!(CStr::from_ptr(cfg.decoding_method), c"greedy_search");
            assert_eq!(CStr::from_ptr(cfg.model.provider), c"cpu");
            assert_eq!(CStr::from_ptr(cfg.model.modeling_unit), c"cjkchar");
            assert_eq!(CStr::from_ptr(cfg.model.model_type), c"zipformer2");
        }
        assert_eq!((LEAD, TAIL), (8_000, 7_680));
    }

    #[test]
    fn select_int8_first_then_lexical_first_per_component() {
        let names = [
            "encoder-1.onnx",
            "encoder-3.int8.onnx",
            "encoder-2.int8.onnx",
            "decoder-z.onnx",
            "Decoder-a.ONNX",
            "decoder.int8.onnx.tmp",
            "not-encoder.int8.onnx",
            "joiner.onnx",
            "joiner.INT8.ONNX",
        ];
        for reverse in [false, true] {
            let mut models = Models::default();
            let mut files = names;
            if reverse {
                files.reverse();
            }
            for name in files {
                models.consider(name.into());
            }
            let chosen = models.0.map(|file| file.unwrap().2);
            assert_eq!(
                chosen,
                ["encoder-2.int8.onnx", "Decoder-a.ONNX", "joiner.INT8.ONNX"].map(PathBuf::from)
            );
        }
    }

    #[test]
    fn drains_only_ready_work_and_stops_on_invalid_or_stalled_queues() {
        assert_eq!(drain(|| flag(0), || panic!("empty queue")), Some(false));
        assert_eq!(drain(|| flag(-1), || panic!("invalid status")), None);
        for n in [1, 3, MAX_DRAIN, MAX_DRAIN + 1] {
            let steps = Cell::new(0);
            let result = drain(|| Some(steps.get() < n), || steps.set(steps.get() + 1));
            assert_eq!(result, (n <= MAX_DRAIN).then_some(true));
            assert_eq!(steps.get(), n.min(MAX_DRAIN));
        }
    }

    #[test]
    #[ignore = "requires explicit VAYUN_TEST_SPEECH_DLL and VAYUN_TEST_VAD_MODEL"]
    fn a_reset_detector_hears_exactly_what_a_new_one_hears() {
        let path = |key: &str| {
            PathBuf::from(std::env::var_os(key).expect("explicit model test path required"))
        };
        let runtime = Runtime::open(&path("VAYUN_TEST_SPEECH_DLL")).unwrap();
        let open = || Vad::new(&runtime, &path("VAYUN_TEST_VAD_MODEL")).unwrap();
        // A buzz with the overtones of a voice, coming and going, with a little noise. Nobody's voice is in it.
        let mut noise = 1_u32;
        let mut buzz = |pauses: bool| -> Vec<[i16; 320]> {
            let block = |block: usize| {
                std::array::from_fn(|i| {
                    let t = (block * 320 + i) as f32 / RATE as f32;
                    noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let hiss = (noise >> 16) as f32 / 65_536.0 - 0.5;
                    let pitch = 120.0 + 20.0 * (t * 3.0).sin();
                    let voice: f32 = (1..20)
                        .map(|k| (t * pitch * k as f32 * std::f32::consts::TAU).sin() / k as f32)
                        .sum();
                    let on = if !pauses || (block / 40) % 2 == 1 {
                        1.0
                    } else {
                        0.0
                    };
                    ((voice * on * (1.0 + (t * 25.0).sin()) * 0.2 + hiss * 0.02) * 20_000.0) as i16
                })
            };
            (0..400).map(block).collect()
        };
        let sound = buzz(true);
        // After 5 seconds without a pause the detector looks for the end of a voice with other limits.
        let endless = buzz(false);
        let hears = |vad: &mut Vad| -> Vec<bool> {
            sound.iter().map(|pcm| vad.voiced(pcm).unwrap()).collect()
        };
        let fresh = hears(&mut open());
        assert!(fresh.contains(&true) && fresh.contains(&false));
        let mut used = open();
        // Cut off in silence, in speech, and with part of a window waiting.
        for cut in [0, 1, 39, 61, 62, 63, 150, 400] {
            for pcm in &sound[..cut] {
                used.voiced(pcm).unwrap();
            }
            used.reset().unwrap();
            assert_eq!(hears(&mut used), fresh, "after {cut} blocks");
            used.reset().unwrap();
        }
        let heard = endless.iter().filter(|pcm| used.voiced(pcm).unwrap());
        assert!(heard.count() > 5 * 50, "more than 5 seconds of voice");
        used.reset().unwrap();
        assert_eq!(hears(&mut used), fresh, "after a voice without a pause");
    }

    #[test]
    #[ignore = "requires explicit VAYUN_TEST_SPEECH_DLL, VAYUN_TEST_VAD_MODEL, VAYUN_TEST_VOICE_MODEL and resource guard"]
    fn pinned_models_can_process_synthetic_silence_and_restart() {
        let path = |key: &str| {
            PathBuf::from(std::env::var_os(key).expect("explicit model test path required"))
        };
        let runtime = Runtime::open(&path("VAYUN_TEST_SPEECH_DLL")).unwrap();
        let mut vad = Vad::new(&runtime, &path("VAYUN_TEST_VAD_MODEL")).unwrap();
        for _ in 0..50 {
            assert_eq!(vad.voiced(&[0; 320]), Some(false));
        }
        let mut speech = Spotter::new(&runtime, &path("VAYUN_TEST_VOICE_MODEL")).unwrap();
        // One library for both, for as long as one of them lives.
        let held = Rc::downgrade(&runtime.0);
        drop(runtime);
        assert_eq!(held.strong_count(), 2);
        drop(vad);
        assert_eq!(speech.finish(), Some(""));
        speech.begin().unwrap();
        speech.begin().unwrap();
        assert_eq!(speech.accept(&[]), Some(""));
        assert_eq!(speech.accept(&[0; 320]), Some(""));
        assert_eq!(speech.finish(), Some(""));
        assert_eq!(speech.finish(), Some(""));
        drop(speech);
        assert_eq!(held.strong_count(), 0, "unloaded with its last user");
    }
}

#[cfg(test)]
mod lifecycle;
