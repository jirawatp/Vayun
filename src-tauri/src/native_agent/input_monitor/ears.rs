//! The person may speak between a yes and the input it is for.
use std::cell::RefCell;

/// Whoever begins to speak after a yes may be saying "stop". So the step goes no further, as with
/// `before_dispatch` in authorizer.py.
pub(in crate::native_agent) const SPOKEN: &str =
    "The user began to speak, so this step did not run. No input was sent.";

type Ears = Box<dyn Fn() -> bool>;

thread_local! {
    static EARS: RefCell<Option<Ears>> = const { RefCell::new(None) };
}

/// For the time of one step.
pub(in crate::native_agent) struct Listening(());

pub(in crate::native_agent) fn listen(speaks: impl Fn() -> bool + 'static) -> Listening {
    EARS.set(Some(Box::new(speaks)));
    Listening(())
}

impl Drop for Listening {
    fn drop(&mut self) {
        EARS.set(None);
    }
}

/// Refuses while the person speaks. Asked last, after each wait for the hand.
pub(in crate::native_agent) fn quiet() -> Result<(), &'static str> {
    let speaks = EARS.with_borrow(|ears| ears.as_ref().is_some_and(|speaks| speaks()));
    if speaks {
        return Err(SPOKEN);
    }
    Ok(())
}
