//! A policy launch has no executable, credentials, API override, note
//! context or input path. Only the local, single-use overlay can admit it.
use super::{planner, policy::Session, private_drive, Invocation};
use crate::{providers, settings::Settings, task_policy::BLOCKED};
use serde_json::Value;
use std::{ffi::OsStr, path::Path};

const FLAG: &str = "--policy-image";

pub(crate) fn requested(launch: &Invocation) -> bool {
    launch.args.iter().any(|v| v == FLAG)
}

pub(crate) fn launch(dir: &Path, raw: &OsStr, saved: &Settings, request: &Value) -> Option<Invocation> {
    let app = saved.shared_app()?;
    if !private_drive::valid_name(app)
        || !super::visual_start(request)
        || saved.background_input
        || saved.early_start
        || saved.mic_on
        || saved.voice_on == Some(true)
        || saved.voice_approvals
        || !saved.pause_on_input
        || !matches!(saved.model.provider.as_str(), "ollama" | "lmstudio")
    {
        return None;
    }
    let launch = Invocation {
        program: Default::default(),
        cwd: dir.to_path_buf(),
        args: vec!["--native-agent".into(), FLAG.into(), app.into()],
        env: saved.model.env().into_iter().collect(),
    };
    bind(&launch, raw).ok()?;
    Some(launch)
}

/// As `launch`, with what the policy itself says when it does not fit.
pub(crate) fn choose(dir: &Path, raw: &OsStr, saved: &Settings, request: &Value) -> crate::agent::Route {
    let launch = launch(dir, raw, saved, request);
    launch.ok_or_else(|| {
        let base = providers::find(&saved.model.provider).and_then(|provider| provider.address.as_deref());
        Session::bind(raw, saved.shared_app(), base.unwrap_or_default(), false)
            .err()
            .unwrap_or(BLOCKED)
    })
}

pub(super) fn from_environment(launch: &Invocation) -> Result<Session, &'static str> {
    if !requested(launch) {
        return Err(BLOCKED);
    }
    bind(launch, &std::env::var_os("VAYUN_TASK_POLICY").ok_or(BLOCKED)?)
}

pub(super) fn bind(launch: &Invocation, raw: &OsStr) -> Result<Session, &'static str> {
    let [native, flag, app] = launch.args.as_slice() else {
        return Err(BLOCKED);
    };
    let [(p, provider), (m, model)] = launch.env.as_slice() else {
        return Err(BLOCKED);
    };
    if !launch.program.as_os_str().is_empty()
        || native != "--native-agent"
        || flag != FLAG
        || p != "VAYUN_PROVIDER"
        || m != "VAYUN_MODEL"
        || !matches!(provider.as_str(), "ollama" | "lmstudio")
        || model.to_ascii_lowercase().contains("cloud")
        || model.to_ascii_lowercase().starts_with("sk-")
        || !crate::decision::valid_model(model)
        || planner::endpoint(launch).is_err()
    {
        return Err(BLOCKED);
    }
    let provider = providers::find(provider).ok_or(BLOCKED)?;
    Session::bind(
        raw,
        Some(app),
        provider.address.as_deref().ok_or(BLOCKED)?,
        provider.key_variable.is_some(),
    )
}
