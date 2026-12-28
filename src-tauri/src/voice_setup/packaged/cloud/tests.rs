use super::*;
use crate::model_ref::ModelRef;
#[cfg(target_arch = "x86_64")]
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(target_arch = "x86_64")]
mod gemini;
#[cfg(target_arch = "x86_64")]
mod qwen;
#[cfg(target_arch = "x86_64")]
mod router;

#[derive(Default)]
struct Lookup {
    reads: AtomicUsize,
    saved: bool,
}

impl KeyVault for Lookup {
    fn get(&self, variable: &str) -> Option<String> {
        assert_eq!(variable, "OPENAI_API_KEY");
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.saved.then(|| "v".repeat(8))
    }

    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        unreachable!()
    }
}

fn selected(source: VoiceSource) -> Settings {
    Settings {
        model: ModelRef::parse("ollama/example").unwrap(),
        voice_source: Some(source),
        voice_on: Some(true),
        ..Settings::default()
    }
}

#[cfg(target_arch = "x86_64")]
fn present(name: &str) -> Option<String> {
    assert_eq!(name, "OPENAI_API_KEY");
    Some("p".repeat(8))
}

#[cfg(target_arch = "x86_64")]
fn ready() -> Result<Models, String> {
    Ok(Models {
        missing_bytes: 0,
        problem: None,
    })
}

#[test]
fn other_sources_cannot_advertise_realtime_or_consult_credentials() {
    let vault = Lookup::default();
    for source in [
        VoiceSource::Dictation,
        VoiceSource::Gemini,
        VoiceSource::OpenRouter,
        VoiceSource::Qwen,
        VoiceSource::OpenAi,
    ] {
        if cfg!(target_arch = "x86_64") && source != VoiceSource::Dictation {
            assert!(available(source));
            continue;
        }
        assert!(!available(source));
        assert!(key(source, &selected(source), &|_| panic!(), &vault).is_err());
        assert_eq!(
            check_open(|| selected(source), &|_| panic!(), &vault, || panic!()),
            Ok(None)
        );
        if source != VoiceSource::Dictation {
            let dir = std::path::Path::new("unused");
            let status = setup::models_for(dir, Some(source)).unwrap();
            assert_eq!(status.problem.as_deref(), Some(CLOUD_UNAVAILABLE));
            assert_eq!(
                setup::download_for(dir, Some(source), |_| panic!()).unwrap_err(),
                CLOUD_UNAVAILABLE
            );
        }
    }
    assert_eq!(vault.reads.load(Ordering::Relaxed), 0);
}

#[cfg(target_arch = "x86_64")]
#[test]
fn a_realtime_preview_needs_the_speech_runtime_and_silero_but_never_probes_the_recognizer() {
    use super::super::{Layout, ASR, BROKEN_SPEECH, VAD, VAD_BYTES};
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let installed = Layout::detector(dir, |name| match name {
        "USERPROFILE" => Some(dir.into()),
        "VAYUN_VOICE_MODEL" => panic!("the recognizer is unrelated to OpenAI Realtime"),
        _ => None,
    })
    .unwrap();
    assert_eq!(
        installed.session_status(|| panic!()).problem.as_deref(),
        Some(BROKEN_SPEECH)
    );
    // Simulate a packaged adapter without creating or loading any DLL.
    let layout = Layout {
        packages: None,
        ..installed
    };
    let cache = layout.folder();
    fs::create_dir_all(cache.join(ASR)).unwrap();
    fs::write(cache.join(ASR).join("tokens.txt"), b"partial").unwrap();
    let missing = layout.session_status(|| panic!());
    assert_eq!(missing.missing_bytes, VAD_BYTES);
    assert_eq!(missing.problem, None);
    fs::write(cache.join(VAD), b"fixture").unwrap();
    assert!(layout.session_status(|| false).problem.is_some());
    let source = VoiceSource::OpenAi;
    assert_eq!(
        check_open(
            || selected(source),
            &present,
            &Lookup::default(),
            || Ok(layout.session_status(|| true))
        ),
        Ok(Some(source))
    );
    let mut overridden = layout;
    overridden.overrides[1] = Some(dir.join("missing-vad"));
    let invalid = overridden.session_status(|| panic!());
    assert!(invalid.problem.unwrap().starts_with("VAYUN_VAD_MODEL "));
}

#[cfg(target_arch = "x86_64")]
#[test]
fn key_status_uses_the_existing_openai_slot_and_never_selects_voice() {
    let vault = Lookup::default();
    let source = VoiceSource::OpenAi;
    let off = selected(VoiceSource::Dictation);
    let status = key(source, &off, &present, &vault).unwrap();
    assert_eq!(status.state, KeyState::Found);
    assert_eq!(status.variables, ["OPENAI_API_KEY"]);
    assert!(!serde_json::to_string(&status).unwrap().contains(&"p".repeat(8)));
    assert_eq!(
        key(source, &selected(source), &present, &vault).unwrap().state,
        KeyState::Ready
    );
    assert_eq!(
        key(source, &selected(source), &|_| None, &vault).unwrap().state,
        KeyState::Missing
    );
    assert_eq!(vault.reads.load(Ordering::Relaxed), 1);
    let saved = Lookup {
        saved: true,
        ..Lookup::default()
    };
    let stored = key(source, &selected(source), &|_| None, &saved).unwrap();
    assert_eq!(stored.state, KeyState::Ready);
    assert!(!serde_json::to_string(&stored).unwrap().contains(&"v".repeat(8)));
    assert_eq!(
        check_open(|| selected(source), &|_| None, &saved, ready),
        Ok(Some(source))
    );
    assert_eq!(saved.reads.load(Ordering::Relaxed), 3);
    for invalid in ["x".repeat(7), " ".repeat(8), "x".repeat(513)] {
        let read = |_: &str| Some(invalid.clone());
        assert_eq!(
            key(source, &selected(source), &read, &vault).unwrap().state,
            KeyState::Missing
        );
        assert_eq!(check_open(|| selected(source), &read, &vault, || panic!()), Ok(None));
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn explicit_choice_and_consent_and_all_local_checks_are_required_on_open() {
    let vault = Lookup::default();
    let source = VoiceSource::OpenAi;
    let on = || selected(source);
    let private = Settings {
        private_mode: true,
        ..on()
    };
    let demo = Settings {
        model: ModelRef::demo(),
        ..on()
    };
    assert!(key(source, &private, &|_| panic!(), &vault).is_err());
    assert!(key(source, &demo, &|_| panic!(), &vault).unwrap().demo);
    for disabled in [
        private,
        demo,
        Settings {
            voice_on: Some(false),
            ..on()
        },
    ] {
        assert_eq!(
            check_open(|| disabled.clone(), &|_| panic!(), &vault, || panic!()),
            Ok(None)
        );
    }
    assert_eq!(vault.reads.load(Ordering::Relaxed), 0);
    assert_eq!(check_open(on, &|_| None, &vault, || panic!()), Ok(None));
    assert_eq!(check_open(on, &present, &vault, ready), Ok(Some(source)));
    for status in [
        Models {
            missing_bytes: super::super::ASR_BYTES,
            problem: None,
        },
        Models {
            missing_bytes: super::super::VAD_BYTES,
            problem: None,
        },
        Models {
            missing_bytes: 0,
            problem: Some(super::super::BROKEN_SPEECH.into()),
        },
    ] {
        assert_eq!(check_open(on, &present, &vault, || Ok(status)), Ok(None));
    }
    let changed = Cell::new(false);
    let after = || {
        if changed.get() {
            selected(VoiceSource::Gemini)
        } else {
            on()
        }
    };
    let switch = || {
        changed.set(true);
        ready()
    };
    assert_eq!(check_open(after, &present, &vault, switch), Ok(None));
}

#[cfg(target_arch = "x86_64")]
#[test]
fn auto_start_refuses_screen_or_approval_requests_before_lookup_and_after_the_file_check() {
    use crate::settings::VoicePictures;
    let source = VoiceSource::OpenAi;
    let vault = Lookup::default();
    let mut settings = selected(source);
    settings
        .voice_pictures
        .insert(VoiceSource::Gemini, VoicePictures { task: true, idle: true });
    assert_eq!(
        check_open(|| settings.clone(), &present, &vault, ready),
        Ok(Some(source))
    );
    for (task, idle, approvals) in [(false, false, true), (true, false, false), (false, true, false)] {
        settings.voice_pictures.insert(source, VoicePictures { task, idle });
        settings.voice_approvals = approvals;
        assert_eq!(
            check_open(|| settings.clone(), &|_| panic!(), &vault, || panic!()),
            Ok(None)
        );
        let changed = Cell::new(false);
        let read = || {
            if changed.get() {
                settings.clone()
            } else {
                selected(source)
            }
        };
        let mark = || {
            changed.set(true);
            ready()
        };
        assert_eq!(check_open(read, &present, &vault, mark), Ok(None));
    }
    assert_eq!(vault.reads.load(Ordering::Relaxed), 0);
}

#[cfg(target_arch = "x86_64")]
#[test]
fn the_local_detector_and_pause_word_models_must_pass_the_workers_checks() {
    use super::super::{Layout, ASR, VAD};
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let layout = Layout::paths(root, |k| (k == "USERPROFILE").then(|| root.into()), None).unwrap();
    let source = VoiceSource::OpenAi;
    let check = |files: &Layout, ready: fn() -> bool| {
        check_open(
            || selected(source),
            &present,
            &Lookup::default(),
            || Ok(files.session_status(ready)),
        )
        .unwrap()
    };
    let asr = layout.folder().join(ASR);
    fs::create_dir_all(&asr).unwrap();
    fs::write(layout.folder().join(VAD), b"vad").unwrap();
    assert_eq!(check(&layout, || panic!()), None);
    for part in ["tokens.txt", "encoder.onnx", "decoder.onnx", "joiner.onnx"] {
        fs::write(asr.join(part), b"fixture").unwrap();
    }
    assert_eq!(check(&layout, || false), None);
    assert_eq!(check(&layout, || true), Some(source));
    let broken = Layout::new(root, |k| (k == "USERPROFILE").then(|| root.into())).unwrap();
    assert_eq!(check(&broken, || panic!()), None);
    fs::remove_file(layout.folder().join(VAD)).unwrap();
    assert_eq!(check(&layout, || panic!()), None);
}
