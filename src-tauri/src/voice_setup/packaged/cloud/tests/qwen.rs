use super::*;
use crate::brain::NEEDS;
use crate::settings::VoicePictures;

const SOURCE: VoiceSource = VoiceSource::Qwen;

fn configured(name: &str) -> Option<String> {
    match name {
        "DASHSCOPE_API_KEY" => Some("q".repeat(8)),
        "DASHSCOPE_REGION" => Some("ap-southeast-1".into()),
        "DASHSCOPE_WORKSPACE_ID" => Some("test-workspace".into()),
        _ => panic!("unexpected credential lookup"),
    }
}

struct Empty;

impl KeyVault for Empty {
    fn get(&self, name: &str) -> Option<String> {
        assert!(NEEDS.contains(&name));
        None
    }

    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        unreachable!()
    }
}

#[test]
fn qwen_readiness_reports_names_only_and_requires_selection_and_a_working_detector() {
    assert!(available(SOURCE));
    let other = selected(VoiceSource::OpenAi);
    let preview = key(SOURCE, &other, &configured, &Empty).unwrap();
    assert_eq!(preview.state, KeyState::Found);
    assert_eq!(preview.variables, NEEDS);
    assert_eq!(preview.audio_only_blocked, Some(false));
    let public = serde_json::to_string(&preview).unwrap();
    assert!(!public.contains(&"q".repeat(8)));
    assert!(!public.contains("test-workspace"));
    assert!(!public.contains("ap-southeast-1"));
    let on = || selected(SOURCE);
    assert_eq!(key(SOURCE, &on(), &configured, &Empty).unwrap().state, KeyState::Ready);
    assert_eq!(check_open(on, &configured, &Empty, ready), Ok(Some(SOURCE)));
    let missing = || {
        Ok(Models {
            missing_bytes: super::super::super::VAD_BYTES,
            problem: None,
        })
    };
    assert_eq!(check_open(on, &configured, &Empty, missing), Ok(None));
    let broken = || {
        Ok(Models {
            missing_bytes: 0,
            problem: Some("Unavailable".into()),
        })
    };
    assert_eq!(check_open(on, &configured, &Empty, broken), Ok(None));
}

#[test]
fn qwen_rejects_missing_or_malformed_settings_before_checking_the_detector() {
    let on = || selected(SOURCE);
    let [api, region, workspace] = NEEDS;
    for (variable, invalid) in [
        (api, None),
        (api, Some("x".repeat(7))),
        (api, Some(" ".repeat(12))),
        (region, None),
        (region, Some("us-east-1".into())),
        (workspace, None),
        (workspace, Some("name.with.dots".into())),
        (workspace, Some("bad/route".into())),
        (workspace, Some("a".repeat(64))),
    ] {
        let lookup = |name: &str| {
            if name == variable {
                invalid.clone()
            } else {
                configured(name)
            }
        };
        let status = key(SOURCE, &on(), &lookup, &Empty).unwrap();
        assert_eq!(status.variables, [variable]);
        assert_eq!(status.state, KeyState::Missing);
        assert_eq!(check_open(on, &lookup, &Empty, || panic!()), Ok(None));
    }
    assert_eq!(key(SOURCE, &on(), &|_| None, &Empty).unwrap().variables, NEEDS);
}

#[test]
fn changing_between_supported_providers_cancels_before_reading_the_other_key() {
    for (from, to) in [(VoiceSource::OpenAi, SOURCE), (SOURCE, VoiceSource::OpenAi)] {
        let changed = Cell::new(false);
        let settings = || selected(if changed.get() { to } else { from });
        let lookup = |name: &str| {
            assert!(!changed.get());
            if from == SOURCE {
                configured(name)
            } else {
                present(name)
            }
        };
        let switch = || {
            changed.set(true);
            ready()
        };
        assert_eq!(check_open(settings, &lookup, &Empty, switch), Ok(None));
        assert!(changed.get());
    }
}

#[test]
fn qwen_requires_audio_only_consent_before_and_after_local_checks() {
    let on = || selected(SOURCE);
    let mut task = on();
    task.voice_pictures.insert(
        SOURCE,
        VoicePictures {
            task: true,
            idle: false,
        },
    );
    let mut idle = on();
    idle.voice_pictures.insert(
        SOURCE,
        VoicePictures {
            task: false,
            idle: true,
        },
    );
    let private = Settings {
        private_mode: true,
        ..on()
    };
    let demo = Settings {
        model: ModelRef::demo(),
        ..on()
    };
    assert!(key(SOURCE, &private, &|_| panic!(), &Empty).is_err());
    assert!(key(SOURCE, &demo, &|_| panic!(), &Empty).unwrap().demo);
    for disabled in [
        task,
        idle,
        private,
        demo,
        Settings {
            voice_approvals: true,
            ..on()
        },
        Settings {
            voice_on: Some(false),
            ..on()
        },
        Settings { voice_on: None, ..on() },
    ] {
        assert_eq!(
            check_open(|| disabled.clone(), &|_| panic!(), &Empty, || panic!()),
            Ok(None)
        );
        let changed = Cell::new(false);
        let settings = || if changed.get() { disabled.clone() } else { on() };
        let switch = || {
            changed.set(true);
            ready()
        };
        assert_eq!(check_open(settings, &configured, &Empty, switch), Ok(None));
        assert!(changed.get());
    }
}

#[test]
fn the_checklist_can_select_a_provider_while_its_saved_options_block_start() {
    for (source, other) in [(SOURCE, VoiceSource::OpenAi), (VoiceSource::OpenAi, SOURCE)] {
        let lookup = |name: &str| {
            if source == SOURCE {
                configured(name)
            } else {
                present(name)
            }
        };
        let mut settings = selected(other);
        let pictures = VoicePictures { task: true, idle: true };
        settings.voice_pictures.insert(other, pictures);
        let status = key(source, &settings, &lookup, &Empty).unwrap();
        assert_eq!(status.audio_only_blocked, Some(false));
        settings.voice_pictures.insert(
            source,
            VoicePictures {
                task: true,
                idle: false,
            },
        );
        let status = key(source, &settings, &lookup, &Empty).unwrap();
        assert_eq!(status.state, KeyState::Found);
        assert_eq!(status.audio_only_blocked, Some(true));
        settings.voice_source = Some(source);
        settings.voice_pictures.remove(&source);
        settings.voice_approvals = true;
        let status = key(source, &settings, &lookup, &Empty).unwrap();
        assert_eq!(status.state, KeyState::Ready);
        assert_eq!(serde_json::to_value(&status).unwrap()["audioOnlyBlocked"], true);
    }
}
