//! Exercise the streaming wrapper without invoking a real recognizer.
//! The library is pinned as in a packaged process. Every function pointer
//! that could see the fake handles belongs to this module.
use super::*;
use std::cell::{Cell, RefCell};

thread_local! {
    static INPUTS: RefCell<Vec<(i32,i32,f32)>> = const {RefCell::new(Vec::new())};
    static READY: Cell<bool> = const {Cell::new(false)};
    static INVALID: Cell<bool> = const {Cell::new(false)};
    static RELEASED: Cell<usize> = const {Cell::new(0)};
    static CLOSED: Cell<usize> = const {Cell::new(0)};
    static DESTROYED: Cell<usize> = const {Cell::new(0)};
}

unsafe extern "C" fn create(_: *const RecognizerConfig) -> *const Recognizer {
    ptr::dangling()
}
unsafe extern "C" fn destroy(_: *const Recognizer) {
    DESTROYED.set(DESTROYED.get() + 1);
}
unsafe extern "C" fn stream(_: *const Recognizer) -> *const Stream {
    ptr::dangling()
}
unsafe extern "C" fn close(_: *const Stream) {
    CLOSED.set(CLOSED.get() + 1);
}
unsafe extern "C" fn accept(_: *const Stream, rate: i32, pcm: *const f32, size: i32) {
    // SAFETY: the wrapper passes a nonempty initialized slice for each block.
    let value = if !pcm.is_null() && size > 0 {
        unsafe { *pcm }
    } else {
        f32::NAN
    };
    INPUTS.with_borrow_mut(|items| items.push((rate, size, value)));
    READY.set(true);
}
unsafe extern "C" fn finish(_: *const Stream) {}
unsafe extern "C" fn ready(_: *const Recognizer, _: *const Stream) -> i32 {
    READY.get().into()
}
unsafe extern "C" fn decode(_: *const Recognizer, _: *const Stream) {
    READY.set(false);
}
unsafe extern "C" fn result(_: *const Recognizer, _: *const Stream) -> *const Recognition {
    // SAFETY: all fields are nullable pointers and integer counters.
    let mut output: Recognition = unsafe { std::mem::zeroed() };
    output.text = if INVALID.get() {
        c"\xff".as_ptr()
    } else {
        c" wait ".as_ptr()
    };
    Box::into_raw(Box::new(output))
}
unsafe extern "C" fn release(value: *const Recognition) {
    // SAFETY: each result comes from Box::into_raw immediately above.
    drop(unsafe { Box::from_raw(value.cast_mut()) });
    RELEASED.set(RELEASED.get() + 1);
}

#[test]
#[ignore = "requires a staged Windows C API library, no models"]
fn synthetic_stream_owns_and_releases_each_result_and_session() {
    let path = PathBuf::from(std::env::var_os("VAYUN_TEST_SPEECH_DLL").unwrap());
    let runtime = Runtime::open(&path).unwrap();
    assert!(VadApi::load(&runtime.0).is_some() && AsrApi::load(&runtime.0).is_some());
    let mut spotter = Spotter {
        api: AsrApi {
            create,
            destroy,
            stream,
            close,
            accept,
            finish,
            ready,
            decode,
            result,
            release,
        },
        handle: ptr::dangling(),
        stream: ptr::null(),
        text: String::new(),
        samples: vec![],
        _paths: Paths {
            transducer: [c"encoder", c"decoder", c"joiner"].map(CStr::to_owned),
            tokens: c"tokens".to_owned(),
            model_type: None,
        },
        _runtime: runtime,
    };
    assert_eq!(spotter.finish(), Some(""));
    spotter.begin().unwrap();
    assert_eq!(spotter.accept(&[i16::MIN; 16001]), Some("wait"));
    assert!(spotter.samples.iter().all(|s| *s == 0.0));
    assert_eq!(spotter.finish(), Some("wait"));
    assert_eq!(
        INPUTS.take(),
        [
            (16000, 8000, 0.0),
            (16000, 16000, -1.0),
            (16000, 1, -1.0),
            (16000, 7680, 0.0)
        ]
    );
    assert_eq!((CLOSED.get(), RELEASED.get()), (1, 3));
    spotter.begin().unwrap();
    spotter.begin().unwrap(); // replacing an unfinished utterance
    INVALID.set(true);
    assert!(spotter.accept(&[1]).is_none());
    assert_eq!(spotter.finish(), Some(""));
    assert_eq!((CLOSED.get(), RELEASED.get()), (3, 4));
    INVALID.set(false);
    spotter.begin().unwrap();
    drop(spotter);
    assert_eq!((CLOSED.get(), DESTROYED.get()), (4, 1));
}
