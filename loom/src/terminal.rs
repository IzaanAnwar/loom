//! Opens a shell line in a new terminal tab (Ghostty, Terminal or iTerm on macOS). The line is typed into the
//! person's own shell, so the tab stays open in that folder when the program exits. Values reach AppleScript only
//! as `argv` items; the line must already be shell-quoted.

use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Terminal {
    Ghostty,
    Terminal,
    Iterm,
}

impl Terminal {
    pub fn name(self) -> &'static str {
        match self {
            Terminal::Ghostty => "ghostty",
            Terminal::Terminal => "terminal",
            Terminal::Iterm => "iterm",
        }
    }

    fn app(self) -> &'static str {
        match self {
            Terminal::Ghostty => "Ghostty.app",
            Terminal::Terminal => "Terminal.app",
            Terminal::Iterm => "iTerm.app",
        }
    }

    fn parse(s: &str) -> Option<Terminal> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ghostty" => Some(Terminal::Ghostty),
            "terminal" | "terminal.app" | "apple_terminal" => Some(Terminal::Terminal),
            "iterm" | "iterm2" | "iterm.app" => Some(Terminal::Iterm),
            _ => None,
        }
    }
}

/// The setting when set, else the terminal loom runs in, else Ghostty or iTerm when installed, else Terminal.
pub fn choose(setting: &str, term_program: Option<&str>, installed: &dyn Fn(Terminal) -> bool) -> Result<Terminal> {
    if !setting.trim().is_empty() {
        return Terminal::parse(setting).ok_or_else(|| {
            Error::usage(format!("session.terminal is {setting:?}: ghostty, terminal or iterm (empty: pick one)"))
        });
    }
    if let Some(t) = term_program.and_then(Terminal::parse) {
        return Ok(t);
    }
    Ok([Terminal::Ghostty, Terminal::Iterm].into_iter().find(|t| installed(*t)).unwrap_or(Terminal::Terminal))
}

/// Whether the terminal's app is in /Applications or ~/Applications.
pub fn installed(t: Terminal) -> bool {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    std::iter::once(std::path::PathBuf::from("/Applications"))
        .chain(home.map(|h| h.join("Applications")))
        .any(|d| d.join(t.app()).is_dir())
}

/// A new tab in Ghostty's front window, or a new window, typing the line into its shell.
const GHOSTTY: &str = r#"on run argv
	set theDir to item 1 of argv
	set theLine to item 2 of argv
	tell application "Ghostty"
		set cfg to new surface configuration
		set initial working directory of cfg to theDir
		set initial input of cfg to theLine & linefeed
		if (count of windows) > 0 then
			new tab in front window with configuration cfg
		else
			new window with configuration cfg
		end if
		activate
	end tell
end run"#;

/// A new Terminal window running the line in the person's shell.
const APPLE_TERMINAL: &str = r#"on run argv
	tell application "Terminal"
		do script (item 2 of argv)
		activate
	end tell
end run"#;

/// A new iTerm tab, or a new window, writing the line into its shell.
const ITERM: &str = r#"on run argv
	set theLine to item 2 of argv
	tell application id "com.googlecode.iterm2"
		if (count of windows) is 0 then
			set w to (create window with default profile)
		else
			set w to current window
			tell w to create tab with default profile
		end if
		tell current session of w to write text theLine
		activate
	end tell
end run"#;

/// The commands that open `line` in `t`, each tried only when the one before failed.
pub fn commands(t: Terminal, dir: &str, line: &str) -> Vec<(String, Vec<String>)> {
    let script = match t {
        Terminal::Ghostty => GHOSTTY,
        Terminal::Terminal => APPLE_TERMINAL,
        Terminal::Iterm => ITERM,
    };
    let osascript = ("osascript".to_string(), vec!["-e".into(), script.into(), "--".into(), dir.into(), line.into()]);
    let mut out = vec![osascript];
    if t == Terminal::Ghostty {
        // Without Automation permission: a new Ghostty window running the line in a login shell.
        let shell = std::env::var("SHELL").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/zsh".into());
        let keep = format!("{line}; exec {} -l", crate::domain::ops::home::shell_quote(&shell));
        out.push((
            "open".into(),
            vec![
                "-na".into(),
                "Ghostty.app".into(),
                "--args".into(),
                format!("--working-directory={dir}"),
                "-e".into(),
                shell,
                "-l".into(),
                "-i".into(),
                "-c".into(),
                keep,
            ],
        ));
        // Without Ghostty: Terminal.
        out.push(("osascript".into(), vec!["-e".into(), APPLE_TERMINAL.into(), "--".into(), dir.into(), line.into()]));
    }
    out
}

/// Refuses a folder that isn't an existing absolute directory, and control characters a terminal would act on.
pub fn check(dir: &str, line: &str) -> Result<()> {
    if dir.chars().chain(line.chars()).any(char::is_control) {
        return Err(Error::usage("refusing to type control characters into a terminal"));
    }
    if !dir.starts_with('/') || !std::path::Path::new(dir).is_dir() {
        return Err(Error::usage(format!("{dir:?} is not an existing absolute folder")));
    }
    Ok(())
}

/// Opens `line` in a new tab of `t`, starting in `dir`.
pub fn open(t: Terminal, dir: &str, line: &str) -> Result<()> {
    check(dir, line)?;
    if !cfg!(target_os = "macos") {
        return Err(Error::usage(format!("opening a terminal is macOS only for now; run it yourself: {line}")));
    }
    let mut last = String::new();
    for (program, args) in commands(t, dir, line) {
        match Command::new(&program).args(&args).output() {
            Ok(out) if out.status.success() => return Ok(()),
            Ok(out) => last = String::from_utf8_lossy(&out.stderr).trim().to_string(),
            Err(e) => last = e.to_string(),
        }
    }
    Err(Error::internal(format!("couldn't open {}: {last}", t.name())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_then_the_running_terminal_then_what_is_installed() {
        let none = |_: Terminal| false;
        let ghostty = |t: Terminal| t == Terminal::Ghostty;
        assert_eq!(choose("iterm", Some("ghostty"), &none).unwrap(), Terminal::Iterm);
        assert_eq!(choose("", Some("ghostty"), &none).unwrap(), Terminal::Ghostty);
        assert_eq!(choose("", Some("Apple_Terminal"), &ghostty).unwrap(), Terminal::Terminal);
        assert_eq!(choose("", Some("vscode"), &ghostty).unwrap(), Terminal::Ghostty);
        assert_eq!(choose("", None, &none).unwrap(), Terminal::Terminal);
        assert!(choose("kitty", None, &none).is_err());
    }

    /// The folder and the line reach AppleScript as arguments, never as script text.
    #[test]
    fn values_reach_the_script_only_as_arguments() {
        let line = r#"cd '/w/a "b" $(id)' && claude --resume 'x'"#;
        for t in [Terminal::Ghostty, Terminal::Terminal, Terminal::Iterm] {
            let cmds = commands(t, "/w/a \"b\" $(id)", line);
            let (program, args) = &cmds[0];
            assert_eq!(program, "osascript");
            assert_eq!(args.len(), 5);
            assert!(!args[1].contains("$(id)"), "the script holds no value");
            assert_eq!(args[2], "--", "a value starting with -e is never read as more script");
            assert_eq!(args[3], "/w/a \"b\" $(id)");
            assert_eq!(args[4], line);
        }
        let ghostty = commands(Terminal::Ghostty, "/w", "codex resume 'x'");
        assert_eq!(ghostty.len(), 3, "Ghostty falls back to a new window without AppleScript, then to Terminal");
        assert!(ghostty[1].1.last().unwrap().starts_with("codex resume 'x'; exec "));
        assert_eq!(ghostty[2].1[2], "--");
    }

    /// A folder that is an option or holds control characters is refused before any terminal runs.
    #[test]
    fn option_like_folders_and_control_characters_are_refused() {
        let tmp = std::env::temp_dir();
        let dir = tmp.to_str().unwrap();
        assert!(check(dir, "claude --resume x").is_ok());
        assert!(check("-eproperty p : (do shell script \"touch /tmp/x\")", "claude").is_err());
        assert!(check("/w\u{3}touch PWNED\n", "claude").is_err());
        assert!(check(dir, "cd /w && claude\u{3}touch PWNED").is_err());
        assert!(check("/no/such/folder", "claude").is_err());
    }
}
