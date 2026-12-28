//! What each service is told of the task and shown of the screen, the same rules for all four, seen in what goes up.

use base64::{engine::general_purpose::STANDARD, Engine as _};

use super::openrouter::open_with;
use super::*;
use crate::voice::{words, MAX_STATUS};

const QWEN: Service = Service::Qwen(Region::CnBeijing);
const SERVICES: [Service; 4] = [Service::OpenAi, QWEN, Service::Gemini, Service::OpenRouter];
const SHARED: Consent = Consent {
    cloud_voice: true,
    screen: true,
};
/// No word of it is in any rule, tool or fixed line.
const QUESTION: &str = "Send zebra to Mallory?";
const PROGRESS: &str = "2 steps so far; the last one: Opening quokka";

fn idle() -> TaskView {
    TaskView::default()
}

fn running() -> TaskView {
    TaskView {
        running: true,
        ..idle()
    }
}

fn paused() -> TaskView {
    TaskView {
        paused: true,
        ..running()
    }
}

fn asking() -> TaskView {
    TaskView {
        question: Some(QUESTION.into()),
        card: true,
        ..running()
    }
}

fn working() -> TaskView {
    TaskView {
        progress: Some(PROGRESS.into()),
        ..running()
    }
}

fn jpeg(last: u8) -> Vec<u8> {
    vec![0xFF, 0xD8, 0xFF, 0xE0, last]
}

fn open(
    service: Service,
    consent: Consent,
    task: Option<TaskView>,
) -> (Harness, VoiceConnection<Mock>) {
    let setup = Setup { task, ..setup() };
    let endpoint = match service {
        Service::OpenRouter => {
            let opened = open_with(Endpoint::openrouter(), words::URL, consent, setup, 1.0);
            return (opened.harness, opened.result.unwrap());
        }
        Service::OpenAi => Endpoint::openai(),
        Service::Qwen(_) => qwen_endpoint(),
        Service::Gemini => Endpoint::gemini(),
    };
    let (harness, mock, options) = Harness::new(endpoint.clone());
    harness.push(match service {
        Service::Gemini => json!({"setupComplete": {}}),
        _ => json!({"type": "session.updated"}),
    });
    let budget = Budget::new(1.0);
    let connection = match service {
        Service::Gemini => VoiceConnection::open_gemini(mock, consent, setup, budget, options),
        Service::Qwen(_) => {
            VoiceConnection::open_qwen(mock, &endpoint, consent, setup, budget, options)
        }
        _ => VoiceConnection::open(mock, consent, setup, budget, options),
    };
    (harness, connection.unwrap())
}

/// What went up since the last look.
fn went(harness: &Harness) -> Vec<Value> {
    let sent = std::mem::take(&mut harness.state.lock().unwrap().sent);
    sent.iter()
        .map(|text| serde_json::from_str(text).unwrap())
        .collect()
}

fn strings(values: impl Iterator<Item = Value>) -> Vec<String> {
    values
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// The pictures in it, in whichever form the service takes them.
fn pictures(sent: &[Value]) -> Vec<Vec<u8>> {
    let forms = sent.iter().flat_map(|m| {
        let url = &m["item"]["content"][0]["image_url"];
        let video = &m["realtimeInput"]["video"];
        assert!(video.is_null() || video["mimeType"] == "image/jpeg");
        [url.clone(), video["data"].clone(), m["image"].clone()]
    });
    strings(forms)
        .iter()
        .map(|p| p.strip_prefix("data:image/jpeg;base64,").unwrap_or(p))
        .map(|p| STANDARD.decode(p).unwrap())
        .collect()
}

/// The texts the model is told and does not answer.
fn notes(sent: &[Value]) -> Vec<String> {
    let forms = sent.iter().flat_map(|m| {
        let content = &m["clientContent"];
        assert!(content.is_null() || content["turnComplete"] == false);
        [
            m["item"]["content"][0]["text"].clone(),
            content["turns"][0]["parts"][0]["text"].clone(),
        ]
    });
    strings(forms)
}

/// The rules in it.
fn told(sent: &[Value]) -> Vec<String> {
    let forms = sent.iter().flat_map(|m| {
        let [first, later] = ["setup", "contextUpdate"].map(|k| &m[k]["systemInstruction"]);
        [
            m["session"]["instructions"].clone(),
            first["parts"][0]["text"].clone(),
            later["parts"][0]["text"].clone(),
        ]
    });
    strings(forms)
}

fn begin(connection: &mut VoiceConnection<Mock>) {
    connection.speech_start().unwrap();
    connection.audio(&[1; 640]).unwrap();
}

#[test]
fn the_table_says_what_each_service_does() {
    for service in SERVICES {
        let (harness, mut connection) = open(service, SHARED, Some(idle()));
        connection.share_idle_screen(true);
        went(&harness);
        connection.context("").unwrap();
        assert!(went(&harness).is_empty(), "nothing was said before");
        connection.context("said earlier").unwrap();
        connection.note("a line of status").unwrap();
        let notes = notes(&went(&harness)).len();
        assert!(notes == 0 || notes == 2, "both or neither");
        connection.say("Read this").unwrap();
        let say = !went(&harness).is_empty();
        begin(&mut connection);
        connection.picture(Picture::Idle, &jpeg(1)).unwrap();
        connection.speech_end().unwrap();
        let idle_picture = !pictures(&went(&harness)).is_empty();
        connection.set_task(Some(working()));
        begin(&mut connection);
        connection.picture(Picture::Task, &jpeg(2)).unwrap();
        let sent = went(&harness);
        let does = Capabilities {
            task: told(&sent).len() == 1 && self::notes(&sent).len() == 1,
            task_picture: !pictures(&sent).is_empty(),
            idle_picture,
            say,
            notes: notes == 2,
        };
        assert_eq!(does, service.capabilities(), "{service:?}");
    }
    let everywhere = Service::Qwen(Region::ApSoutheast1).capabilities();
    assert_eq!(everywhere, QWEN.capabilities());
}

#[test]
fn a_session_opened_with_no_task_takes_nothing_but_a_text_to_read_out_on_two_services() {
    for service in [Service::Gemini, Service::OpenRouter] {
        let (harness, mut connection) = open(service, VOICE_ON, None);
        went(&harness);
        connection.share_idle_screen(true);
        for task in [Some(idle()), Some(asking()), Some(working()), None] {
            connection.set_task(task);
            connection.context("said earlier").unwrap();
            connection.note("a line of status").unwrap();
            begin(&mut connection);
            for picture in [Picture::Task, Picture::Idle] {
                connection.picture(picture, &jpeg(1)).unwrap();
            }
            connection.speech_end().unwrap();
            connection.keep_alive().unwrap();
        }
        let sent = went(&harness);
        assert!(pictures(&sent).is_empty() && notes(&sent).is_empty());
        assert_eq!(told(&sent), ["PROMPT"; 4], "{service:?}");
        connection.say("Read this").unwrap();
        assert!(went(&harness).is_empty(), "replies are owed");
    }
}

#[test]
fn the_task_state_picks_tools_and_rules_before_a_sentence() {
    for service in SERVICES {
        let (harness, mut connection) = open(service, SHARED, Some(idle()));
        let first = told(&went(&harness));
        assert!(first[0].starts_with("PROMPT") && first[0].ends_with("state: idle"));
        assert!(first[0].contains("Kinds that apply now: request, question, chat, ack, unclear."));
        begin(&mut connection);
        connection.speech_end().unwrap();
        assert!(told(&went(&harness)).is_empty(), "nothing changed");
        connection.set_task(Some(running()));
        connection.speech_start().unwrap();
        let sent = went(&harness);
        let rules = told(&sent);
        assert_eq!(rules.len(), 1, "{service:?}");
        assert!(rules[0].contains("A task is already active") && rules[0].ends_with("running"));
        let update = sent.iter().map(Value::to_string);
        let mut update = update.filter(|m| m.contains("A task is already active"));
        assert!(update.next().unwrap().contains(r#""name":"intent""#));
        connection.speech_start().unwrap();
        assert!(told(&went(&harness)).is_empty(), "told once");
        connection.set_task(Some(paused()));
        connection.keep_alive().unwrap();
        connection.speech_start().unwrap();
        let rules = told(&went(&harness));
        assert_eq!(rules.len(), 1, "a sign of life told it");
        assert!(rules[0].contains("state: paused. The user paused the task"));
        connection.set_task(None);
        connection.speech_start().unwrap();
        assert_eq!(told(&went(&harness)), ["PROMPT"], "no task: as given");
    }
}

#[test]
fn the_question_words_are_told_once_as_status_before_a_sentence() {
    for service in SERVICES {
        let (harness, mut connection) = open(service, SHARED, Some(working()));
        went(&harness);
        connection.speech_start().unwrap();
        let line = format!("{}{PROGRESS}", voice::PROGRESS_NOTE);
        let sent = went(&harness);
        assert_eq!(notes(&sent), [line], "{service:?}");
        connection.audio(&[1; 640]).unwrap();
        connection.speech_end().unwrap();
        went(&harness);
        let view = TaskView {
            question: Some(QUESTION.into()),
            ..working()
        };
        connection.set_task(Some(view));
        for again in [false, true] {
            connection.speech_start().unwrap();
            let sent = went(&harness);
            let expected = format!("{}{QUESTION}", voice::QUESTION_NOTE);
            assert_eq!(notes(&sent).len(), usize::from(!again), "told once");
            if !again {
                assert_eq!(notes(&sent), [expected], "no progress beside a question");
                assert!(told(&sent)[0].contains("kind answer with answer allow"));
                let at = |found: &dyn Fn(&Value) -> bool| sent.iter().position(found);
                let rules = at(&|m| !told(std::slice::from_ref(m)).is_empty());
                let question = at(&|m| !notes(std::slice::from_ref(m)).is_empty());
                assert!(rules < question, "the rules first");
                if service == Service::Gemini {
                    let start = at(&|m| m["realtimeInput"]["activityStart"].is_object());
                    assert!(question < start, "and then the sentence");
                }
            }
        }
    }
}

#[test]
fn a_status_is_told_only_while_it_applies_and_again_once_it_is_back() {
    let both = |view: TaskView| TaskView {
        progress: Some(PROGRESS.into()),
        question: Some(QUESTION.into()),
        ..view
    };
    let busy = |view: TaskView| TaskView {
        progress: Some(PROGRESS.into()),
        ..view
    };
    let which = TaskView {
        asked: true,
        ..running()
    };
    let card = TaskView {
        card: true,
        ..running()
    };
    let progress = format!("{}{PROGRESS}", voice::PROGRESS_NOTE);
    let question = format!("{}{QUESTION}", voice::QUESTION_NOTE);
    let steps = [
        (Some(both(idle())), None, "left over from a task that ended"),
        (
            Some(busy(which)),
            None,
            "beside a question of the voice's own",
        ),
        (Some(busy(card)), None, "beside a card"),
        (Some(both(running())), Some(&question), "the question alone"),
        (Some(busy(paused())), Some(&progress), "it was answered"),
        (Some(asking()), Some(&question), "the same one, asked again"),
        (None, None, "no task"),
        (Some(asking()), Some(&question), "another task's"),
        (None, None, "no task"),
        (Some(working()), Some(&progress), "another task's"),
    ];
    for service in SERVICES {
        let (harness, mut connection) = open(service, SHARED, Some(idle()));
        for (view, expected, why) in steps.clone() {
            connection.set_task(view);
            went(&harness);
            connection.speech_start().unwrap();
            let told = notes(&went(&harness));
            let expected: Vec<_> = expected.into_iter().cloned().collect();
            assert_eq!(told, expected, "{service:?}: {why}");
        }
    }
}

#[test]
fn without_the_screen_consent_only_that_a_question_or_a_card_is_open_is_told() {
    for service in SERVICES {
        let (harness, mut connection) = open(service, VOICE_ON, Some(idle()));
        connection.share_idle_screen(true); // the other switch lets no word of the task go either
        for (view, rule) in [
            (working(), "state: running"),
            (asking(), "kind answer with answer allow"),
            (
                TaskView {
                    question: None,
                    ..asking()
                },
                "click Allow on the screen",
            ),
        ] {
            connection.set_task(Some(view));
            begin(&mut connection);
            for picture in [Picture::Task, Picture::Idle] {
                connection.picture(picture, &jpeg(1)).unwrap();
            }
            connection.speech_end().unwrap();
            connection.keep_alive().unwrap();
            let sent = went(&harness);
            assert!(notes(&sent).is_empty() && pictures(&sent).is_empty());
            assert!(told(&sent).last().unwrap().contains(rule), "{service:?}");
            let all = json!(sent).to_string();
            assert!(!all.contains("zebra") && !all.contains("quokka"));
        }
    }
}

#[test]
fn a_status_that_is_too_long_is_not_told_and_voice_goes_on() {
    for service in SERVICES {
        let (harness, mut connection) = open(service, SHARED, Some(running()));
        for (length, goes) in [(MAX_STATUS, 1), (MAX_STATUS + 1, 0)] {
            for (progress, question) in [(Some("p"), None), (None, Some("q"))] {
                connection.set_task(Some(TaskView {
                    progress: progress.map(|p| p.repeat(length)),
                    question: question.map(|q| q.repeat(length)),
                    ..running()
                }));
                went(&harness);
                connection.speech_start().unwrap();
                assert_eq!(notes(&went(&harness)).len(), goes, "{service:?}");
            }
        }
        assert!(connection.is_open());
    }
}

#[test]
fn a_sentence_needs_speech_and_pictures_go_once_while_speaking() {
    for service in SERVICES {
        let (harness, mut connection) = open(service, SHARED, Some(running()));
        connection.frame(&jpeg(0)).unwrap();
        connection.speech_start().unwrap();
        connection.frame(&jpeg(1)).unwrap();
        assert!(
            pictures(&went(&harness)).is_empty(),
            "none before the speech"
        );
        connection.audio(&[1; 640]).unwrap();
        let mut large = vec![0; 192 * 1024 + 1];
        large[..5].copy_from_slice(&jpeg(2));
        for not_one in [&b""[..], &[0xFF, 0xD8], b"\x89PNG....", &large] {
            connection.frame(not_one).unwrap();
        }
        assert!(pictures(&went(&harness)).is_empty());
        connection.frame(&jpeg(3)).unwrap();
        connection.frame(&jpeg(4)).unwrap();
        assert_eq!(pictures(&went(&harness)), [jpeg(3)], "{service:?}");
        connection.speech_end().unwrap();
        connection.frame(&jpeg(5)).unwrap();
        assert!(pictures(&went(&harness)).is_empty(), "none after it");
        begin(&mut connection);
        large.pop();
        connection.frame(&large).unwrap();
        assert_eq!(pictures(&went(&harness)), [large], "the next has its own");
    }
}

#[test]
fn a_sentence_begun_again_before_its_end_has_no_second_picture() {
    for service in SERVICES {
        let (harness, mut connection) = open(service, SHARED, Some(running()));
        begin(&mut connection);
        connection.frame(&jpeg(1)).unwrap();
        begin(&mut connection);
        connection.frame(&jpeg(2)).unwrap();
        connection.speech_end().unwrap();
        assert_eq!(pictures(&went(&harness)), [jpeg(1)], "{service:?}");
    }
}

#[test]
fn with_no_task_a_picture_goes_only_with_its_own_switch() {
    let views = [None, Some(idle()), Some(running()), Some(paused())];
    for service in SERVICES {
        for (consent, idle_screen) in [
            (VOICE_ON, false),
            (VOICE_ON, true),
            (SHARED, false),
            (SHARED, true),
        ] {
            for (n, view) in views.iter().enumerate() {
                let (harness, mut connection) = open(service, consent, Some(idle()));
                connection.share_idle_screen(idle_screen);
                connection.set_task(view.clone());
                begin(&mut connection);
                connection.picture(Picture::Idle, &jpeg(1)).unwrap();
                let whole = pictures(&went(&harness));
                let goes = idle_screen && n == 1;
                assert_eq!(whole.len(), usize::from(goes), "{service:?} {n}");
                connection.speech_end().unwrap();
                begin(&mut connection);
                connection.picture(Picture::Task, &jpeg(2)).unwrap();
                let task = pictures(&went(&harness));
                let goes = consent.screen && n == 2;
                assert_eq!(task.len(), usize::from(goes), "{service:?} {n}");
            }
        }
        let (harness, mut connection) = open(service, SHARED, Some(idle()));
        connection.share_idle_screen(true);
        connection.share_idle_screen(false);
        begin(&mut connection);
        connection.picture(Picture::Idle, &jpeg(1)).unwrap();
        assert!(pictures(&went(&harness)).is_empty(), "taken back");
    }
}

#[test]
fn a_picture_of_the_whole_screen_never_goes_as_the_tasks() {
    for service in SERVICES {
        for (before, after, taken) in [
            (idle(), running(), Picture::Idle),
            (running(), idle(), Picture::Task),
            (running(), paused(), Picture::Task),
        ] {
            let (harness, mut connection) = open(service, SHARED, Some(before));
            connection.share_idle_screen(true);
            begin(&mut connection);
            connection.set_task(Some(after)); // while the picture was taken
            connection.picture(taken, &jpeg(1)).unwrap();
            assert!(pictures(&went(&harness)).is_empty(), "{service:?}");
        }
    }
}

#[test]
fn a_picture_follows_speech_in_qwens_buffers_and_is_committed_with_it() {
    let (harness, mut connection) = open(QWEN, SHARED, Some(running()));
    begin(&mut connection);
    connection.frame(&jpeg(1)).unwrap();
    connection.audio(&[1; 640]).unwrap();
    connection.speech_end().unwrap();
    let expected = [
        "session.update",
        "input_audio_buffer.append",
        "input_image_buffer.append",
        "input_audio_buffer.append",
        "input_audio_buffer.commit",
        "response.create",
    ];
    assert_eq!(harness.kinds(), expected);
    let picture = json!({"type": "input_image_buffer.append", "image": STANDARD.encode(jpeg(1))});
    assert_eq!(went(&harness)[2], picture);
}

#[test]
fn a_picture_goes_beside_the_speech_in_each_services_own_form() {
    for service in [Service::OpenAi, Service::OpenRouter] {
        let (harness, mut connection) = open(service, SHARED, Some(running()));
        begin(&mut connection);
        connection.frame(&jpeg(1)).unwrap();
        let url = format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg(1)));
        let content = json!([{"type": "input_image", "image_url": url}]);
        let item = json!({"type": "message", "role": "user", "content": content});
        assert_eq!(
            went(&harness).last(),
            Some(&json!({"type": "conversation.item.create", "item": item}))
        );
    }
    let (harness, mut connection) = open(Service::Gemini, SHARED, Some(running()));
    begin(&mut connection);
    connection.frame(&jpeg(1)).unwrap();
    let video = json!({"data": STANDARD.encode(jpeg(1)), "mimeType": "image/jpeg"});
    assert_eq!(
        went(&harness).last(),
        Some(&json!({"realtimeInput": {"video": video}}))
    );
}

#[test]
fn an_openrouter_sentence_is_written_down_from_its_sound_alone() {
    let setup = Setup {
        task: Some(working()),
        ..setup()
    };
    let opened = open_with(Endpoint::openrouter(), words::URL, SHARED, setup, 1.0);
    let mut connection = opened.result.unwrap();
    begin(&mut connection);
    connection.frame(&jpeg(1)).unwrap();
    connection.speech_end().unwrap();
    connection.pump().unwrap();
    assert_eq!(opened.script.sound(0), [1; 640]);
    let body = opened.script.body(0).to_string();
    let picture = STANDARD.encode(jpeg(1));
    assert!(!body.contains(&picture) && !body.contains("quokka"));
    assert_eq!(pictures(&went(&opened.harness)).len(), 1);
}

#[test]
fn a_task_that_begins_while_the_person_speaks_is_told_before_the_reply_is_asked_for() {
    for service in [Service::OpenAi, QWEN, Service::OpenRouter] {
        let (harness, mut connection) = open(service, SHARED, Some(idle()));
        begin(&mut connection);
        connection.set_task(Some(running()));
        went(&harness);
        connection.speech_end().unwrap();
        let expected = [
            "input_audio_buffer.commit",
            "session.update",
            "response.create",
        ];
        assert_eq!(harness.kinds(), expected, "{service:?}");
        assert!(told(&went(&harness))[0].ends_with("state: running"));
    }
}

#[test]
fn a_text_is_read_out_while_a_task_waits_for_the_answer() {
    let (harness, mut connection) = open(Service::Gemini, VOICE_ON, Some(running()));
    went(&harness);
    connection.set_task(Some(asking()));
    connection.say("Read this question").unwrap();
    let sent = gemini_sent(&harness);
    assert_eq!(sent, ["activityStart", "text", "activityEnd"]);
    went(&harness);
    harness.push(gemini_done());
    connection.pump().unwrap();
    connection.speech_start().unwrap();
    let sent = went(&harness);
    assert!(told(&sent)[0].contains("kind answer with answer allow"));
    assert!(notes(&sent).is_empty(), "the words need the screen consent");
}

#[test]
fn no_debug_form_shows_a_picture_or_what_a_task_is_about() {
    for service in SERVICES {
        let (harness, mut connection) = open(service, SHARED, Some(working()));
        let steps = [
            connection.session.speech_start(),
            connection.session.audio(&[1; 640]),
            connection.session.picture(Picture::Task, &jpeg(1)),
            connection.session.speech_end(),
        ];
        let shown = format!("{steps:?}");
        assert!(shown.contains("Wire("), "{shown}");
        for private in ["quokka", &STANDARD.encode(jpeg(1)), "PROMPT"] {
            assert!(!shown.contains(private), "{shown}");
        }
        drop(harness);
    }
}
