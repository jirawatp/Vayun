//! The numbered controls that go with the picture of an approved window. They
//! come from the same read and belong to the same observation, so a number is
//! proved like one of a list that went alone.
use super::Desktop;

impl Desktop {
    /// Whether the next picture of a window brings its controls. The session
    /// says so for each read, because its question named them.
    pub(in crate::native_agent) fn number_controls(&mut self, on: bool) {
        #[cfg(windows)]
        {
            self.beside = on && !self.door.closed();
        }
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            script.numbered = on;
        }
        #[cfg(not(any(windows, test)))]
        let _ = on;
    }

    /// The controls of the window whose picture was just taken. `None` if the
    /// app names nothing in it: then the picture goes alone.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(in crate::native_agent) fn numbered_controls(&self) -> Option<super::WindowList> {
        #[cfg(test)]
        if let Some(script) = &self.script {
            return script.beside();
        }
        let front = self.seen.as_ref().and_then(|seen| {
            let app = seen.app.as_deref()?;
            Some(seen.controls.as_ref()?.beside(app, &seen.image))
        });
        front.or_else(|| self.directed.as_ref()?.beside())
    }
}
