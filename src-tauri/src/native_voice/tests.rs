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
