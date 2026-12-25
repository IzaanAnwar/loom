//! Opens a shell line in a new terminal tab (Ghostty, Terminal or iTerm on macOS) through the terminal's own
//! AppleScript, and nothing else: never a second app instance, never another terminal. The line is typed into the
//! person's own shell, so the tab stays open in that folder when the program exits. Values reach AppleScript only
//! as `argv` items; the line must already be shell-quoted.

use std::path::{Path, PathBuf};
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

/// Whether the terminal's app is installed.
pub fn installed(t: Terminal) -> bool {
    app_bundle(t).is_some()
}

/// The terminal's app bundle: /Applications, ~/Applications, or the system's Utilities folder.
fn app_bundle(t: Terminal) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    [Some(PathBuf::from("/Applications")), home.map(|h| h.join("Applications"))]
        .into_iter()
        .flatten()
        .chain([PathBuf::from("/System/Applications/Utilities")])
        .map(|d| d.join(t.app()))
        .find(|a| a.is_dir())
}

/// Why `app` can't take loom's AppleScript, when its Info.plist shows it has no scripting dictionary; `None` when
/// it has one or the plist can't be read as XML (the script then reports for itself).
pub fn unscriptable(app: &Path) -> Option<String> {
    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).ok()?;
    let named = plist
        .split_once("<key>OSAScriptingDefinition</key>")
        .and_then(|(_, rest)| rest.trim_start().strip_prefix("<string>"))
        .and_then(|rest| rest.split_once("</string>"))
        .map(|(name, _)| name.trim().to_string());
    match named {
        Some(name) if app.join("Contents/Resources").join(&name).is_file() => None,
        _ => Some(format!("{} has no AppleScript dictionary", app.display())),
    }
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

/// The one command that opens `line` in `t`: its AppleScript, with the folder and line as arguments.
pub fn command(t: Terminal, dir: &str, line: &str) -> (String, Vec<String>) {
    let script = match t {
        Terminal::Ghostty => GHOSTTY,
        Terminal::Terminal => APPLE_TERMINAL,
        Terminal::Iterm => ITERM,
    };
    ("osascript".to_string(), vec!["-e".into(), script.into(), "--".into(), dir.into(), line.into()])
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

/// Opens `line` in a new tab of `t`, starting in `dir`. `Ok(Err(why))`: no tab opened and nothing else ran, so
/// the person pastes the line themselves.
pub fn open(t: Terminal, dir: &str, line: &str) -> Result<std::result::Result<(), String>> {
    check(dir, line)?;
    if !cfg!(target_os = "macos") {
        return Ok(Err("loom opens terminal tabs on macOS only".into()));
    }
    let Some(app) = app_bundle(t) else {
        return Ok(Err(format!("{} isn't installed", t.app())));
    };
    Ok(open_with(t, dir, line, &app, &mut |program, args| match Command::new(program).args(args).output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }))
}

/// Runs `t`'s one opener through `run` unless `app` shows it can't take the script; never a second one.
pub fn open_with(
    t: Terminal,
    dir: &str,
    line: &str,
    app: &Path,
    run: &mut dyn FnMut(&str, &[String]) -> std::result::Result<(), String>,
) -> std::result::Result<(), String> {
    if let Some(why) = unscriptable(app) {
        return Err(why);
    }
    let (program, args) = command(t, dir, line);
    run(&program, &args).map_err(|e| not_opened(t, &e))
}

/// Why `t` opened no tab, from its script's error; macOS answers -1743 when loom may not send it Apple Events.
fn not_opened(t: Terminal, err: &str) -> String {
    if error_number(err) == Some(-1743) {
        let app = t.app().trim_end_matches(".app");
        format!("loom may not control {app}: allow it in System Settings > Privacy & Security > Automation.")
    } else {
        format!("{} didn't open a tab: {err}", t.name())
    }
}

/// The error number osascript ends its error with: `… execution error: Not authorized … (-1743)`.
fn error_number(err: &str) -> Option<i32> {
    let (_, tail) = err.trim_end().rsplit_once('(')?;
    tail.strip_suffix(')')?.parse().ok()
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
            let (program, args) = &command(t, "/w/a \"b\" $(id)", line);
            assert_eq!(program, "osascript");
            assert_eq!(args.len(), 5);
            assert!(!args[1].contains("$(id)"), "the script holds no value");
            assert_eq!(args[2], "--", "a value starting with -e is never read as more script");
            assert_eq!(args[3], "/w/a \"b\" $(id)");
            assert_eq!(args[4], line);
        }
    }

    /// A folder that is an option or holds control characters is refused before any terminal runs.
    #[cfg(unix)] // Unix folder paths; terminal tabs open on macOS only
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

    /// A fake app bundle whose Info.plist names `sdef`, written only when `ships` is true.
    fn app(name: &str, sdef: Option<&str>, ships: bool) -> PathBuf {
        let app = std::env::temp_dir().join(format!("loom-terminal-{name}-{}", std::process::id())).join("T.app");
        let _ = std::fs::remove_dir_all(&app);
        std::fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        let key =
            sdef.map(|s| format!("<key>OSAScriptingDefinition</key>\n\t<string>{s}</string>")).unwrap_or_default();
        let plist = format!("<?xml version=\"1.0\"?>\n<plist><dict>\n\t{key}\n</dict></plist>\n");
        std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        if let (Some(s), true) = (sdef, ships) {
            std::fs::write(app.join("Contents/Resources").join(s), "<dictionary/>").unwrap();
        }
        app
    }

    /// One click runs exactly one command, the terminal's own AppleScript; a failed one runs nothing after it, and a
    /// refused Automation permission says how to allow it.
    #[test]
    fn one_opener_runs_and_a_failure_runs_no_other() {
        let scriptable = app("scriptable", Some("Ghostty.sdef"), true);
        for (t, answer) in [(Terminal::Ghostty, Ok(())), (Terminal::Iterm, Err("-1743 not allowed".to_string()))] {
            let mut ran = Vec::new();
            let got = open_with(t, "/w", "claude --resume x", &scriptable, &mut |p, a| {
                ran.push((p.to_string(), a.to_vec()));
                answer.clone()
            });
            assert_eq!(ran, vec![command(t, "/w", "claude --resume x")], "{t:?}");
            assert_eq!(got.is_ok(), answer.is_ok());
        }
        let refused = open_with(Terminal::Ghostty, "/w", "claude", &scriptable, &mut |_, _| {
            Err("execution error: Not authorized to send Apple events to Ghostty. (-1743)".into())
        });
        let why = refused.unwrap_err();
        assert!(why.starts_with("loom may not control Ghostty: allow it in System Settings > Privacy"), "{why}");
        let _ = std::fs::remove_dir_all(scriptable.parent().unwrap());
    }

    /// Only osascript's own -1743 error number asks for the Automation permission.
    #[test]
    fn only_the_error_number_minus_1743_asks_for_automation() {
        let asks = |err: &str| not_opened(Terminal::Ghostty, err).starts_with("loom may not control Ghostty");
        assert!(asks("0:12: execution error: Not authorized to send Apple events to Ghostty. (-1743)\n"));
        assert!(!asks("execution error: Ghostty got an error. (-17430)"));
        assert!(!asks("can't open /tmp/x-1743/run (-1728)"));
        assert!(!asks("no such file: /w/(-1743)/a"));
        let why = not_opened(Terminal::Ghostty, "Not authorized. (-1743)");
        assert_eq!(why, "loom may not control Ghostty: allow it in System Settings > Privacy & Security > Automation.");
    }

    /// A terminal whose plist names no dictionary, or names one it doesn't ship, runs nothing at all.
    #[test]
    fn a_terminal_without_a_dictionary_runs_nothing() {
        for (name, sdef, ships) in [("none", None, false), ("missing", Some("Ghostty.sdef"), false)] {
            let bundle = app(name, sdef, ships);
            let mut ran = 0;
            let got = open_with(Terminal::Ghostty, "/w", "claude", &bundle, &mut |_, _| {
                ran += 1;
                Ok(())
            });
            assert_eq!(ran, 0, "{name}");
            assert!(got.unwrap_err().contains("no AppleScript dictionary"), "{name}");
            let _ = std::fs::remove_dir_all(bundle.parent().unwrap());
        }
    }
}
