//! The decision table of bridge/openskydive_bridge/gate.py for the typed
//! actions of this worker. No engine calls it. The native worker asks before
//! every read and every input, whatever this table says, which is stricter.
//! It is here so that the maintainers can compare the two and decide.
use super::commitment::{label::risky_element, risky_words};
use crate::mcp_native::action;
use serde_json::Value;

/// Also what an MCP client is told in the Python worker.
const NO_TAKEOVER: &str = "Windows background input is on. Use App or Element only. \
    If the control cannot accept directed input, stop and tell the user.";
const OTHER_APP: &str = "Only the shared app may be used in Private mode.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Allow,
    Confirm,
    /// Never run in this mode. It is shown as a plan or a guide instead.
    Refuse,
    /// Outside what the person shares, with the reason for the agent.
    OutOfScope(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope<'a> {
    EveryApp,
    OneApp(&'a str),
    /// A task policy: the named app, and every step is asked for.
    Policy(&'a str),
}

pub(super) struct Gate<'a> {
    pub(super) act: bool,
    pub(super) scope: Scope<'a>,
    /// Ask before a step that looks risky or takes over the mouse and keys.
    pub(super) confirm: bool,
    pub(super) confirm_all: bool,
    pub(super) background_input: bool,
}

/// One step, as the agent described it and as the window showed it.
#[derive(Clone, Copy)]
pub(super) struct Step<'a> {
    pub(super) title: &'a str,
    pub(super) action: &'a Value,
    /// What the last read showed on the element the action names.
    pub(super) label: &'a str,
    /// The agent itself marked the step.
    pub(super) risky: bool,
    /// Repeated clicking that holds the mouse for a while.
    pub(super) always_ask: bool,
}

pub(super) fn is_input(action: &Value) -> bool {
    !matches!(action["kind"].as_str(), Some("read" | "list_apps"))
}

/// Input that names no app goes to whatever is in front.
pub(super) fn takes_over_input(action: &Value) -> bool {
    is_input(action) && !action["app"].is_string()
}

/// Whether the person is asked before this step. Best effort: it reads the
/// words the model chose and what the window showed. An unknown action asks.
pub(super) fn needs_confirmation(title: &str, action: &Value, label: &str) -> bool {
    is_input(action)
        && (takes_over_input(action)
            || risky_words(title)
            || risky_element(label)
            || action::render(action).is_none_or(|code| risky_words(&code)))
}

impl Gate<'_> {
    /// One yes for a series of clicks conflicts with a yes for each step.
    pub(super) fn allows_repeat(&self) -> bool {
        !self.confirm_all && !matches!(self.scope, Scope::Policy(_))
    }

    pub(super) fn check(&self, step: Step<'_>) -> Decision {
        let input = is_input(step.action);
        // Shown as the plan or the guide, whatever it would reach.
        if input && !self.act {
            return Decision::Refuse;
        }
        if let Scope::OneApp(app) | Scope::Policy(app) = self.scope {
            if app.is_empty() || step.action["app"].as_str() != Some(app) {
                return Decision::OutOfScope(OTHER_APP);
            }
        }
        // Never ask for a takeover that background input will not perform.
        if self.background_input && takes_over_input(step.action) {
            return Decision::OutOfScope(NO_TAKEOVER);
        }
        if matches!(self.scope, Scope::Policy(_)) {
            return Decision::Confirm; // Even a read shares data.
        }
        if !input {
            return Decision::Allow;
        }
        let looks_risky = || step.risky || needs_confirmation(step.title, step.action, step.label);
        if step.always_ask || self.confirm_all || (self.confirm && looks_risky()) {
            Decision::Confirm
        } else {
            Decision::Allow
        }
    }
}

#[cfg(test)]
mod tests {
    //! The cases of bridge/tests/test_gate.py and test_risky_elsewhere.py that
    //! a typed action can express. Python source that reaches the mouse in an
    //! unusual way has no counterpart: this worker never runs source.
    use super::*;
    use serde_json::json;

    fn click() -> Value {
        json!({"version":1,"kind":"click","app":"Mail","element":3})
    }

    fn read() -> Value {
        json!({"version":1,"kind":"read","app":"Mail"})
    }

    fn anywhere() -> Value {
        json!({"version":1,"kind":"click","x":10,"y":20})
    }

    fn gate(act: bool, confirm: bool, confirm_all: bool) -> Gate<'static> {
        Gate {
            act,
            scope: Scope::EveryApp,
            confirm,
            confirm_all,
            background_input: false,
        }
    }

    fn step<'a>(title: &'a str, action: &'a Value) -> Step<'a> {
        Step {
            title,
            action,
            label: "",
            risky: false,
            always_ask: false,
        }
    }

    #[test]
    fn calls_that_send_input_are_told_from_looks_and_an_unknown_one_counts_as_input() {
        for kind in [
            "click",
            "double_click",
            "right_click",
            "drag",
            "scroll",
            "type",
            "key",
            "new",
        ] {
            assert!(is_input(&json!({"kind":kind,"app":"Mail"})), "{kind}");
        }
        assert!(is_input(&json!({})) && needs_confirmation("Look", &json!({"kind":"new","app":"Mail"}), ""));
        assert!(!is_input(&read()) && !is_input(&json!({"version":1,"kind":"list_apps"})));
        assert!(takes_over_input(&anywhere()) && !takes_over_input(&click()) && !takes_over_input(&read()));
    }

    #[test]
    fn risky_titles_ask_and_ordinary_ones_do_not() {
        for title in [
            "Send the reply",
            "Sending email to Mara",
            "Delete the file",
            "Empty the Trash",
            "Pay the invoice",
            "Confirm purchase",
            "Submit the order",
            "Enter the password",
            "Type the passcode",
            "Expedite the order",
            "点击付费加急",
            "加急处理这一单",
            "付費下載",
            "Envía el formulario",
            "Soumettre le formulaire",
            "Formular absenden",
            "提交表单",
            "送信する",
            "제출",
            "Jetzt bezahlen",
            "Отправить ответ Маре",
            "Подтвердить оплату",
        ] {
            assert!(needs_confirmation(title, &click(), ""), "{title}");
            assert!(!needs_confirmation(title, &read(), ""), "a look never asks: {title}");
        }
        for title in [
            "Clicking Export",
            "Reading the window",
            "Open the Sent folder",
            "Scroll down",
            "Pulsa el botón",
            "按 7",
            "Confirm the display shows 84",
            "Zahlen eingeben",
            "删除线",
        ] {
            assert!(!needs_confirmation(title, &click(), ""), "{title}");
        }
        assert!(
            needs_confirmation("Click Save", &anywhere(), ""),
            "it takes over whatever its title"
        );
    }

    #[test]
    fn a_risky_word_in_the_typed_text_or_on_the_element_asks_with_a_bland_title() {
        let send = json!({"version":1,"kind":"type","app":"Mail","text":"Send it"});
        let price = json!({"version":1,"kind":"type","app":"Mail","text":"¥30"});
        assert!(needs_confirmation("Typing", &send, "") && !needs_confirmation("Typing", &price, ""));
        for text in ["输入确认码 확인", "Подтвердите код", "पुष्टि"] {
            let code = json!({"version":1,"kind":"type","app":"Mail","text":text});
            assert!(!needs_confirmation("Type the code", &code, ""), "{text}");
        }
        for label in [
            "button \"Enviar\"",
            "button Отправить",
            "button Оформить заказ",
            "button हटाएँ",
            "button Confirm",
            "按钮 确定",
            "row (clickable) Delete account",
            "button \"加急 +¥30\"",
            "button \"US$5 more\"",
            "check box \"Gift wrap (+$5)\"",
            "row \"Coffee mug ¥30\"\nbutton \"加急 +¥30\"",
        ] {
            assert!(needs_confirmation("Clicking the button", &click(), label), "{label}");
        }
        for label in [
            "row \"Coffee mug ¥30\"",
            "static text \"Total: $5\"",
            "button \"Step 2 of 5\"",
            "text field पासवर्ड",
            "link Forgot password?",
            "button Отмена",
            "按钮 删除线",
        ] {
            assert!(!needs_confirmation("Clicking the button", &click(), label), "{label}");
        }
    }

    #[test]
    fn the_settings_table() {
        use Decision::{Allow, Confirm, Refuse};
        let (click, read, anywhere) = (click(), read(), anywhere());
        for (title, action, act, confirm, all, expected) in [
            ("Clicking Export", &click, true, true, false, Allow),
            ("Send the reply", &click, true, true, false, Confirm),
            ("Send the reply", &click, true, false, false, Allow),
            ("Click the blue button", &click, true, true, true, Confirm),
            ("Click the blue button", &click, true, false, true, Confirm),
            ("Click Save", &anywhere, true, true, false, Confirm),
            ("Click Save", &anywhere, true, false, false, Allow),
            ("Reading the window", &read, true, true, true, Allow),
            ("Clicking Export", &click, false, true, false, Refuse),
            ("Clicking Export", &click, false, true, true, Refuse),
            ("Reading the window", &read, false, true, false, Allow),
        ] {
            assert_eq!(gate(act, confirm, all).check(step(title, action)), expected, "{title}");
        }
        assert!(gate(true, true, false).allows_repeat() && !gate(true, true, true).allows_repeat());
    }

    #[test]
    fn a_step_the_agent_marked_follows_the_setting_and_a_long_hold_of_the_mouse_never_does() {
        let click = click();
        let mut marked = step("Clicking Export", &click);
        marked.risky = true;
        assert_eq!(gate(true, true, false).check(marked), Decision::Confirm);
        assert_eq!(gate(true, false, false).check(marked), Decision::Allow);
        let mut long = step("Clicking Export", &click);
        long.always_ask = true;
        assert_eq!(gate(true, false, false).check(long), Decision::Confirm);
        assert_eq!(gate(false, false, false).check(long), Decision::Refuse);
    }

    #[test]
    fn one_shared_app_keeps_looks_and_input_inside_it() {
        let (click, read, anywhere) = (click(), read(), anywhere());
        let outside = Decision::OutOfScope(OTHER_APP);
        for act in [true, false] {
            let mut one = gate(act, true, false);
            one.scope = Scope::OneApp("Mail");
            for other in [
                json!({"version":1,"kind":"read"}),
                json!({"version":1,"kind":"read","app":"mail"}),
            ] {
                assert_eq!(one.check(step("Look at the screen", &other)), outside);
            }
            assert_eq!(one.check(step("Read Mail", &read)), Decision::Allow);
            // Outside act mode a click is only shown, so nothing leaves.
            let expected = if act { outside } else { Decision::Refuse };
            assert_eq!(one.check(step("Click Export", &anywhere)), expected);
        }
        let mut one = gate(true, true, false);
        one.scope = Scope::OneApp("Mail");
        assert_eq!(one.check(step("Send the reply", &click)), Decision::Confirm);
        one.scope = Scope::OneApp("");
        assert!(matches!(one.check(step("Read", &read)), Decision::OutOfScope(_)));
    }

    #[test]
    fn a_policy_asks_for_every_step_and_background_input_never_takes_over() {
        let (click, read, anywhere) = (click(), read(), anywhere());
        let mut policy = gate(true, false, false);
        policy.scope = Scope::Policy("Mail");
        assert_eq!(policy.check(step("Read Mail", &read)), Decision::Confirm);
        assert_eq!(policy.check(step("Click", &click)), Decision::Confirm);
        assert!(!policy.allows_repeat());
        let mut quiet = gate(true, true, true);
        quiet.background_input = true;
        assert_eq!(quiet.check(step("Click", &anywhere)), Decision::OutOfScope(NO_TAKEOVER));
        assert_eq!(quiet.check(step("Click", &click)), Decision::Confirm);
        assert_eq!(
            quiet.check(step("Look", &json!({"version":1,"kind":"read"}))),
            Decision::Allow
        );
    }
}
