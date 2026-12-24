//! A development switch: `VAYUN_HOME` keeps settings and data in one folder of your choosing,
//! so a demo or a recording never touches the real settings.

use std::path::PathBuf;

pub const VARIABLE: &str = "VAYUN_HOME";

/// The config and data folders: both the override when it is set, else the platform's own.
pub fn folders(home: Option<&str>, config: PathBuf, data: PathBuf) -> (PathBuf, PathBuf) {
    match home.filter(|h| !h.is_empty()) {
        Some(home) => (PathBuf::from(home), PathBuf::from(home)),
        None => (config, data),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn platform() -> (PathBuf, PathBuf) {
        (PathBuf::from("/cfg"), PathBuf::from("/data"))
    }

    #[test]
    fn without_the_variable_the_platform_folders_are_used() {
        let (config, data) = platform();
        assert_eq!(folders(None, config.clone(), data.clone()), (config, data));
    }

    #[test]
    fn an_empty_variable_counts_as_unset() {
        let (config, data) = platform();
        assert_eq!(folders(Some(""), config.clone(), data.clone()), (config, data));
    }

    #[test]
    fn with_the_variable_both_live_in_that_folder() {
        let (config, data) = platform();
        let home = PathBuf::from("/tmp/demo");
        assert_eq!(folders(Some("/tmp/demo"), config, data), (home.clone(), home));
    }
}
