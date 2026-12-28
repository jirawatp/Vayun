use super::*;
use crate::settings::VoicePictures;
use vayun_realtime::voice::gemini as live;

const SOURCE: VoiceSource = VoiceSource::Gemini;

struct Empty;

impl KeyVault for Empty {
    fn get(&self, variable: &str) -> Option<String> {
        assert_eq!(variable, "GEMINI_API_KEY");
        None
    }

    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        panic!("readiness never stores a credential")
    }
}

fn configured(name: &str) -> Option<String> {
    if name == live::MODEL_VARIABLE {
        return None;
    }
    assert_eq!(name, "GEMINI_API_KEY");
    Some("g".repeat(8))
}

#[test]
fn gemini_needs_its_own_voice_credential_and_explicit_selection() {
    let profile = selected(SOURCE);
    assert!(available(SOURCE));
    for missing in [None, Some(String::new()), Some(" ".repeat(8)), Some("\r".repeat(8))] {
        let lookup = |name: &str| {
            if name == live::MODEL_VARIABLE {
                return None;
            }
            assert_eq!(name, "GEMINI_API_KEY");
            missing.clone()
        };
        let status = key(SOURCE, &profile, &lookup, &Empty).unwrap();
        assert_eq!(status.state, KeyState::Missing);
        assert_eq!(status.variables, ["GEMINI_API_KEY"]);
        assert_eq!(check_open(|| profile.clone(), &lookup, &Empty, || panic!()), Ok(None));
    }
    let other = selected(VoiceSource::OpenAi);
    assert_eq!(key(SOURCE, &other, &configured, &Empty).unwrap().state, KeyState::Found);
    let status = key(SOURCE, &profile, &configured, &Empty).unwrap();
    assert_eq!(status.state, KeyState::Ready);
    assert_eq!(status.audio_only_blocked, Some(false));
    assert_eq!(
        check_open(|| profile.clone(), &configured, &Empty, ready),
        Ok(Some(SOURCE))
    );
    let private = Settings {
        private_mode: true,
        ..profile.clone()
    };
    assert!(key(SOURCE, &private, &|_| panic!(), &Empty).is_err());
    for barred in [
        private,
        Settings {
            voice_on: Some(false),
            ..profile.clone()
        },
        Settings {
            voice_on: None,
            ..profile.clone()
        },
        Settings {
            voice_approvals: true,
            ..profile.clone()
        },
        Settings {
            model: ModelRef::demo(),
            ..profile.clone()
        },
    ] {
        assert_eq!(
            check_open(|| barred.clone(), &|_| panic!(), &Empty, || panic!()),
            Ok(None)
        );
    }
}

#[test]
fn unpriced_gemini_voice_is_refused_before_key_lookup_and_rechecked_before_opening() {
    let saved = Cell::new(true);
    let lookup = |name: &str| {
        if name == live::MODEL_VARIABLE {
            return Some(if saved.get() { "unpriced-override" } else { live::MODEL }.into());
        }
        assert!(!saved.get(), "unpriced voices must not look up a credential");
        configured(name)
    };
    let error = key(SOURCE, &selected(SOURCE), &lookup, &Empty).err().unwrap();
    assert!(error.contains("VAYUN_LIVE_MODEL") && !error.contains("unpriced-override"));
    assert_eq!(check_open(|| selected(SOURCE), &lookup, &Empty, || panic!()), Ok(None));
    saved.set(false);
    assert_eq!(
        check_open(
            || selected(SOURCE),
            &lookup,
            &Empty,
            || {
                saved.set(true);
                ready()
            }
        ),
        Ok(None)
    );
    assert!(saved.get());
}

#[test]
fn gemini_stays_audio_only_when_voice_options_change_during_the_detector_check() {
    let original = selected(SOURCE);
    for change in 0..7 {
        let mut other = original.clone();
        match change {
            0 => other.voice_source = Some(VoiceSource::Qwen),
            1 => other.voice_source = Some(VoiceSource::OpenAi),
            2 => other.private_mode = true,
            3 => other.voice_approvals = true,
            4 => other.voice_on = Some(false),
            _ => {
                other.voice_pictures.insert(
                    SOURCE,
                    VoicePictures {
                        task: change == 5,
                        idle: change == 6,
                    },
                );
                let status = key(SOURCE, &other, &configured, &Empty).unwrap();
                assert_eq!(status.audio_only_blocked, Some(true));
                assert_eq!(
                    check_open(|| other.clone(), &|_| panic!(), &Empty, || panic!()),
                    Ok(None)
                );
            }
        }
        let saved = Cell::new(false);
        let settings = || if saved.get() { other.clone() } else { original.clone() };
        let lookup = |name: &str| {
            assert!(!saved.get(), "changed settings require a new start");
            configured(name)
        };
        assert_eq!(
            check_open(settings, &lookup, &Empty, || {
                saved.set(true);
                ready()
            }),
            Ok(None)
        );
        assert!(saved.get());
    }
}
