use super::*;
use serde_json::json;

#[test]
fn the_packaged_runtime_command_has_no_model_key_or_policy_channel() {
    let root = tempfile::tempdir().unwrap();
    assert!(packaged(root.path()));
    for (scope, background) in [(Scope::Local, true), (Scope::Imports, false)] {
        let cmd = command(root.path(), background, scope, |name| {
            // Fail the test even if a value were requested only to discard it.
            assert!(
                !name.contains("KEY")
                    && !name.contains("PROXY")
                    && !name.contains("TOKEN")
                    && !matches!(
                        name,
                        "VAYUN_MODEL" | "VAYUN_PROVIDER" | "VAYUN_API_BASE" | "VAYUN_TASK_POLICY" | "PYTHONPATH"
                    )
            );
            Some("fixture".into())
        });
        let mut args = vec!["-B", "-s", "-E", "-m", "openskydive_bridge.runtime_probe"];
        if scope == Scope::Local {
            args.push("--local-status");
        }
        assert_eq!(
            cmd.get_args().map(|arg| arg.to_str().unwrap()).collect::<Vec<_>>(),
            args
        );
        assert_eq!(
            cmd.get_program(),
            root.path().join("runtime").join("python.exe").as_os_str()
        );
        assert_eq!(cmd.get_current_dir(), Some(root.path()));
        let env: std::collections::BTreeMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_str().unwrap(), v.unwrap().to_str().unwrap()))
            .collect();
        assert_eq!(env["VAYUN_BACKGROUND_INPUT"], if background { "1" } else { "0" });
        assert_eq!(env["OTEL_SDK_DISABLED"], "true");
        assert_eq!(env["HF_HUB_OFFLINE"], "1");
        assert_eq!(env["OPENBLAS_NUM_THREADS"], "1");
        assert_eq!(env["OMP_NUM_THREADS"], "1");
        assert_eq!(env["VAYUN_LOCATE_BACKEND"], "fixture");
    }
    std::fs::create_dir(root.path().join(".venv")).unwrap();
    assert!(!packaged(root.path()));
    assert_eq!(inspect(root.path(), false, Scope::Imports), Err(UNAVAILABLE));
}

#[test]
fn broken_or_duplicate_drivers_stop_before_the_packaged_interpreter() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let reject = || {
        for scope in [Scope::Local, Scope::Imports] {
            assert_eq!(inspect(dir, false, scope), Err(DRIVER_FAILURE));
        }
    };
    reject();
    super::super::native::put_driver(dir);
    let old = dir.join("runtime/Lib/site-packages/computer_use/_resources");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("backend-status.json"), b"{}").unwrap();
    reject();
    std::fs::remove_file(old.join("backend-status.json")).unwrap();
    std::fs::write(dir.join("windows-driver/manifest.json"), b"{}").unwrap();
    reject();
}

#[test]
fn only_a_complete_successful_import_reply_can_prove_imports() {
    let valid = br#"{"scope":"imports","runtime":null,"local_model":null}"#;
    assert_eq!(parse(Scope::Imports, true, valid), Ok(None));
    assert_eq!(parse(Scope::Imports, false, valid), Err(UNAVAILABLE));
    assert_eq!(parse(Scope::Local, true, valid), Err(UNAVAILABLE));
    for invalid in [
        "{}",
        r#"{"scope":"local","runtime":null,"local_model":null}"#,
        r#"{"scope":"imports","local_model":null}"#,
        r#"{"scope":"imports","runtime":null,"runtime":null,"local_model":null}"#,
        r#"{"scope":"imports","runtime":null,"local_model":{} }"#,
        r#"{"scope":"imports","runtime":null,"local_model":null,"ping":{"ok":true}}"#,
        r#"{"scope":"imports","runtime":null,"local_model":null}{}"#,
        r#"{"scope":"imports","runtime":"module traceback","local_model":null}"#,
    ] {
        let error = parse(Scope::Imports, true, invalid.as_bytes()).unwrap_err();
        assert!(!error.contains("traceback"));
    }
    let oversized = vec![b' '; LIMIT + 1];
    assert!(read_output(&oversized[..]).is_none());
    assert_eq!(read_output(&oversized[..LIMIT]).unwrap().len(), LIMIT);
}

#[test]
fn local_status_has_no_import_evidence_and_rejects_malformed_flags() {
    let mut record = json!({"scope":"local","runtime":null,"local_model":{
        "agent":true,"locate":false,"watch_and_click":false,"reason":"No backend","stream":null
    }});
    let display =
        |record: &serde_json::Value| status_line(parse(Scope::Local, true, &serde_json::to_vec(record).unwrap()));
    assert!(display(&record).text.contains("No backend"));
    assert!(parse(Scope::Imports, true, &serde_json::to_vec(&record).unwrap()).is_err());
    for (field, value) in [
        ("reason", json!("https://example.invalid")),
        ("stream", json!("control\ntext")),
        ("stream", json!("a".repeat(2049))),
        ("watch_and_click", json!(true)),
        ("agent", json!(1)),
        ("unexpected", json!("extra")),
    ] {
        let mut message = record.clone();
        message["local_model"][field] = value;
        assert_eq!(display(&message), unknown_local());
    }
    record["runtime"] = json!(DRIVER_FAILURE);
    assert_eq!(display(&record), unknown_local());
}
