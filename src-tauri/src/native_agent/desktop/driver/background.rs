//! Read-only connection policy and exact-window capture. A directed session
//! reuses these reads without extending the read-only connection's permissions.
use super::super::protocol::{complete, private_directory};
use super::super::win32::BackgroundWindow;
use super::{
    check_cancel, digest, greeting, json, token, Access, Arc, AtomicBool, Door, Driver, Frame, Image, Result, Value,
    MAX_DIMENSION,
};

const UNVERIFIED: &str = "The approved app and window could not be verified. No image was returned.";

fn usable(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.encode_utf16().count() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

// globalInputAllowed=false is necessary but does not disable directed
// writes or the UIA supplement in a general applications query.
pub(super) fn permits(method: &str, params: &Value) -> bool {
    let target = &params["target"];
    if target.get("global").is_some() {
        return false;
    }
    let exact = |v: &Value, count: usize| v.as_object().is_some_and(|obj| obj.len() == count);
    let bound = || {
        exact(target, 6)
            && ["session", "instance", "rootWindow", "surface"]
                .iter()
                .all(|key| token(&target[*key]).is_ok())
            && ["node", "capture"]
                .iter()
                .all(|key| target.get(*key).is_some_and(Value::is_null))
    };
    let directory = || {
        exact(target, 6)
            && token(&target["session"]).is_ok()
            && ["instance", "rootWindow", "surface", "node", "capture"]
                .iter()
                .all(|key| target.get(*key).is_some_and(Value::is_null))
    };
    match method {
        "hello" => [Door::Open, Door::Closed]
            .iter()
            .any(|door| *params == greeting(false, *door)),
        "begin" => {
            exact(params, 3)
                && params["mode"] == "read"
                && params["intent"] == json!({"kind":"read","parameters":{}})
                && (directory() || bound())
        }
        "inspect" if exact(params, 3) && directory() && token(&params["operation"]).is_ok() => {
            let query = &params["query"];
            exact(query, 2)
                && match query["kind"].as_str() {
                    Some("windowCatalogue") => query["appName"].as_str().is_some_and(|s| usable(s, 256)),
                    Some("applications") => query["windowTitle"].as_str().is_some_and(|s| usable(s, 4094)),
                    _ => false,
                }
        }
        "capture" => {
            let way = params.get("digest");
            exact(params, 4 + usize::from(way.is_some()))
                && way.is_none_or(|way| way == digest::BESIDE || way == digest::ONLY)
                && bound()
                && token(&params["operation"]).is_ok()
                && params["kind"] == "window"
                && params["maxDimension"] == MAX_DIMENSION
        }
        "elements" => super::elements::reads(params),
        "finish" => exact(params, 1) && token(&params["operation"]).is_ok(),
        _ => false,
    }
}

fn verified(reply: &Value, session: &str, kind: &str) -> bool {
    reply["kind"] == kind
        && reply["session"] == session
        && reply["platform"] == "windows"
        && reply["stopReasons"].as_array().is_some_and(Vec::is_empty)
        && complete(reply)
}

// Opaque identifiers are tied to this driver session. Keep the catalogue's
// application token too, since a Shell lookup can reclassify the same HWND.
#[derive(Clone, PartialEq)]
pub(super) struct Target {
    pub(super) binding: Value,
    application: String,
    title: String,
    app_foreground: bool,
}

fn catalogue_target(session: &str, app_name: &str, catalogue: &Value) -> Result<Target> {
    if !usable(app_name, 256) || !verified(catalogue, session, "windowCatalogue") || catalogue["appName"] != app_name {
        return Err(UNVERIFIED);
    }
    let Some([row]) = catalogue["windows"].as_array().map(Vec::as_slice) else {
        return Err(UNVERIFIED);
    };
    let window = &row["window"];
    let title = window["title"].as_str().filter(|s| usable(s, 4094)).ok_or(UNVERIFIED)?;
    if !complete(row)
        || !complete(window)
        || window["kind"] != "window"
        || window["nativeWindow"] != true
        || window["accessibility"] != false
        || !window.get("node").is_some_and(Value::is_null)
        || !window.get("parent").is_some_and(Value::is_null)
    {
        return Err(UNVERIFIED);
    }
    Ok(Target {
        binding: json!({"session":session, "instance":token(&window["instance"])?,
            "rootWindow":token(&window["window"])?, "surface":token(&window["surface"])?,
            "node":null, "capture":null}),
        application: token(&row["selector"])?.to_owned(),
        title: title.to_owned(),
        // This flag describes the app, not the HWND. Never infer focus from it.
        app_foreground: row["appIsForeground"].as_bool().ok_or(UNVERIFIED)?,
    })
}

impl Target {
    fn directory_process<'a>(&self, app_name: &str, directory: &'a Value) -> Result<&'a str> {
        let app = &directory["applications"][0];
        let Some([one]) = app["windows"].as_array().map(Vec::as_slice) else {
            return Err(UNVERIFIED);
        };
        if !verified(directory, token(&self.binding["session"])?, "applications")
            || directory["scope"] != "runningWindows"
            || directory["windowTitle"]["title"] != self.title
            || !private_directory(directory, Some(app_name))
            || app["id"] != self.application
            || !complete(one)
            || one["selector"] != self.binding["instance"]
            || one["window"] != self.binding["rootWindow"]
        {
            return Err(UNVERIFIED);
        }
        // NativeRead.ApplicationRows adds just the process basename when
        // its Shell label differs. Only the exact displayName grants scope.
        let process = match app.get("aliases") {
            None => &app["displayName"],
            Some(aliases) => {
                let Some([process]) = aliases.as_array().map(Vec::as_slice) else {
                    return Err(UNVERIFIED);
                };
                process
            }
        };
        token(process)
    }
}

impl Driver {
    fn resolve_background(&mut self, app_name: &str, cancel: &Arc<AtomicBool>) -> Result<(Target, String)> {
        let root =
            json!({"session":self.session,"instance":null,"rootWindow":null,"surface":null,"node":null,"capture":null});
        let operation = self.begin(&root, None, cancel)?;
        let params = |query| json!({"operation":operation,"target":root,"query":query});
        let catalogue = self.call(
            "inspect",
            params(json!({"kind":"windowCatalogue","appName":app_name})),
            None,
            cancel,
        )?;
        let target = match catalogue_target(&self.session, app_name, &catalogue) {
            Ok(target) => target,
            Err(reason) => {
                self.finish(&operation, cancel)?;
                return Err(reason);
            }
        };
        let directory = self.call(
            "inspect",
            params(json!({"kind":"applications","windowTitle":target.title})),
            None,
            cancel,
        )?;
        self.finish(&operation, cancel)?;
        let process = target.directory_process(app_name, &directory)?;
        Ok((target, process.to_owned()))
    }

    pub(in super::super) fn capture_background(
        &mut self,
        app_name: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Frame, BackgroundWindow, Value)> {
        if self.access != Access::Background {
            return Err(UNVERIFIED);
        }
        let (frame, window, target) = self.capture_exact(app_name, None, cancel)?;
        Ok((frame, window, target.binding))
    }

    /// Whether the app's window is this one, whatever its title or size is now.
    pub(super) fn same_window(&mut self, app: &str, old: &BackgroundWindow, cancel: &Arc<AtomicBool>) -> Result<()> {
        let (target, process) = self.resolve_background(app, cancel)?;
        let now = BackgroundWindow::get(&target.title, &process)?;
        now.same(old).then_some(()).ok_or(UNVERIFIED)
    }

    pub(super) fn capture_exact(
        &mut self,
        app_name: &str,
        prior: Option<(&Target, &BackgroundWindow)>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(Frame, BackgroundWindow, Target)> {
        self.take_exact(app_name, prior, cancel, |driver, target| {
            driver.capture_bound(target, cancel)
        })
    }

    /// The same window again, only to compare it with this picture.
    pub(super) fn exact_again(
        &mut self,
        app_name: &str,
        prior: (&Target, &BackgroundWindow),
        seen: &Image,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Image> {
        let take = |driver: &mut Self, target: &Value| driver.compare_bound(target, seen, cancel);
        Ok(self.take_exact(app_name, Some(prior), cancel, take)?.0)
    }

    fn take_exact<T: AsRef<Image>>(
        &mut self,
        app_name: &str,
        prior: Option<(&Target, &BackgroundWindow)>,
        cancel: &Arc<AtomicBool>,
        take: impl FnOnce(&mut Self, &Value) -> Result<T>,
    ) -> Result<(T, BackgroundWindow, Target)> {
        if !self.access.window_only() || self.scope.is_some() || !usable(app_name, 256) {
            return Err(UNVERIFIED);
        }
        let before = self.resolve_background(app_name, cancel)?;
        check_cancel(cancel)?;
        let (target, process) = &before;
        let window = BackgroundWindow::get(&target.title, process)?;
        // Never take even a verification image from a replacement window.
        if (self.access == Access::Directed && target.app_foreground)
            || prior.is_some_and(|old| old != (target, &window))
        {
            return Err(UNVERIFIED);
        }
        let taken = take(self, &target.binding)?;
        if self.resolve_background(app_name, cancel)? != before {
            return Err(UNVERIFIED);
        }
        if self.access == Access::Directed && crate::native_agent::input_monitor::lenient() {
            window.check_beside(taken.as_ref())?;
        } else if self.access == Access::Directed {
            window.check_directed(taken.as_ref())?;
        } else {
            window.check(taken.as_ref())?;
        }
        check_cancel(cancel)?;
        Ok((taken, window, before.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalogue() -> Value {
        json!({"kind":"windowCatalogue","platform":"windows","session":"session","stopReasons":[],
            "appName":"Text Editor", "windows":[{"selector":"application", "appIsForeground":false,
                "window":{"kind":"window","title":"Note 📖","nativeWindow":true,"accessibility":false,
                    "node":null,"parent":null,"instance":"instance","window":"root","surface":"surface"}}]})
    }

    fn directory() -> Value {
        json!({"kind":"applications","platform":"windows","session":"session","stopReasons":[],
            "windowTitle":{"title":"Note 📖","complete":true},"scope":"runningWindows",
            "applications":[{"id":"application","displayName":"Text Editor","isRunning":true,
                "aliases":["editor"],"windows":[{"selector":"instance","window":"root"}]}]})
    }

    fn resolve(catalogue: &Value) -> Result<Target> {
        catalogue_target("session", "Text Editor", catalogue)
    }

    #[test]
    fn the_read_session_needs_window_capabilities_without_global_permission() {
        let hello = json!({"platform":"windows","globalInputAllowed":false,"capabilities":[
            "cancel","requestDedup","nativeOperations","nativeDirectory","nativeWindowTitleSelection",
            "nativeWindowCatalogue","nativeCapture","nativeCaptureKinds"]});
        assert!(Access::Background.accepts(&hello));
        assert!(!Access::Foreground.accepts(&hello));
        for i in 0..hello["capabilities"].as_array().unwrap().len() {
            let mut reduced = hello.clone();
            reduced["capabilities"].as_array_mut().unwrap().remove(i);
            assert!(!Access::Background.accepts(&reduced));
        }
        let mut wrong = hello;
        wrong["globalInputAllowed"] = json!(true);
        assert!(!Access::Background.accepts(&wrong));
        wrong["globalInputAllowed"] = json!(false);
        wrong["platform"] = json!("other");
        assert!(!Access::Background.accepts(&wrong));
    }

    #[test]
    fn no_general_listing_traversal_input_or_desktop_capture() {
        let root =
            json!({"session":"session","instance":null,"rootWindow":null,"surface":null,"node":null,"capture":null});
        let target = resolve(&catalogue()).unwrap().binding;
        let inspect = |query| permits("inspect", &json!({"operation":"op","target":root,"query":query}));
        assert!(inspect(json!({"kind":"windowCatalogue","appName":"Text Editor"})));
        assert!(inspect(json!({"kind":"applications","windowTitle":"Note 📖"})));
        for query in [
            json!({"kind":"applications"}),
            json!({"kind":"applications","windowTitle":" "}),
            json!({"kind":"applications","windowTitle":"Note 📖","windowSummary":true}),
            json!({"kind":"windowCatalogue","appName":"\n"}),
            json!({"kind":"surfaces","includeAccessibility":false}),
            json!({"kind":"inputContext","within":[]}),
        ] {
            assert!(!inspect(query));
        }
        let mut begin = json!({"target":target,"mode":"read","intent":{"kind":"read","parameters":{}}});
        assert!(permits("begin", &begin));
        begin["mode"] = json!("write");
        assert!(!permits("begin", &begin));
        assert!(!permits("execute", &json!({"target":target})));
        assert!(!permits("hello", &json!({"globalInputAllowed":true})));
        let mut capture = json!({"operation":"op","target":target,"kind":"window","maxDimension":MAX_DIMENSION});
        assert!(permits("capture", &capture));
        for (digest, allowed) in [
            (json!("beside"), true),
            (json!("only"), true),
            (json!("Only"), false),
            (json!(true), false),
            (Value::Null, false),
        ] {
            let mut capture = capture.clone();
            capture["digest"] = digest;
            assert_eq!(permits("capture", &capture), allowed);
            capture["display"] = json!("one");
            assert!(!permits("capture", &capture));
        }
        capture["kind"] = json!("desktop");
        assert!(!permits("capture", &capture));
        capture["kind"] = json!("window");
        for invalid in [root, json!({"session":"session","global":true})] {
            capture["target"] = invalid;
            assert!(!permits("capture", &capture));
        }
    }

    #[test]
    fn process_alias_is_only_evidence_for_win32_not_an_alternate_permission() {
        let target = resolve(&catalogue()).unwrap();
        let mut exact = directory();
        assert_eq!(
            target.binding,
            json!({"session":"session","instance":"instance",
            "rootWindow":"root","surface":"surface","node":null,"capture":null})
        );
        assert_eq!(target.directory_process("Text Editor", &exact), Ok("editor"));
        assert!(target.directory_process("editor", &exact).is_err());
        exact["applications"][0].as_object_mut().unwrap().remove("aliases");
        assert_eq!(target.directory_process("Text Editor", &exact), Ok("Text Editor"));
    }

    #[test]
    fn catalogue_requires_one_complete_native_surface_and_bounded_caption() {
        let row = catalogue()["windows"][0].clone();
        for (path, value) in [
            ("/windows", json!([row, row])),
            ("/stopReasons", json!(["incomplete"])),
            ("/appName", json!("text editor")),
            ("/session", json!("other")),
            ("/windows/0/appIsForeground", Value::Null),
            ("/windows/0/window/nativeWindow", json!(false)),
            ("/windows/0/window/accessibility", json!(true)),
            ("/windows/0/window/title", json!(" ")),
            ("/windows/0/window/title", json!("📖".repeat(2048))),
            ("/windows/0/window/node", json!("node")),
            ("/windows/0/window/parent", json!("parent")),
            ("/windows/0/window/surface", Value::Null),
        ] {
            let mut invalid = catalogue();
            *invalid.pointer_mut(path).unwrap() = value;
            assert!(resolve(&invalid).is_err(), "{path}");
        }
        let mut incomplete = catalogue();
        incomplete.as_object_mut().unwrap().remove("stopReasons");
        assert!(resolve(&incomplete).is_err());
    }

    #[test]
    fn title_lookup_must_independently_confirm_identity_and_exact_name() {
        let target = resolve(&catalogue()).unwrap();
        let one = directory()["applications"][0]["windows"][0].clone();
        for (path, value) in [
            ("/session", json!("other")),
            ("/scope", json!("other")),
            ("/stopReasons", json!(["stale"])),
            ("/windowTitle/complete", json!(false)),
            ("/windowTitle/title", json!("Note")),
            ("/applications/0/displayName", json!("text editor")),
            ("/applications/0/id", json!("other")),
            ("/applications/0/isRunning", json!(false)),
            ("/applications/0/aliases", json!(["editor", "second"])),
            ("/applications/0/aliases", json!([null])),
            ("/applications/0/windows", json!([one, one])),
            ("/applications/0/windows/0/selector", json!("other")),
            ("/applications/0/windows/0/window", json!("other")),
        ] {
            let mut invalid = directory();
            *invalid.pointer_mut(path).unwrap() = value;
            assert!(target.directory_process("Text Editor", &invalid).is_err(), "{path}");
        }
    }

    #[test]
    fn a_new_binding_or_title_cannot_validate_an_earlier_capture() {
        let before = resolve(&catalogue()).unwrap();
        for (path, value) in [
            ("/windows/0/selector", json!("other")),
            ("/windows/0/appIsForeground", json!(true)),
            ("/windows/0/window/surface", json!("other")),
            ("/windows/0/window/instance", json!("other")),
            ("/windows/0/window/window", json!("other")),
            ("/windows/0/window/title", json!("Other")),
        ] {
            let mut current = catalogue();
            *current.pointer_mut(path).unwrap() = value;
            assert!(resolve(&current).unwrap() != before, "{path}");
        }
    }
}

/// A real driver process, started the way the app does it. The test program
/// takes both parts: `current_exe` is the driver here as well.
#[cfg(test)]
mod with_a_driver_process {
    use super::*;
    use crate::desktop_driver::TestWindow;
    use std::time::Duration;

    const TRIES: u32 = 200;

    fn connect(access: Access) -> (Driver, Arc<AtomicBool>) {
        super::super::super::super::input_monitor::arm_for_test();
        let cancel = Arc::new(AtomicBool::new(false));
        let exe = std::env::current_exe().unwrap();
        let driver = Driver::connect_until(&exe, &cancel, access, None).unwrap();
        (driver, cancel)
    }

    /// Other tests open and close windows meanwhile. A query that sees one end
    /// or finds no window in front is refused, so ask again as a person would.
    /// Waiting for a turn at the front can take long, so this counts the tries.
    fn resolve(driver: &mut Driver, app: &str, cancel: &Arc<AtomicBool>) -> (Target, String) {
        let mut front = TestWindow::front();
        let mut tries = 0;
        loop {
            match driver.resolve_background(app, cancel) {
                Ok(found) => return found,
                Err(reason) => {
                    tries += 1;
                    assert!(reason == UNVERIFIED && !driver.retired && tries < TRIES, "{reason}");
                    std::thread::sleep(Duration::from_millis(50));
                    front = front.take().or_else(TestWindow::front);
                }
            }
        }
    }

    #[test]
    fn every_kind_of_session_is_accepted_and_can_read_nothing() {
        for access in [
            Access::Metadata,
            Access::Background,
            Access::Directed,
            Access::Foreground,
            Access::LocatorClick,
            Access::Watch,
        ] {
            let (mut driver, cancel) = connect(access);
            assert_eq!(driver.click_contract, (access == Access::Directed).then_some("v3"));
            if matches!(access, Access::Metadata | Access::Background | Access::Foreground) {
                driver.empty_read(&cancel).unwrap();
            }
        }
    }

    #[test]
    fn one_window_is_found_by_name_and_by_title_and_followed() {
        let mut window = TestWindow::open("Entwurf – ฉบับร่าง 1");
        let app = window.app.clone();
        let (mut driver, cancel) = connect(Access::Background);
        let (first, process) = resolve(&mut driver, &app, &cancel);
        assert_eq!(process, app);
        assert_eq!(first.title, "Entwurf – ฉบับร่าง 1");
        assert!(!first.app_foreground);
        assert_eq!(first.binding["session"], driver.session);
        // The same window keeps its tokens, also under another title.
        assert!(resolve(&mut driver, &app, &cancel).0 == first);
        window.tell("title", "Entwurf 2");
        let (renamed, _) = resolve(&mut driver, &app, &cancel);
        assert_eq!(renamed.title, "Entwurf 2");
        assert_eq!(renamed.binding, first.binding);
        // Another window with the same title is another window.
        window.tell("reopen", "Entwurf 2");
        let (other, _) = resolve(&mut driver, &app, &cancel);
        assert_eq!(other.title, "Entwurf 2");
        for key in ["instance", "rootWindow", "surface"] {
            assert_ne!(other.binding[key], first.binding[key], "{key}");
        }
        assert!(driver.resolve_background("no such program", &cancel).is_err());
        assert!(!driver.retired);
    }

    /// The app in the folder of a person whose name has other letters, and a
    /// program with such a name too. No code page may come in between.
    #[test]
    fn other_letters_in_a_folder_a_program_and_a_title_arrive_whole() {
        super::super::super::super::input_monitor::arm_for_test();
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("ผู้ใช้ 用户 Zoë");
        if let Err(error) = std::fs::create_dir(&folder) {
            assert!(crate::desktop_driver::testbed::wine(), "{error}");
            println!("SKIPPED: this Wine has no other letters in file names, start it with a UTF-8 locale");
            return;
        }
        let exe = folder.join("笔记 สมุด.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let window = TestWindow::open_from(exe.clone(), "未命名 – ฉบับร่าง");
        assert_eq!(window.app, "笔记 สมุด");
        let cancel = Arc::new(AtomicBool::new(false));
        let mut driver = Driver::connect_until(&exe, &cancel, Access::Background, None).unwrap();
        let (found, process) = resolve(&mut driver, &window.app, &cancel);
        assert_eq!(process, window.app);
        assert_eq!(found.title, "未命名 – ฉบับร่าง");
    }

    #[test]
    fn two_windows_of_one_program_are_ambiguous() {
        let mut window = TestWindow::open("Entwurf 3");
        let (mut driver, cancel) = connect(Access::Background);
        let (found, _) = resolve(&mut driver, &window.app, &cancel);
        window.tell("add", "Entwurf 3");
        assert_eq!(driver.resolve_background(&window.app, &cancel).err(), Some(UNVERIFIED));
        let mut root = found.binding;
        for key in ["instance", "rootWindow", "surface"] {
            root[key] = Value::Null;
        }
        let operation = driver.begin(&root, None, &cancel).unwrap();
        let mut ask = |query: Value| {
            let params = json!({"operation":operation, "target":root, "query":query});
            driver.call("inspect", params, None, &cancel).unwrap()
        };
        let rows = ask(json!({"kind":"windowCatalogue", "appName":window.app}));
        assert_eq!(rows["windows"].as_array().unwrap().len(), 2);
        let titled = ask(json!({"kind":"applications", "windowTitle":"Entwurf 3"}));
        assert_eq!(titled["windowTitle"]["complete"], false);
        driver.finish(&operation, &cancel).unwrap();
    }

    #[test]
    fn the_private_mode_list_names_running_programs() {
        super::super::super::super::input_monitor::arm_for_test();
        let window = TestWindow::open("Entwurf 4");
        let names = Driver::running_applications(
            &std::env::current_exe().unwrap(),
            Duration::from_secs(20),
            &Arc::default(),
        )
        .unwrap();
        assert!(names.contains(&window.app));
        assert!(!names.iter().any(|name| name.contains("Entwurf")), "names, no titles");
    }

    /// One picture of the window, and the driver that took it. A desktop with no
    /// window in front counts as locked, which ends a driver. That happens
    /// here while other tests close theirs, so start again then.
    fn picture(window: &TestWindow) -> (Driver, Arc<AtomicBool>, Value, Result<Frame>) {
        let mut tries = 0;
        loop {
            let _front = TestWindow::front();
            let (mut driver, cancel) = connect(Access::Background);
            let target = resolve(&mut driver, &window.app, &cancel).0.binding;
            let taken = driver.capture_bound(&target, &cancel);
            if !driver.retired {
                return (driver, cancel, target, taken);
            }
            tries += 1;
            assert!(tries < TRIES, "{:?}", taken.err());
        }
    }

    /// A window that gives no picture is one failed read and does not cost the
    /// driver. Wine never gives a picture, Windows does.
    #[test]
    fn a_capture_works_or_costs_only_itself() {
        let window = TestWindow::open("Entwurf 5");
        let (mut driver, cancel, _, taken) = picture(&window);
        match taken {
            Ok(frame) => assert_eq!((frame.image.width, frame.image.height), (120, 80)),
            Err(reason) => assert_eq!(
                reason,
                "The driver could not confirm a complete compositor window capture."
            ),
        }
        driver.empty_read(&cancel).unwrap();
    }

    /// Needs a real compositor. It shows a small window off the screen, sends
    /// no input and keeps no picture.
    #[test]
    #[ignore = "needs a Windows desktop"]
    fn a_real_window_gives_the_same_picture_twice_and_none_when_it_is_protected() {
        let mut window = TestWindow::open("Entwurf 6");
        let (mut driver, cancel, target, first) = picture(&window);
        let first = first.unwrap();
        assert_eq!(first.image.rect, [-4000, -4000, 120, 80]);
        let second = driver.capture_bound(&target, &cancel).unwrap();
        assert!(second.image.matches(&first.image) && second.bytes == first.bytes);
        assert_ne!(second.image.capture_id(), first.image.capture_id());
        window.tell("protect", "-");
        assert!(driver.capture_bound(&target, &cancel).is_err());
        assert!(!driver.retired);
    }

    #[test]
    fn a_stopped_request_retires_the_driver() {
        let (mut driver, cancel) = connect(Access::Background);
        cancel.store(true, std::sync::atomic::Ordering::Release);
        assert!(driver.empty_read(&cancel).is_err());
        assert!(driver.retired);
    }
}
