//! Both executable entry points serve MCP directly on the caller's pipes.
use std::ffi::OsString;
use std::io::{self, Write};

const FLAG: &str = "--mcp";
const PRINT_CONFIG_FLAG: &str = "--print-config";

/// The arguments meant for the MCP server when the command line starts with `--mcp`, or the first one that is not Unicode.
pub fn arguments(command_line: &[OsString]) -> Option<Result<Vec<String>, OsString>> {
    after_flag(FLAG, command_line)
}

/// The arguments after `flag` when the command line starts with it, or the first one that is not Unicode.
pub fn after_flag(flag: &str, command_line: &[OsString]) -> Option<Result<Vec<String>, OsString>> {
    match command_line {
        [first, rest @ ..] if first == flag => {
            Some(rest.iter().map(|argument| argument.clone().into_string()).collect())
        }
        _ => None,
    }
}

/// Whether the MCP arguments ask only for the client entries, as in `--mcp --print-config`.
pub fn print_config_asked(arguments: &[String]) -> bool {
    matches!(arguments, [only] if only == PRINT_CONFIG_FLAG)
}

/// Whether `--print-config` appears with other arguments, as in `--mcp --print-config --tools drive`.
/// That is a usage error rather than a server start, so a mistyped print request never starts the server.
pub fn print_config_with_other_arguments(arguments: &[String]) -> bool {
    arguments.len() > 1 && arguments.iter().any(|argument| argument == PRINT_CONFIG_FLAG)
}

/// Only the absence of the MCP flag permits the desktop app to start.
/// Invalid arguments never select a different server or open the GUI.
pub fn launch(command_line: &[OsString]) -> Option<i32> {
    Some(match arguments(command_line)? {
        Ok(args) if print_config_asked(&args) => print_config(),
        Ok(args) if print_config_with_other_arguments(&args) => print_config_usage_error(),
        Ok(args) => crate::mcp_native::entry(&args),
        Err(_) => {
            diagnostic!("Vayun --mcp: expected Unicode arguments");
            2
        }
    })
}

/// Reports `--print-config` combined with other arguments and returns the usage-error exit code.
pub fn print_config_usage_error() -> i32 {
    diagnostic!(
        "Vayun {FLAG} {PRINT_CONFIG_FLAG}: {PRINT_CONFIG_FLAG} takes no other arguments. \
         Use {FLAG} {PRINT_CONFIG_FLAG} on its own to print the client entries."
    );
    2
}

/// Prints the MCP entry for Claude Code, Codex and Cursor with this binary's full path, without starting
/// the server, and returns the exit code this process should end with.
pub fn print_config() -> i32 {
    match std::env::current_exe() {
        Ok(executable) => match executable.to_str() {
            Some(path) => i32::from(
                io::stdout()
                    .lock()
                    .write_all(config_text(path, cfg!(windows)).as_bytes())
                    .is_err(),
            ),
            None => {
                diagnostic!(
                    "Vayun {FLAG} {PRINT_CONFIG_FLAG}: this program's path is not valid Unicode: {executable:?}"
                );
                1
            }
        },
        Err(error) => {
            diagnostic!("Vayun {FLAG} {PRINT_CONFIG_FLAG}: could not find this program's path: {error}");
            1
        }
    }
}

/// The entries a person pastes into each client, with `executable` quoted for the shell, TOML and JSON.
fn config_text(executable: &str, windows: bool) -> String {
    format!(
        "\
Claude Code:
claude mcp add vayun -- {} --mcp

Codex (config.toml):
[mcp_servers.vayun]
command = {}
args = [\"--mcp\"]
tool_timeout_sec = 600

Cursor (mcp.json):
{{
  \"mcpServers\": {{
    \"vayun\": {{
      \"command\": {},
      \"args\": [\"--mcp\"]
    }}
  }}
}}
",
        shell_word(executable, windows),
        toml_string(executable, windows),
        serde_json::to_string(executable).expect("a string always serialises as JSON"),
    )
}

/// `executable` as one word for the shell the Claude Code command is pasted into: PowerShell on Windows,
/// a POSIX shell elsewhere.
fn shell_word(executable: &str, windows: bool) -> String {
    if windows {
        // PowerShell keeps backslashes inside double quotes; a backtick escapes the characters it expands.
        let mut quoted = String::from("\"");
        for character in executable.chars() {
            if matches!(character, '`' | '"' | '$') {
                quoted.push('`');
            }
            quoted.push(character);
        }
        quoted.push('"');
        quoted
    } else if !executable.is_empty()
        && executable
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_@%+=:,./-".contains(character))
    {
        executable.to_string()
    } else {
        format!("'{}'", executable.replace('\'', "'\\''"))
    }
}

/// `executable` as a TOML string: a single-quoted literal on Windows, so backslashes stay as they are,
/// unless the path itself holds a single quote or a control character, which a literal cannot.
fn toml_string(executable: &str, windows: bool) -> String {
    if windows
        && !executable
            .chars()
            .any(|character| character == '\'' || character.is_control())
    {
        return format!("'{executable}'");
    }
    let mut quoted = String::from("\"");
    for character in executable.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\u{8}' => quoted.push_str("\\b"),
            '\t' => quoted.push_str("\\t"),
            '\n' => quoted.push_str("\\n"),
            '\u{c}' => quoted.push_str("\\f"),
            '\r' => quoted.push_str("\\r"),
            character if character.is_control() => quoted.push_str(&format!("\\u{:04X}", character as u32)),
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn the_flag_alone_asks_for_the_mcp_server_with_no_arguments() {
        assert_eq!(arguments(&line(&["--mcp"])), Some(Ok(vec![])));
    }

    #[test]
    fn what_follows_the_flag_goes_to_the_mcp_server() {
        let command_line = line(&["--mcp", "--tools", "drive"]);
        assert_eq!(arguments(&command_line), Some(Ok(strings(&["--tools", "drive"]))));
    }

    #[cfg(unix)]
    #[test]
    fn an_argument_that_is_not_unicode_is_named() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(b"--tools=\xff".to_vec());
        let command_line = vec![OsString::from("--mcp"), bad.clone()];
        assert_eq!(arguments(&command_line), Some(Err(bad)));
    }

    #[cfg(unix)]
    #[test]
    fn an_app_argument_that_is_not_unicode_starts_the_app() {
        use std::os::unix::ffi::OsStringExt;
        assert_eq!(arguments(&[OsString::from_vec(b"\xff".to_vec())]), None);
    }

    #[test]
    fn without_the_flag_first_the_app_starts() {
        assert_eq!(arguments(&[]), None);
        assert_eq!(arguments(&line(&["--tools", "--mcp"])), None);
    }

    #[test]
    fn print_config_is_asked_for_on_its_own() {
        assert!(print_config_asked(&strings(&["--print-config"])));
        assert!(!print_config_asked(&[]));
        assert!(!print_config_asked(&strings(&["--print-config", "--tools", "drive"])));
        assert!(!print_config_asked(&strings(&["--tools", "drive"])));
    }

    #[test]
    fn print_config_with_other_arguments_is_a_usage_error_not_a_server_start() {
        assert!(print_config_with_other_arguments(&strings(&[
            "--print-config",
            "--tools",
            "drive"
        ])));
        assert!(print_config_with_other_arguments(&strings(&[
            "--tools",
            "drive",
            "--print-config"
        ])));
        assert!(!print_config_with_other_arguments(&strings(&["--print-config"])));
        assert!(!print_config_with_other_arguments(&strings(&["--tools", "drive"])));
        assert!(!print_config_with_other_arguments(&[]));
        assert_eq!(print_config_usage_error(), 2);
    }

    #[test]
    fn a_windows_path_with_spaces_is_quoted_for_every_client() {
        let executable = r"C:\Users\A B\AppData\Local\Vayun\vayun.exe";
        assert_eq!(
            config_text(executable, true),
            "\
Claude Code:
claude mcp add vayun -- \"C:\\Users\\A B\\AppData\\Local\\Vayun\\vayun.exe\" --mcp

Codex (config.toml):
[mcp_servers.vayun]
command = 'C:\\Users\\A B\\AppData\\Local\\Vayun\\vayun.exe'
args = [\"--mcp\"]
tool_timeout_sec = 600

Cursor (mcp.json):
{
  \"mcpServers\": {
    \"vayun\": {
      \"command\": \"C:\\\\Users\\\\A B\\\\AppData\\\\Local\\\\Vayun\\\\vayun.exe\",
      \"args\": [\"--mcp\"]
    }
  }
}
"
        );
    }

    #[test]
    fn a_windows_path_with_a_single_quote_uses_a_toml_basic_string() {
        let text = config_text(r"C:\Users\O'Brien\Vayun\vayun.exe", true);
        assert!(
            text.contains(r#"command = "C:\\Users\\O'Brien\\Vayun\\vayun.exe""#),
            "{text}"
        );
    }

    #[test]
    fn a_unix_path_with_spaces_and_a_single_quote_is_quoted_for_every_client() {
        let text = config_text("/Users/A B/it's/vayun", false);
        assert!(
            text.contains("claude mcp add vayun -- '/Users/A B/it'\\''s/vayun' --mcp"),
            "{text}"
        );
        assert!(text.contains("command = \"/Users/A B/it's/vayun\""), "{text}");
        assert!(text.contains("\"command\": \"/Users/A B/it's/vayun\""), "{text}");
    }

    #[test]
    fn a_plain_unix_path_needs_no_shell_quotes() {
        let text = config_text("/usr/bin/vayun", false);
        assert!(text.contains("claude mcp add vayun -- /usr/bin/vayun --mcp"), "{text}");
        assert!(text.contains("command = \"/usr/bin/vayun\""), "{text}");
    }

    #[test]
    fn only_a_non_mcp_command_can_continue_to_the_desktop() {
        assert_eq!(launch(&[]), None);
        assert_eq!(launch(&line(&["--doctor"])), None);
        for args in [
            vec!["--mcp", "--tools", "unsupported"],
            vec!["--mcp", "--tools="],
            vec!["--mcp", "--tools", "handoff", "--unknown"],
            vec!["--mcp", "--doctor"],
        ] {
            assert_eq!(launch(&line(&args)), Some(2));
        }
    }
}
