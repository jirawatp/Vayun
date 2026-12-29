use super::*;

fn pcm() -> Value {
    json!({"dir":"command","type":"voice_pcm","pcm":STANDARD.encode([0_u8; FRAME])})
}

#[test]
fn one_device_frame_only() {
    assert!(Frame::parse(&pcm()).is_some());
    for n in [0, 2, FRAME - 1, FRAME + 1, FRAME + 2, 2 * FRAME] {
        let mut msg = pcm();
        msg["pcm"] = json!(STANDARD.encode(vec![0_u8; n]));
        assert!(Frame::parse(&msg).is_none());
    }
}

#[test]
fn the_microphones_own_line_is_read_as_json_would_be_and_no_other_is_taken_for_it() {
    let (before, after) = PCM_LINE;
    let sound: Vec<u8> = (0..FRAME).map(|n| n as u8).collect();
    let line = |pcm: &str| format!("{before}{pcm}{after}");
    let good = line(&STANDARD.encode(&sound));
    let read = |line: &str| Frame::parse(&serde_json::from_str(line).unwrap());
    assert!(Frame::of_line(&good).unwrap().0[..] == sound && read(&good).unwrap().0[..] == sound);
    let spaced = good.replace("\":\"", "\": \"");
    assert!(Frame::of_line(&spaced).is_none() && read(&spaced).is_some());
    let whole = STANDARD.encode(&sound);
    for bad in [
        line(""),
        line(&STANDARD.encode(&sound[..FRAME - 2])),
        line(&"=".repeat(whole.len())),
        line(&format!("\"{}", &whole[1..])),
        line(&format!("{whole}\",\"on\":\"")),
        good.replace("command", "event"),
        good.replace("voice_pcm", "voice_audio"),
        good[..good.len() - 1].to_owned(),
        format!("{good}{good}"),
        String::new(),
    ] {
        assert!(Frame::of_line(&bad).is_none());
    }
}

#[test]
fn explicit_cloud_requests_cannot_become_local_ones() {
    let request = json!({"dir":"command","type":"set_live_voice","on":true,"voice_sound":false});
    assert!(local_request(&request));
    for field in [
        "voice_provider",
        "voice_continuous",
        "voice_screen",
        "voice_answers",
        "task",
        "consent",
    ] {
        let mut bad = request.clone();
        bad[field] = json!(true);
        assert!(!local_request(&bad));
    }
    assert!(!local_request(
        &json!({"dir":"command","type":"set_live_voice","on":true,"voice_provider":"gemini"})
    ));
}
