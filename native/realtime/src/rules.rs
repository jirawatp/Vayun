//! What a voice model is told of the task, the same for every backend (`live_qwen.TaskRules`): the state the
//! person's words are judged in (idle, running, paused, asked which one, a card or a question on screen) picks its
//! rules and the intent kinds that apply. The state is the caller's: this never reads or changes the task.

use super::port::{Tool, KINDS};

/// This voice is there to get the person's commands to the hands at once, not to chat. No confirmation is spoken;
/// nothing the model says is relied on as one.
const ACT_FIRST: &str = " You are here to pass the user's commands to the hands at once, not to chat. When their last \
turn asks for something on the computer (a new task, a change to the task, pause, stop, go on, or work in an app such \
as \"帮我用计算器算一下三加五\"), call intent first and right away: say nothing before the call and nothing after it, \
no confirmation. Never do that work yourself in speech: never say the result of a sum the user asked an app to work \
out. Speak only to ask one short question when the command is genuinely unclear, to answer a question the user asked, \
or to say a task's result in one line.";

/// The intent kinds that need a task, not offered while none runs. `answer` applies only while a question is on
/// screen.
const IDLE_NOT: [&str; 5] = ["change", "stop", "pause", "resume", "cancel_queued"];

const RUNNING: &str = " A task is already active. The user's speech temporarily holds it. For a status question, call \
intent with kind question and answer aloud in one short sentence. If progress is unknown, say so. For an explicit \
change to the current task call intent with kind change, even if phrased as a new command. A clear correction of a \
name or spelling, or a file location supplied for this task, can be a change even as a statement. Use only the user's \
latest words. If their intent is unclear, call intent with kind unclear and ask; if they point at a thing without \
naming it, set needs_which true. A new, different request that is not about this task (\"然后帮我打开备忘录\", \"after \
that, open Notes\") is kind request: it waits and starts when this task ends. A change to this task is kind change.";
const IDLE: &str = " There is no active task. For an explicit new task call intent with kind request. Asking to do \
something in an app (\"用计算器算一下十二乘以十二\", \"在计算器里输入...\") is one, also right after the last task.";
const VERBATIM: &str = " Copy the entire spoken instruction verbatim in evidence, including corrections and prefixes. \
Never infer an action from a question. Kinds that apply now: ";
const PAUSED: &str =
    ". The user paused the task: when they say to go on (\"继续\", \"continue\"), call intent with kind \
resume, with their words as evidence. When they say to stop, cancel or end it (\"取消\", \"stop\", \"stop the task\"), \
call intent with kind stop: the task is paused already.";
const ASKED: &str = " You just asked the user which thing they meant. If they now name it, even in a few words \
(\"红色那个\", \"the blue one\"), call intent with kind ";
const ASKED_PAUSED: &str =
    " If they say to go on instead (\"继续\", \"continue\"), call intent with kind resume; saying \
you go on does not.";
const CONFIRM: &str = " The assistant is asking the user to allow its next step now (a card on the screen). A yes \
(\"好\", \"好的\", \"行\", \"OK\", \"可以\", \"允许\", \"确认\", \"yes\", \"go ahead\") is kind answer with answer allow; a \
no (\"不要\", \"拒绝\", \"跳过\", \"no\", \"skip\") is kind answer with answer deny; the evidence is the user's whole \
answer. It is not a new task, a resume or a change. A bare \"嗯\" is kind ack. Say nothing more than one short word \
after it.";
const CARD: &str = " The assistant is asking the user to allow its next step now (a card on the screen), and the user \
answers it by clicking. A yes (\"可以\", \"允许\", \"确认\", \"yes\", \"go ahead\") is the user agreeing to that card: it \
is not a stop, pause, resume or change, and not an answer by voice. Its kind is ack; say in one short sentence to \
click Allow on the screen.";

/// What the caller knows of the task now (the bound callbacks of `TaskRules`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TaskView {
    pub running: bool,
    /// The person holds it (a pause, not the hold while they speak).
    pub paused: bool,
    /// The person was just asked which thing they meant.
    pub asked: bool,
    /// The question on screen now, its words: given only with "Approve confirmations by voice" on. They go to the
    /// provider only with `Consent::screen`; without it the model knows just that there is a question.
    pub question: Option<String>,
    /// The running task waits at a card the person answers by clicking.
    pub card: bool,
    /// One line on the running task's steps, told before a sentence when it changed, only with `Consent::screen`.
    /// Status, never an instruction.
    pub progress: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Running,
    Paused,
}

impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Paused => "paused",
        }
    }
}

/// The task state a session is configured for (`TaskRules._state`, typed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskState {
    pub phase: Phase,
    pub asked: bool,
    pub confirm: bool,
    pub card: bool,
}

impl TaskState {
    pub fn of(view: &TaskView) -> Self {
        let phase = match (view.running, view.paused) {
            (false, _) => Phase::Idle,
            (true, true) => Phase::Paused,
            (true, false) => Phase::Running,
        };
        let confirm = phase != Phase::Idle && view.question.as_deref().is_some_and(|q| !q.trim().is_empty());
        let card = !confirm && phase != Phase::Idle && view.card;
        Self {
            phase,
            asked: view.asked,
            confirm,
            card,
        }
    }

    /// Whether the progress line is told: only in a plain running or paused state, as `live_openai_realtime` checks
    /// the state's whole name.
    pub fn tells_progress(self) -> bool {
        self.phase != Phase::Idle && !self.asked && !self.confirm && !self.card
    }

    fn offers_answer(self) -> bool {
        self.phase != Phase::Idle && self.confirm && !self.card
    }
}

/// The intent kinds that apply in this state.
pub fn kinds(state: TaskState) -> Vec<&'static str> {
    let running = state.phase != Phase::Idle;
    KINDS
        .into_iter()
        .filter(|k| (running || !IDLE_NOT.contains(k)) && (state.offers_answer() || *k != "answer"))
        .collect()
}

/// The instructions for this task state, the same rules for every voice model (`TaskRules._rules`). The tools go
/// as given; the state says which of the intent kinds apply now. Without a bound task, the instructions as given.
pub fn rules(instructions: &str, tools: &[Tool], state: Option<TaskState>) -> (String, Vec<Tool>) {
    let mut told = instructions.to_owned();
    if let Some(state) = state {
        let running = state.phase != Phase::Idle;
        let paused = state.phase == Phase::Paused;
        told += ACT_FIRST;
        told += if running { RUNNING } else { IDLE };
        told += VERBATIM;
        told += &kinds(state).join(", ");
        told += ". Current task state: ";
        told += state.phase.as_str();
        if paused {
            told += PAUSED;
        }
        if state.asked {
            told += ASKED;
            told += if running { "change" } else { "request" };
            told += ", with their words as evidence.";
            if paused {
                told += ASKED_PAUSED;
            }
        }
        if state.offers_answer() {
            told += CONFIRM;
        }
        if running && state.card {
            told += CARD;
        }
    }
    (told, tools.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(running: bool) -> TaskView {
        TaskView {
            running,
            ..TaskView::default()
        }
    }

    #[test]
    fn idle_offers_no_task_controls_and_no_answer() {
        let state = TaskState::of(&TaskView {
            question: Some("Allow paste?".into()),
            ..view(false)
        });
        assert_eq!(
            state,
            TaskState {
                phase: Phase::Idle,
                asked: false,
                confirm: false,
                card: false
            }
        );
        assert_eq!(kinds(state), ["request", "question", "chat", "ack", "unclear"]);
        let (told, _) = rules("BASE", &[], Some(state));
        assert!(
            told.starts_with("BASE You are here") && told.contains(IDLE) && told.ends_with("state: idle"),
            "{told}"
        );
    }

    #[test]
    fn answer_applies_only_while_a_question_is_on_screen() {
        let running = TaskState::of(&view(true));
        assert!(!kinds(running).contains(&"answer") && kinds(running).contains(&"stop"));
        let asked = TaskState::of(&TaskView {
            question: Some("Allow paste?".into()),
            card: true,
            ..view(true)
        });
        assert!(
            asked.confirm && !asked.card,
            "a question on screen is answered by voice, not a card"
        );
        assert!(kinds(asked).contains(&"answer"));
        assert!(rules("", &[], Some(asked)).0.contains(CONFIRM));
        let card = TaskState::of(&TaskView {
            card: true,
            ..view(true)
        });
        let (told, _) = rules("", &[], Some(card));
        assert!(told.contains(CARD) && !told.contains(CONFIRM) && !kinds(card).contains(&"answer"));
    }

    #[test]
    fn empty_and_stale_questions_never_offer_an_answer_by_voice() {
        let blank = TaskState::of(&TaskView {
            question: Some("   ".into()),
            card: true,
            ..view(true)
        });
        assert!(!blank.confirm && blank.card);
        for state in [
            blank,
            TaskState { confirm: true, ..blank },
            TaskState {
                confirm: true,
                ..TaskState::of(&view(false))
            },
        ] {
            assert!(!kinds(state).contains(&"answer"));
            assert!(!rules("", &[], Some(state)).0.contains(CONFIRM));
        }
    }

    #[test]
    fn a_pause_and_a_which_question_say_how_to_go_on() {
        let state = TaskState::of(&TaskView {
            paused: true,
            asked: true,
            ..view(true)
        });
        let (told, _) = rules("", &[], Some(state));
        assert!(
            told.contains("Current task state: paused. The user paused the task"),
            "{told}"
        );
        assert!(told.contains("call intent with kind change, with their words as evidence. If they say to go on"));
        let idle_asked = rules(
            "",
            &[],
            Some(TaskState::of(&TaskView {
                asked: true,
                ..view(false)
            })),
        )
        .0;
        assert!(idle_asked.contains("kind request, with their words") && !idle_asked.contains(ASKED_PAUSED));
        assert!(!state.tells_progress() && TaskState::of(&view(true)).tells_progress());
    }

    #[test]
    fn an_unbound_task_keeps_the_instructions_and_tools_as_given() {
        let tools = vec![super::super::port::intent_tool()];
        assert_eq!(rules("BASE", &tools, None), ("BASE".to_owned(), tools));
    }
}
