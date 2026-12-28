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

    // A single confined task.
    POLICY_BAR = "VAYUN_TASK_POLICY allows one task from the bar only. Remove it and restart Vayun to take tasks from other agents.";
    POLICY_USED = "VAYUN_TASK_POLICY covers one task. Restart Vayun for a new one.";
    POLICY_PROFILE = "VAYUN_TASK_POLICY needs Private mode with one app picked and a local Ollama or LM Studio model. Check both in Settings.";
    POLICY_REQUEST = "VAYUN_TASK_POLICY reads one picture for one new Act request. Choose Act and write the request as plain text.";

    // The model.
    LOCAL_MODEL = "The saved local model cannot be used. Choose an Ollama or LM Studio model that runs on this PC in Settings → Models.";
    CLOUD_MODEL = "The saved model cannot run tasks in this build. Choose another one in Settings → Models.";
    CLOUD_MODE = "The saved model runs only Act tasks in this build. Choose Act, or a local Ollama or LM Studio model in Settings → Models.";
    CUSTOM_MODEL = "A Custom server cannot run tasks from the bar in this build. Choose another provider in Settings → Models.";
    STREAMING = "The Streaming model cannot run tasks in this build. Choose another task model in Settings → Models.";
    REALTIME_MODE = "Qwen Omni runs only Act tasks here, without a background window. Choose Act, or another task model in Settings → Models.";
    REALTIME_HANDOFF = "Qwen Omni and Streaming cannot take tasks from other agents. Choose another task model in Settings → Models.";
    HANDOFF_CLOUD = "The saved cloud model takes only Act tasks from other agents. Ask for Act, or choose a local model in Settings → Models.";

    // The settings and the mode.
    NO_PRIVATE_APP = "Private mode is on and no app is picked. Pick one in Settings → Privacy and safety.";
    PRIVATE_APP = "The app picked for Private mode has a name this build cannot use. Pick it again in Settings → Privacy and safety.";
    PRIVATE_MODEL = "Private mode works only with a local Ollama or LM Studio model. Choose one in Settings → Models, or turn Private mode off.";
    PRIVATE_BACKGROUND = "Private mode cannot act in the background. Choose Act and turn off “Send input directly to controls”, or turn Private mode off.";
    PRIVATE_HANDOFF = "Private mode is on. Another agent can use the picked app step by step or ask for a dry run, but it cannot hand over an Act or Guide task.";
    NEEDS_PICTURES = "Background tasks need a local model that accepts images, such as qwen3-vl or gemma3. Choose one in Settings → Models. If yours accepts images, set VAYUN_LOCAL_VISUAL_AGENT to 1 and restart Vayun.";
    BACKGROUND_MODEL = "Background tasks need a local Ollama or LM Studio model that accepts images. Choose one in Settings → Models, or choose Act.";
    BACKGROUND_FOLLOW_UP = "A background task cannot be continued. Send it as a new request.";
    DIRECT_INPUT = "“Send input directly to controls” is on, and this model can only use the real mouse and keyboard. Turn the setting off, or choose a local model that accepts images.";
    MCP_OFF = "Tasks from other agents are off. Turn on “Let other agents use Vayun (MCP)” in Settings first.";
    CLASSIC = "Classic takes only new requests from the bar. Remove VAYUN_AGENT and restart Vayun for other tasks.";
    CLASSIC_PROFILE = "Classic needs a local Ollama or LM Studio model, and works without Private mode, Background mode and other launcher variables. Check them, or remove VAYUN_AGENT and restart Vayun.";
    HANDOFF_NEEDS_PICTURES = "A background task from another agent needs a local model that accepts images, such as qwen3-vl or gemma3. Choose one in Settings → Models. If yours accepts images, set VAYUN_NATIVE_HANDOFF_VISUAL to 1 and restart Vayun.";

    // Cloud voice.
    VOICE_PRIVATE = "Cloud voice is off in Private mode.";
    VOICE_DEMO = "Demo has no Cloud voice. Choose a task model in Settings → Models first.";
    VOICE_SOURCE = "Choose Gemini, OpenAI, OpenRouter or Qwen audio in the voice panel first.";
    VOICE_EXTRAS = "This voice supports audio only. Clear both screen options and turn off “Approve confirmations by voice” in Settings.";
    VOICE_REQUEST = "Cloud voice could not start with these settings. Open the voice panel and turn it on again.";

    // The request.
    REQUEST = "This request has text or options that no worker here takes. Write it again as plain text of up to 4 KB.";
    SCRIPT = "The Demo plays its script only in Act, Guide or Dry run mode. Choose one of them.";
    LOCATE = "/locate and /watch run only as a new Act request in the form “/locate App | target”, with a local Ollama or LM Studio model and VAYUN_NATIVE_LOCATOR set to 1. Private and Background tasks cannot use them.";
    LOCATE_REMOTE = "/locate and /watch run only from the bar on this computer.";
}
