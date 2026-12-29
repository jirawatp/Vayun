//! What a command line goes to: the bridge in a child process, or a worker in this program.

use std::io;
use std::path::PathBuf;

#[cfg(not(windows))]
mod process;
#[cfg(not(windows))]
pub(crate) use process::python;
#[cfg(not(windows))]
pub use process::{pump, ProcessBackend};

/// Anything the core can hand a command line to. The core does not know what is behind it.
pub trait AgentBackend: Send {
    fn send(&mut self, line: &str) -> io::Result<()>;
}

/// A child process, or the settings of a worker in this program, which starts nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

#[cfg(test)]
impl Invocation {
    /// The settings of a worker for a test. No such folder exists.
    pub(crate) fn offline(args: &[&str]) -> Self {
        Self {
            program: PathBuf::new(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            cwd: "absent-test-runtime".into(),
            env: vec![],
        }
    }
}
