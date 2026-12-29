//! The local tools are steps of the timing log. What they looked for is not in it.
use super::*;

fn steps(proposal: Value, fixture: ToolFixture, questions: usize) -> Vec<String> {
    let folder = tempfile::tempdir().unwrap();
    let (args, model) = WORKERS[0];
    let mut case = case(args, model, vec![read(), proposal, finish()], 2);
    case.engine.tool_fixture = Some(fixture);
    case.engine.run_logs = Some(folder.path().into());
    let (mut ask, _) = proposed(&mut case);
    for _ in 1..questions {
        (ask, _) = asked(&case.yes(&ask));
    }
    ends(&mut case, &ask);
    let file = std::fs::read_dir(folder.path()).unwrap().next().unwrap().unwrap();
    let text = std::fs::read_to_string(file.path()).unwrap();
    for words in [TARGET, "the lit cell", "Notes", "Score", "nothing stood out"] {
        assert!(!text.contains(words), "{words}: {text}");
    }
    let lines = text.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    lines
        .filter_map(|line| line["name"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn a_search_and_the_clicks_in_an_area_are_steps_of_the_timing_log() {
    let search = ToolFixture { found, ..TOOLS };
    assert_eq!(steps(locate(), search, 4), ["read", "locate", "read"]);
    // The picture of the area is a look of its own, then come the clicks.
    let area = ToolFixture { area: seven, ..TOOLS };
    assert_eq!(steps(cells(), area, 4), ["read", "locate", "watch_and_click", "read"]);
}
