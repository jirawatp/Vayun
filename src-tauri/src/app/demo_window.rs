//! Windows portable preview. Reuse the overlay, never the normal app's setup,
//! account, remote listener, settings, recorder, update watcher or command table.
use super::*;
use crate::portable;
use std::ffi::OsStr;
use std::io::Write;
use std::process::ExitCode;
use tauri::Manager;

#[derive(Debug, PartialEq)]
enum Action {
    Window,
    Check,
}

fn action(args: &[impl AsRef<OsStr>], policy: Option<&OsStr>) -> Option<Action> {
    if policy.is_some_and(|value| value != "demo-only") {
        return None;
    }
    match args {
        [] => Some(Action::Window),
        [arg] if arg.as_ref() == "--check-demo" => Some(Action::Check),
        _ => None,
    }
}

pub fn run() -> ExitCode {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let policy = std::env::var_os("VAYUN_TASK_POLICY");
    match action(&args, policy.as_deref()) {
        Some(Action::Check) => {
            if let Ok(report) = portable::self_check() {
                if writeln!(std::io::stdout().lock(), "{report}").is_ok() {
                    return ExitCode::SUCCESS;
                }
            }
        }
        Some(Action::Window) if !tauri::is_dev() && open().is_ok() => return ExitCode::SUCCESS,
        _ => {}
    }
    ExitCode::FAILURE
}

#[tauri::command]
fn send_command(window: WebviewWindow, core: tauri::State<'_, Core>, line: String) {
    if window.label() == BAR && portable::allowed(&line) {
        let _ = core.commands.lock().unwrap().send(Queued::Command(line));
    }
}

// The full app may already own either Windows shortcut. Advertise only
// an accelerator registered by this process. The tray remains available.
fn bindings(bound: &HashMap<u32, String>) -> shortcuts::Bindings {
    let mut keys = shortcuts::resolve(Platform::current(), &Default::default());
    let available = |label: &str| {
        label
            .parse::<Shortcut>()
            .ok()
            .and_then(|key| bound.get(&key.id()))
            .is_some_and(|action| action == "toggle")
    };
    if !available(&keys["toggle"]) {
        let alternative = shortcuts::second_open_key(Platform::current(), &keys).filter(|s| available(s));
        keys.insert("toggle".into(), alternative.unwrap_or_default().into());
    }
    keys
}

#[tauri::command]
fn get_bindings(core: tauri::State<'_, Core>) -> shortcuts::Bindings {
    bindings(&core.bound.lock().unwrap())
}

#[tauri::command]
fn bar_listening(app: AppHandle, window: WebviewWindow, core: tauri::State<'_, Core>) {
    if window.label() == BAR && get_bindings(core)["toggle"].is_empty() {
        shortcut_fired(&app, "toggle");
    }
}

#[tauri::command]
fn get_settings() -> serde_json::Value {
    let mut settings = serde_json::to_value(Settings::default()).expect("static demo settings");
    settings["portableDemo"] = true.into();
    settings
}

#[tauri::command]
fn voice_status() -> serde_json::Value {
    serde_json::json!({"available":false,"reason":"Voice is off in the offline demo."})
}

#[tauri::command]
fn list_history() -> Vec<serde_json::Value> {
    Vec::new()
}

#[tauri::command]
fn keep_mode() {}

#[tauri::command]
fn record_history() {}

#[tauri::command]
fn mascot_sheet() -> Option<String> {
    None
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = MenuBuilder::new(app)
        .text("open", "Open Vayun Demo")
        .separator()
        .text("quit", "Quit Vayun Demo")
        .build()?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .menu(&menu)
        .tooltip("Vayun Demo")
        .show_menu_on_left_click(false);
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.on_tray_icon_event(|tray, event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            shortcut_fired(tray.app_handle(), "toggle");
        }
    })
    .on_menu_event(|app, event| match event.id.as_ref() {
        "open" => shortcut_fired(app, "toggle"),
        "quit" => app.exit(0),
        _ => {}
    })
    .build(app)?;
    Ok(())
}

fn open() -> tauri::Result<()> {
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = "com.jirawatp.vayun.demo".to_owned();
    tauri::Builder::default()
        .plugin(shortcut_plugin())
        .setup(|app| {
            let handle = app.handle().clone();
            let sink = handle.clone();
            let agent = Arc::new(Agent::new(
                portable::invocation,
                Arc::new(move |line| {
                    let _ = sink.emit_to(BAR, "agent-event", line);
                }),
            ));
            let (commands, queue) = mpsc::channel();
            let worker = agent.clone();
            std::thread::spawn(move || {
                while let Ok(Queued::Command(line)) = queue.recv() {
                    worker.send(&line);
                }
            });
            let home = app.path().app_local_data_dir()?;
            drop(manage_core(
                &handle,
                agent,
                commands,
                &home,
                &home,
                None,
                PathBuf::new(),
            ));
            let settings = Settings::default();
            build_ring(&handle)?;
            tray(&handle)?;
            bind_shortcuts(&handle, &settings);
            build_overlay_windows(&handle, settings.show_mascot)?;
            place_mascot(&handle);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            send_command,
            get_settings,
            voice_status,
            list_history,
            record_history,
            keep_mode,
            mascot_sheet,
            super::place_bar,
            super::begin_bar_drag,
            super::drag_bar,
            super::end_bar_drag,
            super::reset_bar_spot,
            super::show_bar,
            bar_listening,
            super::hide_bar,
            super::take_focus,
            super::return_focus,
            super::set_escape,
            super::forward_state,
            super::set_marks,
            super::mascot_clicked,
            super::mascot_menu,
            super::begin_mascot_drag,
            super::drag_mascot,
            super::end_mascot_drag,
            get_bindings,
            super::platform
        ])
        .run(context)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_other_entry_point_or_policy() {
        assert_eq!(action(&[] as &[&str], None), Some(Action::Window));
        assert_eq!(
            action(&["--check-demo"], Some(OsStr::new("demo-only"))),
            Some(Action::Check)
        );
        for option in ["--mcp", "--doctor", "--native-bridge", "--fake", "--check-demo=1"] {
            assert_eq!(action(&[option], None), None);
            assert_eq!(action(&["--check-demo", option], None), None);
        }
        assert_eq!(action(&[] as &[&str], Some(OsStr::new(""))), None);
        assert_eq!(action(&["--check-demo"], Some(OsStr::new("other"))), None);
    }

    #[test]
    fn a_busy_full_app_shortcut_is_not_advertised() {
        let defaults = shortcuts::resolve(Platform::Windows, &Default::default());
        let mut registered = HashMap::new();
        assert!(bindings(&registered)["toggle"].is_empty());
        for label in [
            shortcuts::second_open_key(Platform::Windows, &defaults).unwrap(),
            &defaults["toggle"],
        ] {
            registered.insert(label.parse::<Shortcut>().unwrap().id(), "toggle".into());
            assert_eq!(bindings(&registered)["toggle"], label);
        }
    }

    #[test]
    fn no_user_settings_or_writes() {
        let store = AppSettings(None);
        let defaults = store.load();
        assert!(defaults.confirm_all && defaults.confirm_risky && defaults.pause_on_input);
        assert!(defaults.model.is_demo());
        assert!(!defaults.mcp_enabled && !defaults.mic_on && !defaults.keep_history && !defaults.check_updates);
        assert!(store.save(&defaults).is_err());
        assert!(store.mark_setup_seen().is_err());
        let mut settings = get_settings();
        assert_eq!(
            settings.as_object_mut().unwrap().remove("portableDemo"),
            Some(true.into())
        );
        assert_eq!(settings, serde_json::to_value(defaults).unwrap());
        assert_eq!(voice_status()["available"], false);
    }
}
