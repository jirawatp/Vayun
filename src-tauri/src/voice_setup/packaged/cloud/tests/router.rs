use super::*;
use crate::settings::VoicePictures;

const SOURCE: VoiceSource = VoiceSource::OpenRouter;

struct Empty;

impl KeyVault for Empty {
    fn get(&self, variable: &str) -> Option<String> {
        assert_eq!(variable, "OPENROUTER_API_KEY");
        None
    }

    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        panic!("no credential changes")
    }
}

fn configured(name: &str) -> Option<String> {
    assert_eq!(name, "OPENROUTER_API_KEY");
    Some("r".repeat(8))
}

#[test]
fn openrouter_voice_requires_its_own_key_even_when_openai_is_ready() {
    let profile = selected(SOURCE);
    assert!(available(SOURCE));
    let openai_only = |name: &str| (name == "OPENAI_API_KEY").then(|| "p".repeat(8));
    let absent = key(SOURCE, &profile, &openai_only, &Empty).unwrap();
    assert_eq!(absent.state, KeyState::Missing);
    assert_eq!(absent.variables, ["OPENROUTER_API_KEY"]);
    assert_eq!(
        check_open(|| profile.clone(), &openai_only, &Empty, || panic!()),
        Ok(None)
    );
    assert_eq!(
        key(SOURCE, &selected(VoiceSource::OpenAi), &configured, &Empty)
            .unwrap()
            .state,
        KeyState::Found
    );
    let status = key(SOURCE, &profile, &configured, &Empty).unwrap();
    assert_eq!(status.state, KeyState::Ready);
    assert_eq!(status.audio_only_blocked, Some(false));
    assert_eq!(
        check_open(|| profile.clone(), &configured, &Empty, ready),
        Ok(Some(SOURCE))
    );
}

#[test]
fn openrouter_refuses_a_changed_provider_or_permission_before_audio() {
    let initial = selected(SOURCE);
    for change in 0..7 {
        let mut after = initial.clone();
        match change {
            0 => after.voice_source = Some(VoiceSource::OpenAi),
            1 => after.private_mode = true,
            2 => after.voice_on = Some(false),
            3 => after.voice_approvals = true,
            4 => after.model = ModelRef::demo(),
            _ => {
                after.voice_pictures.insert(
                    SOURCE,
                    VoicePictures {
                        task: change == 5,
                        idle: change == 6,
                    },
                );
                assert_eq!(
                    key(SOURCE, &after, &configured, &Empty).unwrap().audio_only_blocked,
                    Some(true)
                );
            }
        }
        if change != 0 {
            assert_eq!(
                check_open(|| after.clone(), &|_| panic!(), &Empty, || panic!()),
                Ok(None)
            );
        }
        let changed = Cell::new(false);
        let settings = || if changed.get() { after.clone() } else { initial.clone() };
        let lookup = |name: &str| {
            assert!(!changed.get());
            configured(name)
        };
        assert_eq!(
            check_open(settings, &lookup, &Empty, || {
                changed.set(true);
                ready()
            }),
            Ok(None)
        );
        assert!(changed.get());
    }
}
