//! What cloud voice needs: which keys the bridge gets, what is missing, and how the models' download ends.

use vayun_lib::brain;
use vayun_lib::keys::KeyVault;
use vayun_lib::model_ref::ModelRef;
use vayun_lib::settings::{Settings, VoiceSource};
use vayun_lib::voice_setup::{credentials, in_use, key, on_open, KeyState, Models, NO_ANSWER};
#[cfg(unix)]
use vayun_lib::voice_setup::{download, models};
use std::sync::Mutex;

struct Vault(&'static [&'static str]);

impl KeyVault for Vault {
    fn get(&self, variable: &str) -> Option<String> {
        self.0.contains(&variable).then(|| "kept".into())
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        unreachable!("nothing here stores a key")
    }
}

fn picked(voice_source: VoiceSource) -> Settings {
    Settings {
        model: ModelRef::parse("ollama/example").unwrap(),
        voice_source: Some(voice_source),
        ..Settings::default()
    }
}

fn state(source: VoiceSource, settings: &Settings, shell: &dyn Fn(&str) -> Option<String>) -> (KeyState, Vec<&'static str>) {
    let found = key(source, settings, shell, &Vault(&[]));
    (found.state, found.variables)
}

fn everything(_: &str) -> Option<String> {
    Some("set".into())
}

fn nothing(_: &str) -> Option<String> {
    None
}

#[test]
fn only_the_picked_voices_variables_reach_the_bridge() {
    let given = |settings: &Settings| {
        let env = credentials(settings, &everything, &Vault(&[]));
        env.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
    };
    assert!(given(&picked(VoiceSource::Dictation)).is_empty());
    assert_eq!(given(&picked(VoiceSource::Gemini)), ["GEMINI_API_KEY"]);
    assert_eq!(given(&picked(VoiceSource::OpenAi)), ["OPENAI_API_KEY"]);
    assert_eq!(given(&picked(VoiceSource::OpenRouter)), ["OPENROUTER_API_KEY"]);
    assert_eq!(given(&picked(VoiceSource::Qwen)), brain::NEEDS);
    assert!(given(&Settings { private_mode: true, ..picked(VoiceSource::Gemini) }).is_empty());
}

#[test]
fn a_voice_key_kept_in_the_keychain_reaches_the_bridge() {
    let env = credentials(&picked(VoiceSource::Gemini), &nothing, &Vault(&["GEMINI_API_KEY"]));
    assert_eq!(env, [("GEMINI_API_KEY".to_string(), "kept".to_string())]);
}

#[test]
fn a_key_on_this_computer_waits_for_the_person_to_pick_its_voice() {
    let gemini = vec!["GEMINI_API_KEY"];
    let other = picked(VoiceSource::OpenAi);
    assert_eq!(state(VoiceSource::Gemini, &other, &everything), (KeyState::Found, gemini.clone()));
    assert_eq!(state(VoiceSource::Gemini, &picked(VoiceSource::Gemini), &everything), (KeyState::Ready, gemini.clone()));
    assert_eq!(state(VoiceSource::Gemini, &picked(VoiceSource::Gemini), &nothing), (KeyState::Missing, gemini));
}

#[test]
fn the_task_models_key_is_ready_for_the_same_companys_voice_only() {
    let google = ModelRef { provider: "google".into(), model: "m".into() };
    let settings = Settings { model: google, ..Settings::default() };
    assert_eq!(state(VoiceSource::Gemini, &settings, &everything).0, KeyState::Ready);
    assert_eq!(state(VoiceSource::OpenAi, &settings, &everything).0, KeyState::Found);
}

#[test]
fn only_the_variables_that_are_missing_are_named() {
    let region_only = |name: &str| (name == "DASHSCOPE_REGION").then(|| "cn".to_string());
    let missing = vec!["DASHSCOPE_API_KEY", "DASHSCOPE_WORKSPACE_ID"];
    assert_eq!(state(VoiceSource::Qwen, &Settings::default(), &region_only), (KeyState::Missing, missing));
}

#[test]
fn demo_is_named_because_cloud_voice_is_off_in_it() {
    let demo = Settings { model: ModelRef { provider: "demo".into(), model: "demo".into() }, ..Settings::default() };
    assert!(key(VoiceSource::Gemini, &demo, &everything, &Vault(&[])).demo);
    assert!(!key(VoiceSource::Gemini, &picked(VoiceSource::Dictation), &everything, &Vault(&[])).demo);
    assert_eq!(credentials(&Settings { voice_source: Some(VoiceSource::Gemini), ..demo }, &everything, &Vault(&[])), vec![]);
}

/// A bridge folder whose Python prints `lines` when it runs with `arguments` and nothing otherwise, and exits with `code`.
#[cfg(unix)]
fn runtime(arguments: &str, lines: &str, code: i32) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("runtime/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let python = bin.join("python3");
    std::fs::write(&python, format!(
        "#!/bin/sh\n[ \"$*\" = \"-B -s -E -m openskydive_bridge.voice_models{arguments}\" ] && cat <<'END'\n{lines}\nEND\nexit {code}\n"
    )).unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

#[cfg(unix)]
#[test]
fn the_models_answer_is_read_past_other_output() {
    let dir = runtime("", "a warning\n{\"missing_bytes\": 5, \"problem\": null}", 0);
    assert_eq!(models(dir.path()), Ok(Models { missing_bytes: 5, problem: None }));
    assert_eq!(models(runtime("", "a warning", 0).path()), Err(NO_ANSWER.into()));
    assert_eq!(models(tempfile::tempdir().unwrap().path()), Err(NO_ANSWER.into()));
}

#[test]
fn a_file_keeps_the_picked_voice_and_an_unknown_one_reads_as_dictation() {
    let read = |text: &str| serde_json::from_str::<Settings>(text).unwrap();
    assert_eq!(read(r#"{"privateMode":true}"#).voice_source, None);
    assert_eq!(read(r#"{"voiceSource":"dictation"}"#).voice_source, Some(VoiceSource::Dictation));
    let unpicked = serde_json::to_string(&Settings::default()).unwrap();
    assert_eq!(read(&unpicked).voice_source, None);
    let newer = read(r#"{"voiceSource":"someday","privateMode":true}"#);
    assert_eq!((newer.voice_source, newer.private_mode), (Some(VoiceSource::Dictation), true));
    let kept = serde_json::to_string(&picked(VoiceSource::OpenAi)).unwrap();
    assert!(kept.contains(r#""voiceSource":"openai""#));
    assert_eq!(read(&kept).voice_source, Some(VoiceSource::OpenAi));
}

#[test]
fn another_voice_needs_a_new_bridge_to_get_its_key() {
    let gemini = picked(VoiceSource::Gemini);
    assert!(Settings::default().restarts_bridge(&gemini));
    assert!(!gemini.restarts_bridge(&gemini.clone()));
}

#[cfg(unix)]
#[test]
fn a_download_tells_its_progress_and_how_it_ended() {
    let run = |lines: &str, code| {
        let seen = Mutex::new(vec![]);
        let ended = download(runtime(" --download", lines, code).path(), |p| seen.lock().unwrap().push((p.done, p.total)));
        (seen.into_inner().unwrap(), ended)
    };
    assert_eq!(run("{\"done\": 1, \"total\": 2}\n{\"ok\": true}", 0), (vec![(1, 2)], Ok(())));
    let failed = run("{\"done\": 1, \"total\": 2}\n{\"error\": \"disk full\"}", 1);
    assert_eq!(failed, (vec![(1, 2)], Err("Couldn't download the models: disk full".into())));
    let cut = run("{\"done\": 1, \"total\": 2}", 0);
    assert_eq!(cut.1, Err("The download stopped before it finished. Try again.".into()));
}

fn google() -> Settings {
    Settings { model: ModelRef { provider: "google".into(), model: "m".into() }, ..Settings::default() }
}

const PASTED: Vault = Vault(&["GEMINI_API_KEY"]);
const EMPTY: Vault = Vault(&[]);

#[test]
fn a_key_never_selects_a_cloud_voice_or_enables_it() {
    let local = Settings { voice_source: None, ..picked(VoiceSource::Dictation) };
    for settings in [Settings::default(), google(), local] {
        assert_eq!(in_use(&settings), VoiceSource::Dictation);
        assert!(credentials(&settings, &everything, &PASTED).is_empty());
        let start = on_open(|| settings.clone(), &everything, &PASTED, || panic!("no speech model check"));
        assert_eq!(start, Ok(None));
    }
}

#[test]
fn a_picked_voice_stays_whatever_key_there_is() {
    for source in [VoiceSource::Dictation, VoiceSource::OpenAi] {
        assert_eq!(in_use(&picked(source)), source);
    }
}

#[test]
fn an_unpicked_voices_key_stays_in_the_keychain() {
    let settings = Settings { voice_source: None, ..picked(VoiceSource::Dictation) };
    assert_eq!(key(VoiceSource::Gemini, &settings, &nothing, &PASTED).state, KeyState::Found);
    assert!(credentials(&settings, &nothing, &PASTED).is_empty());
}

fn gemini_on() -> Settings {
    Settings { voice_on: Some(true), ..picked(VoiceSource::Gemini) }
}

#[test]
fn gemini_requires_an_explicit_switch_and_its_key_and_models_before_starting_with_the_bar() {
    let there = || Ok(Models { missing_bytes: 0, problem: None });
    let starts = |settings: &Settings, vault: &Vault| on_open(|| settings.clone(), &nothing, vault, there);
    assert_eq!(starts(&Settings::default(), &PASTED), Ok(None));
    assert_eq!(starts(&picked(VoiceSource::Gemini), &PASTED), Ok(None));
    assert_eq!(starts(&gemini_on(), &PASTED), Ok(Some(VoiceSource::Gemini)));
    assert_eq!(starts(&gemini_on(), &EMPTY), Ok(None));
    assert_eq!(starts(&picked(VoiceSource::Dictation), &PASTED), Ok(None));
    assert_eq!(starts(&picked(VoiceSource::OpenAi), &Vault(&["OPENAI_API_KEY"])), Ok(None));
    assert_eq!(starts(&Settings { private_mode: true, ..gemini_on() }, &PASTED), Ok(None));
    assert_eq!(starts(&Settings { model: ModelRef::demo(), ..gemini_on() }, &PASTED), Ok(None));
}

#[test]
fn a_voice_left_on_starts_with_the_bar_and_one_turned_off_does_not() {
    let starts = |settings: &Settings, vault: &Vault| {
        on_open(|| settings.clone(), &nothing, vault, || Ok(Models { missing_bytes: 0, problem: None })).unwrap()
    };
    let left = |on, settings| Settings { voice_on: Some(on), ..settings };
    let keys = Vault(&["GEMINI_API_KEY", "OPENAI_API_KEY", "DASHSCOPE_API_KEY"]);
    assert_eq!(starts(&left(true, picked(VoiceSource::OpenAi)), &keys), Some(VoiceSource::OpenAi));
    assert_eq!(starts(&left(true, picked(VoiceSource::Gemini)), &keys), Some(VoiceSource::Gemini));
    assert_eq!(starts(&left(false, picked(VoiceSource::OpenAi)), &keys), None);
    assert_eq!(starts(&left(false, picked(VoiceSource::Gemini)), &keys), None);
    assert_eq!(starts(&left(true, picked(VoiceSource::Dictation)), &keys), None);
    assert_eq!(starts(&left(true, picked(VoiceSource::Qwen)), &keys), None, "its workspace is missing");
    assert_eq!(starts(&Settings { private_mode: true, ..left(true, picked(VoiceSource::OpenAi)) }, &keys), None);
}

#[test]
fn gemini_does_not_start_with_the_bar_without_the_speech_models() {
    let with = |models: Result<Models, String>| on_open(gemini_on, &nothing, &PASTED, || models);
    assert_eq!(with(Ok(Models { missing_bytes: 5, problem: None })), Ok(None));
    assert_eq!(with(Ok(Models { missing_bytes: 0, problem: Some("no package".into()) })), Ok(None));
    assert_eq!(with(Err(NO_ANSWER.into())), Err(NO_ANSWER.into()));
}

#[test]
fn a_voice_picked_while_the_models_are_looked_for_wins() {
    let now = Mutex::new(gemini_on());
    let starts = on_open(|| now.lock().unwrap().clone(), &nothing, &PASTED, || {
        *now.lock().unwrap() = picked(VoiceSource::Dictation);
        Ok(Models { missing_bytes: 0, problem: None })
    });
    assert_eq!(starts, Ok(None));
}
