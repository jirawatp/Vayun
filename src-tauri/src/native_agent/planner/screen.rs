//! What a model that sees the window in front hears of the whole screen. It
//! names the screen like an app, so everything that holds for a picture and
//! the points in it holds here too.
use super::super::desktop::WHOLE;

pub(super) fn rule() -> String {
    format!(
        "\nIf the task needs something that no window of one app shows, such as the taskbar, its icons or the \
         desktop, read \"{WHOLE}\" in place of an app name. The user is asked to share everything visible on that \
         screen, so prefer one app. On that picture use only click, double_click and right_click, with the same \
         name as app. For anything else read the app by its own name."
    )
}

/// One step at a time there, and no tool that needs the window of one app.
pub(super) fn alone(app: &str) -> bool {
    app == WHOLE
}
