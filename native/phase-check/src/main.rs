//! Read existing fake-app reports only. This program cannot run a workload,
//! select a rolling baseline, install software or certify the entire app.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, env, fs, io::Read, path::Path, process::ExitCode};

const BEFORE: &str = "70aabdfafb1513f54b5112568661c4c000f26b0c";
const BINARY: &str = "724719d96e32362a3212c08e5f35b5e663d52a335d892bb2037b76dbb82c3030";
const SIZE: u64 = 15_017_472;
const DECISIONS: &str = "6edb2a0c9155a24d7e35b1630c25e9d8008a038ca57189146692a81e76e23df2";
const ROUNDS: usize = 5;
const COUNTERS: [&str; 12] = [
    "processes",
    "python",
    "console",
    "threads",
    "handles",
    "cpu_ms",
    "private",
    "ws",
    "peak_ws_sum",
    "peak_commit_sum",
    "read_bytes",
    "write_bytes",
];
const COMMON: [(&str, usize); 4] = [
    ("start_ms", 4),
    ("first_ms", 4),
    ("stop_ms", 8),
    ("close_ms", 4),
];
type Metrics = BTreeMap<String, f64>;
type Check<T> = Result<T, &'static str>;

struct Suite {
    name: &'static str,
    raw: &'static str,
    digest: &'static str,
    commands: u64,
    extra: &'static [(&'static str, usize)],
}

const SUITES: [Suite; 3] = [
    Suite {
        name: "drive",
        raw: include_str!("../../../qa/drive/70aabdfa.json"),
        digest: "56cb2de604a11299c81879f8685499b3ea000d2971820978e6549cd2a43553a9",
        commands: 82,
        extra: &[
            ("status_ms", 30),
            ("begin_ms", 8),
            ("observe_ms", 8),
            ("act_ms", 8),
            ("run_plan_ms", 8),
            ("finish_ms", 8),
        ],
    },
    Suite {
        name: "handoff",
        raw: include_str!("../../../qa/handoff/70aabdfa.json"),
        digest: "0bd14c699c7a2aac890541cd586ec587084d8d6081eeebafc16b28481b9d761c",
        commands: 16,
        extra: &[("status_ms", 30), ("start_task_ms", 8)],
    },
    Suite {
        name: "decision",
        raw: include_str!("../../../qa/decision/70aabdfa.json"),
        digest: "c93d2a649ad7cf22802bf3bd19a25b6af02f3d759a3643bba8ef1d16f6310aae",
        commands: 453,
        extra: &[
            ("begin_ms", 8),
            ("builtin_ms", 8),
            ("external_ms", 8),
            ("vision_ms", 8),
        ],
    },
];

fn digest_ok(s: &str, length: usize) -> bool {
    s.len() == length
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn number(value: &Value) -> Check<f64> {
    value
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0. && *n <= 9_007_199_254_740_991.)
        .ok_or("Invalid measurement")
}

fn summarize(out: &mut Metrics, key: &str, mut xs: Vec<f64>, timing: bool) {
    xs.sort_unstable_by(f64::total_cmp);
    let n = xs.len();
    let median = (xs[n / 2] + xs[(n - 1) / 2]) / 2.;
    out.insert(format!("{key}.median"), median);
    if timing {
        out.insert(format!("{key}.p95"), xs[(95 * n).div_ceil(100) - 1]);
    } else {
        out.insert(format!("{key}.max"), xs[n - 1]);
    }
}

fn snapshot(value: &Value, clients: u64, native: bool) -> Check<()> {
    if value.as_object().is_none_or(|v| v.len() != COUNTERS.len()) {
        return Err("Incomplete counters");
    }
    for name in COUNTERS {
        let n = number(&value[name])?;
        if (name != "cpu_ms" && value[name].as_u64().is_none()) || (clients == 0 && n != 0.) {
            return Err("Invalid counters or unfinished teardown");
        }
    }
    let python = if native { 0 } else { clients };
    let console = value["console"].as_u64().ok_or("Missing console count")?;
    if value["python"] != python || value["processes"] != clients + python + console {
        return Err("Unexpected process tree");
    }
    Ok(())
}

impl Suite {
    fn original(&self) -> Check<Value> {
        let bytes = self.raw.replace("\r\n", "\n");
        if format!("{:x}", Sha256::digest(bytes.as_bytes())) != self.digest {
            return Err("Phase 1 original report changed");
        }
        serde_json::from_str(&bytes).map_err(|_| "Invalid original report")
    }

    fn metrics(&self, report: &Value, end: Option<&str>) -> Check<Metrics> {
        let mut out = Metrics::new();
        let size = report["size"].as_u64().ok_or("Invalid binary size")?;
        if report["sha256"] != end.unwrap_or(BINARY)
            || end.is_some_and(|s| !digest_ok(s, 64) || s == BINARY)
            || size == 0
            || (end.is_none() && size != SIZE)
        {
            return Err("Wrong build identity");
        }
        out.insert("exe_bytes".into(), number(&report["size"])?);
        let rows = report["rows"]
            .as_array()
            .filter(|r| r.len() == ROUNDS)
            .ok_or("Expected five matched rounds")?;
        let decision = self.name == "decision";
        for row in rows {
            if row["commands"] != self.commands {
                return Err("Wrong command count");
            }
            snapshot(&row["leftover"], 0, end.is_some())?;
            if decision
                && (row["fingerprint"] != DECISIONS
                    || row["choices"] != json!(vec![[1, 2, 1, 2]; 8]))
            {
                return Err("Different decision sequence");
            }
        }
        for &(op, n) in COMMON.iter().chain(self.extra) {
            let mut values = Vec::new();
            for row in rows {
                let times = row[op]
                    .as_array()
                    .filter(|v| v.len() == n)
                    .ok_or("Incomplete timing samples")?;
                for value in times {
                    values.push(number(value)?)
                }
            }
            summarize(&mut out, op, values, true);
        }
        let additional: &[&str] = if decision {
            &["builtin", "external", "vision"]
        } else {
            &["active"]
        };
        for &name in ["1", "2", "4", "after_stop", "pending"]
            .iter()
            .chain(additional)
        {
            let clients = name.parse::<u64>().ok();
            let mut samples = Vec::new();
            for row in rows {
                let sample = if clients.is_some() {
                    &row["idle"][name]
                } else {
                    &row[name]
                };
                snapshot(sample, clients.unwrap_or(4), end.is_some())?;
                samples.push(sample);
            }
            for key in COUNTERS {
                let values = samples
                    .iter()
                    .map(|s| number(&s[key]))
                    .collect::<Check<Vec<_>>>()?;
                summarize(&mut out, &format!("{name}.{key}"), values, false);
            }
        }
        Ok(out)
    }
}

fn candidate(root: &Path, name: &str) -> Check<Value> {
    let path = root.join(format!("{name}.json"));
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 1_048_576)
    {
        return Err("Expected a small regular end report for each suite");
    }
    let file = fs::File::open(path).map_err(|_| "Cannot open end report")?;
    let mut bytes = vec![];
    file.take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read end report")?;
    if bytes.len() > 1_048_576 {
        return Err("Oversize end report");
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid end report")
}

type Row = (&'static str, String, f64, f64);
fn compare(before: &Metrics, after: &Metrics) -> Check<Vec<Row>> {
    if before.keys().ne(after.keys()) {
        return Err("Metric coverage differs");
    }
    Ok(before
        .iter()
        .map(|(key, &v)| {
            let next = after[key];
            (
                // To pass is to be better. Only a counter at zero cannot be.
                if next > v {
                    "regression"
                } else if next < v || v == 0. {
                    "pass"
                } else {
                    "no gain"
                },
                key.clone(),
                v,
                next,
            )
        })
        .collect())
}

fn check(args: &[String]) -> Check<bool> {
    let end = match args {
        [arg] if arg == "--verify-original" => None,
        [arg, folder, commit, digest]
            if arg == "--compare-end"
                && digest_ok(commit, 40)
                && commit != BEFORE
                && digest_ok(digest, 64)
                && digest != BINARY =>
        {
            Some((Path::new(folder), commit, digest.as_str()))
        }
        _ => return Err("Usage: --verify-original | --compare-end DIRECTORY COMMIT SHA256"),
    };
    let mut all = Vec::new();
    let mut size = None;
    for suite in &SUITES {
        let before = suite.metrics(&suite.original()?, None)?;
        if let Some((folder, _, digest)) = end {
            let after = suite.metrics(&candidate(folder, suite.name)?, Some(digest))?;
            if size
                .replace(after["exe_bytes"])
                .is_some_and(|v| v != after["exe_bytes"])
            {
                return Err("Different binary sizes across workloads");
            }
            all.push((suite.name, compare(&before, &after)?));
        }
    }
    println!("Phase 1 original {BEFORE} {BINARY} (three MCP suites, five rounds each)");
    let Some((_, commit, digest)) = end else {
        println!("Archive verified. No end build was compared.");
        return Ok(true);
    };
    println!("Phase 1 end {commit} {digest}");
    println!("suite\tmetric\tbefore\tend\tresult");
    let mut passed = true;
    for (suite, rows) in all {
        for (status, key, a, b) in rows {
            println!("{suite}\t{key}\t{a}\t{b}\t{status}");
            passed &= status == "pass";
        }
    }
    println!("MCP measurements only. No desktop, background, voice or installation qualification.");
    Ok(passed)
}

fn main() -> ExitCode {
    match check(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TEST_HASH: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

    #[test]
    fn all_three_original_reports_are_frozen_and_have_known_summary_values() {
        assert!(check(&["--verify-original".into()]).unwrap());
        for (suite, expected) in
            SUITES
                .iter()
                .zip([None, Some((1013.12, 1155.04)), Some((675.65, 698.79))])
        {
            let score = suite.metrics(&suite.original().unwrap(), None).unwrap();
            if let Some((median, p95)) = expected {
                assert!((score["start_ms.median"] - median).abs() <= 0.0051);
                assert!((score["start_ms.p95"] - p95).abs() <= 0.0051);
            }
            assert!(score.contains_key("4.private.max") && score.contains_key("close_ms.p95"));
        }
    }

    #[test]
    fn no_rolling_reference_or_incomplete_end_report() {
        assert!(check(&[
            "--compare-end".into(),
            ".".into(),
            BEFORE.into(),
            TEST_HASH.into()
        ])
        .is_err());
        for suite in &SUITES {
            let mut v = suite.original().unwrap();
            assert!(suite.metrics(&v, Some(BINARY)).is_err());
            assert!(suite.metrics(&v, Some(TEST_HASH)).is_err());
            v["rows"].as_array_mut().unwrap().pop();
            assert!(suite.metrics(&v, None).is_err());
        }
    }

    #[test]
    fn malformed_samples_and_different_plans_never_compare() {
        let suite = &SUITES[2];
        for (path, bad) in [
            ("/rows/0/commands", json!(452)),
            ("/rows/0/choices/0/1", json!(1)),
            ("/rows/1/fingerprint", json!("")),
            ("/rows/2/idle/1/private", json!(-1)),
            ("/rows/3/after_stop/python", json!(0)),
            ("/rows/4/leftover/handles", json!(1)),
            ("/rows/2/first_ms/0", Value::Null),
            ("/rows/4/close_ms", json!([1])),
        ] {
            let mut v = suite.original().unwrap();
            *v.pointer_mut(path).unwrap() = bad;
            assert!(suite.metrics(&v, None).is_err());
        }
    }

    #[test]
    fn one_regression_stays_visible_among_improvements() {
        let suite = &SUITES[0];
        let mut data = suite.original().unwrap();
        let before = suite.metrics(&data, None).unwrap();
        data["sha256"] = json!(TEST_HASH);
        assert!(suite.metrics(&data, Some(TEST_HASH)).is_err());
        for row in data["rows"].as_array_mut().unwrap() {
            for name in ["1", "2", "4", "active", "after_stop", "pending"] {
                let item = if name.len() == 1 {
                    &mut row["idle"][name]
                } else {
                    &mut row[name]
                };
                item["processes"] =
                    json!(item["processes"].as_u64().unwrap() - item["python"].as_u64().unwrap());
                item["python"] = json!(0);
            }
        }
        let after = suite.metrics(&data, Some(TEST_HASH)).unwrap();
        // Fewer processes are better. Everything else stayed the same, and that is not enough.
        for (status, key, was, _) in compare(&before, &after).unwrap() {
            let fewer = key.contains(".python.") || key.contains(".processes.");
            let expected = if fewer || was == 0. { "pass" } else { "no gain" };
            assert_eq!(status, expected, "{key}");
        }
        data["rows"][1]["pending"]["private"] = json!(1_000_000_000);
        let mut after = suite.metrics(&data, Some(TEST_HASH)).unwrap();
        let failed: Vec<_> = compare(&before, &after)
            .unwrap()
            .into_iter()
            .filter(|r| r.0 == "regression")
            .collect();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].1, "pending.private.max");
        after.remove("stop_ms.median");
        assert!(compare(&before, &after).is_err());
    }
}
