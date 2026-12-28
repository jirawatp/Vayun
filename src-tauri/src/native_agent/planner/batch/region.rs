//! Generated images and fixed OCR rows. No desktop, input or provider.
use super::*;
use crate::native_agent::desktop::fixture_rows;
use ring::digest::{digest, SHA256};

fn image(width: u32, changes: &[[usize; 5]]) -> Vec<u8> {
    let mut rgba = vec![0u8; 4 * width as usize * 50];
    for &[x, y, w, h, delta] in changes {
        for row in y..y + h {
            for col in x..x + w {
                let index = 4 * (row * width as usize + col);
                rgba[index] = delta as u8;
                rgba[index + 3] = 255;
            }
        }
    }
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width, 50);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&rgba).unwrap();
    }
    png
}

fn fingerprint(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes).as_ref().try_into().unwrap()
}

fn rows(bytes: &[u8]) -> String {
    fixture_rows("Notes", 11, fingerprint(bytes), &["LocalFirst", "LocalSecond"])
}

fn batch(n: usize) -> VisualBatch {
    let steps: Vec<_> = ["LocalFirst", "LocalSecond"]
        .into_iter()
        .take(n)
        .map(|label| json!({"kind":"click","title":"Choose","label":label,"expect":{"kind":"region_change"}}))
        .collect();
    VisualBatch::parse(&json!({"app":"Notes","steps":steps}), "Notes", 2).unwrap()
}

fn begin(png: &[u8], point: [i32; 2]) -> Result<VisualBatch, &'static str> {
    let mut plan = batch(1);
    let next = plan.observe_pixels(&rows(png), Some((11, fingerprint(png))), png, |_| Ok(point))?;
    assert!(matches!(next, Some(LocalProposal::Input(..))));
    Ok(plan)
}

#[test]
fn changes_have_to_cover_sixteen_pixels_and_span_four_in_both_directions() {
    let blank = image(120, &[]);
    for (change, expected) in [
        ([60, 7, 4, 4, 11], true),
        ([60, 7, 4, 4, 10], false),
        ([60, 7, 4, 4, 0], false), // alpha only
        ([60, 7, 3, 7, 50], false),
        ([60, 7, 16, 1, 50], false),
        ([73, 7, 8, 4, 60], false), // beyond the radius
        ([69, 7, 4, 4, 12], true),  // rightmost pixel at +12
        ([70, 7, 4, 4, 12], false),
    ] {
        let mut plan = begin(&blank, [60, 7]).unwrap();
        let after = image(120, &[change]);
        let result = plan.observe_pixels(&rows(&after), None, &after, |_| panic!());
        assert_eq!(result == Ok(None), expected, "{change:?}");
        assert!(plan.observe_pixels(&rows(&after), None, &after, |_| panic!()).is_err());
    }
    let sparse = image(120, &[[60, 7, 4, 3, 11], [60, 10, 3, 1, 11]]);
    let mut plan = begin(&blank, [60, 7]).unwrap();
    assert!(plan
        .observe_pixels(&rows(&sparse), None, &sparse, |_| panic!())
        .is_err());
}

#[test]
fn edge_clipping_does_not_accept_resized_malformed_mismatched_or_unbound_frames() {
    let blank = image(120, &[]);
    let edge = image(120, &[[0, 0, 4, 4, 11]]);
    assert_eq!(
        begin(&blank, [0, 0])
            .unwrap()
            .observe_pixels(&rows(&edge), None, &edge, |_| panic!()),
        Ok(None)
    );
    for point in [[-1, 0], [0, -1], [0, 50], [120, 0], [i32::MAX, i32::MAX]] {
        assert!(begin(&blank, point).is_err());
    }
    assert!(begin(&blank[..50], [0, 0]).is_err());
    assert!(begin(&image(1281, &[]), [0, 0]).is_err());
    let resized = image(119, &[[0, 0, 4, 4, 11]]);
    for (text, bytes) in [
        (rows(&blank), blank.as_slice()),
        (rows(&resized), resized.as_slice()),
        (rows(&edge), &edge[..50]),
        (rows(&edge[..50]), &edge[..50]),
        (rows(&resized), edge.as_slice()),
        (rows(&edge).replace("Window 11", "Window 12"), edge.as_slice()),
        (rows(&edge), &[]),
    ] {
        let mut plan = begin(&blank, [0, 0]).unwrap();
        assert!(plan.observe_pixels(&text, None, bytes, |_| panic!()).is_err());
        assert!(plan.observe_pixels(&rows(&edge), None, &edge, |_| panic!()).is_err());
    }
}

#[test]
fn consecutive_actions_reuse_only_the_approved_middle_frame_and_keep_evidence_out_of_history() {
    let mut planner = Planner::new(
        &Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec!["--native-agent".into(), "--local-visual".into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "local-test".into()),
            ],
        },
        "Synthetic local plan",
    )
    .unwrap();
    planner.enable_bar_plans();
    planner.conversation.history.push_back(json!({
        "action":{"version":1,"kind":"read","app":"Notes"},"feedback":"Image"
    }));
    let cancel = Arc::new(AtomicBool::new(false));
    let read = planner.begin_batch(batch(2), MAX_TURNS - 1, &cancel).unwrap();
    assert!(matches!(read, Turn::Action(a) if a["view"] == "tree"));
    let first = [58, 5, 4, 4, 11];
    for (id, frame, point) in [(1, image(120, &[]), [60, 7]), (2, image(120, &[first]), [60, 27])] {
        assert!(planner.reads_region());
        let origin = (id == 1).then(|| (11, fingerprint(&frame)));
        let action = planner
            .check_observation(&rows(&frame), origin, &cancel, &frame, |target| {
                assert_eq!(target["element"], id);
                Ok(point)
            })
            .unwrap();
        assert!(matches!(action, Turn::Action(a) if a["kind"] == "click" && a["element"] == id));
        assert!(matches!(planner.verification("Local receipt", &cancel), Ok(Turn::Action(a)) if a["view"] == "tree"));
    }
    assert!(planner.reads_region());
    let last = image(120, &[first, [58, 25, 4, 4, 11]]);
    let read = planner.check_observation(&rows(&last), None, &cancel, &last, |_| panic!());
    assert!(matches!(read, Ok(Turn::Action(a)) if a["view"] == "image"));
    assert!(!planner.checking_plan());
    let history = serde_json::to_string(&planner.conversation.history).unwrap();
    for hidden in ["LocalFirst", "LocalSecond", "Local receipt", "Visual:", "iVBORw0KGgo"] {
        assert!(!history.contains(hidden));
    }
}
