//! Why this Windows build takes no worker for a request. Each text names the
//! setting, model or launcher variable in the way and what to do about it.
//! None of them holds a value, a key or a word of the request.

macro_rules! only_one {
    ($name:literal, $what:literal) => {
        concat!(
            $name,
            " is set to something other than 1, which turns off ",
            $what,
            ". Remove it, then restart Vayun."
        )
    };
}

macro_rules! texts {
    ($($name:ident = $text:expr;)*) => {
        $(pub(crate) const $name: &str = $text;)*
        #[cfg(test)]
        pub(crate) const ALL: &[(&str, &str)] = &[$((stringify!($name), $text)),*];
    };
}

texts! {
    // Launcher variables.
    AGENT = "VAYUN_AGENT names an agent this build does not have. Remove it, or set it to classic, then restart Vayun.";
    NATIVE_AGENT = "VAYUN_NATIVE_AGENT is set, which turns off tasks in this build. Remove it, then restart Vayun.";
    DRIVER = only_one!("VAYUN_NATIVE_DRIVE", "work in Windows apps");
    DEMO_DRIVE = only_one!("VAYUN_NATIVE_DEMO_DRIVE", "the Demo for other agents");
    PREVIEW = only_one!("VAYUN_LOCAL_PREVIEW", "Guide and Dry run with a local model");
    PICTURES_VALUE = "VAYUN_LOCAL_VISUAL_AGENT must be 1 for pictures or 0 for text. Correct or remove it, then restart Vayun.";
    PICTURES_OFF = "VAYUN_LOCAL_VISUAL_AGENT is 0, so a local model gets no pictures, which this task needs. Remove it, then restart Vayun.";
    PRIVATE_OFF = only_one!("VAYUN_PRIVATE_VISUAL_AGENT", "Act in Private mode");
    BACKGROUND_OFF = only_one!("VAYUN_NATIVE_BACKGROUND_INPUT", "input in background windows");
    BACKGROUND_READ_ONLY = "VAYUN_NATIVE_BACKGROUND_READ is set, which turns off input in background windows. Remove it, then restart Vayun.";
    BACKGROUND_READ_OFF = only_one!("VAYUN_NATIVE_BACKGROUND_READ", "background work for other agents");
    HANDOFF_OFF = only_one!("VAYUN_NATIVE_HANDOFF", "tasks from other agents");
    HANDOFF_PREVIEW = only_one!("VAYUN_NATIVE_HANDOFF_PREVIEW", "Guide and Dry run for other agents");
    HANDOFF_PICTURES_VALUE = "VAYUN_NATIVE_HANDOFF_VISUAL must be 1 for pictures or 0 for text. Correct or remove it, then restart Vayun.";
    HANDOFF_PICTURES_OFF = "VAYUN_NATIVE_HANDOFF_VISUAL is 0, so tasks from other agents get no pictures, which background work needs. Remove it, then restart Vayun.";
    HANDOFF_BACKGROUND = "VAYUN_NATIVE_HANDOFF_BACKGROUND is not gestures, editor or multi-editor, which turns off background tasks from other agents. Correct or remove it, then restart Vayun.";
    HANDOFF_CLOUD_OFF = only_one!("VAYUN_NATIVE_CLOUD_HANDOFF", "cloud models for tasks from other agents");
    HOSTED_PICTURES_OFF = only_one!("VAYUN_HOSTED_PICTURES", "pictures for models that run elsewhere, which background work needs");

    WINDOW_CONTROLS_OFF = "VAYUN_WINDOW_CONTROLS is set to something other than 1, so a model that takes no pictures cannot work in background windows. Remove it, then restart Vayun, or choose a model that accepts images, such as qwen3-vl or gemma3 on this PC, in Settings → Models.";

    // A single confined task.
    POLICY_BAR = "VAYUN_TASK_POLICY allows one task from the bar only. Remove it and restart Vayun to take tasks from other agents.";
    POLICY_USED = "VAYUN_TASK_POLICY covers one task and its follow-ups. Go on in that task, or restart Vayun for a new one.";
    POLICY_PROFILE = "VAYUN_TASK_POLICY needs Private mode with one app picked and a model on this PC without a key: Ollama, LM Studio or a server of your own. Check both in Settings.";
    POLICY_REQUEST = "VAYUN_TASK_POLICY only reads one app. Choose Act, Guide or Dry run and write the request as plain text.";
    POLICY_VOICE = "VAYUN_TASK_POLICY turns off voice conversations. Remove it and restart Vayun to use them.";

    // The model.
    LOCAL_MODEL = "The saved local model cannot be used. Choose an Ollama or LM Studio model that runs on this PC in Settings → Models.";
    CLOUD_MODEL = "The saved model cannot run tasks in this build. Choose another one in Settings → Models.";

    // The settings and the mode.
    NO_PRIVATE_APP = "Private mode is on and no app is picked. Pick one in Settings → Privacy and safety.";
    PRIVATE_APP = "The app picked for Private mode has a name this build cannot use. Pick it again in Settings → Privacy and safety.";
    PIXELS_BACKGROUND = "Visible pixels only is on, so Vayun works only in the window in front. Choose Act instead of Background and turn off “Send input directly to controls (Windows)”, or turn off “Visible pixels only”, in Settings → Privacy and safety.";
    MCP_OFF = "Tasks from other agents are off. Turn on “Let other agents use Vayun (MCP)” in Settings first.";
    CLASSIC = "Classic takes only new requests from the bar. Remove VAYUN_AGENT and restart Vayun for other tasks.";
    CLASSIC_PROFILE = "Classic needs a local Ollama or LM Studio model, and works without Private mode, Background mode and other launcher variables. Check them, or remove VAYUN_AGENT and restart Vayun.";

    // Cloud voice.
    VOICE_PRIVATE = "Cloud voice is off in Private mode.";
    VOICE_DEMO = "Demo has no Cloud voice. Choose a task model in Settings → Models first.";
    VOICE_SOURCE = "Choose Gemini, OpenAI, OpenRouter or Qwen audio in the voice panel first.";
    VOICE_PICTURES = "The saved picture choice differs. Tick the box again, then turn Cloud voice on.";
    VOICE_ANSWERS = "“Approve confirmations by voice” is off in the saved settings. Turn it on there again.";
    VOICE_REQUEST = "Cloud voice could not start with these settings. Open the voice panel and turn it on again.";

    // The request.
    NOTES = "Your saved notes for apps cannot go with this request. Shorten or remove them in Settings → Notes for one app, or write the request without the name of the app.";
    REQUEST = "This request has text or options that no worker here takes. Write it again as plain text of up to 16 KB.";
    SCRIPT = "The Demo plays its script only in Act, Guide or Dry run mode. Choose one of them.";
    LOCATE = "/locate, /locate-click and /watch_and_click need a new typed Act request (/locate App | target), a local model, VAYUN_NATIVE_LOCATOR unset or 1, and for clicks VAYUN_NATIVE_LOCATOR_CLICK=1 or VAYUN_NATIVE_WATCH_AND_CLICK=1. Turn off microphone, Cloud voice, Private mode, Background and Send input directly to controls.";
    LOCATE_REMOTE = "/locate, /locate-click and /watch_and_click run only from the bar on this computer.";
}
