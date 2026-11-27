//! The agent runtimes a session can run under. Sessions, the room, decisions and claims are one code path for every
//! runtime; only the facts here differ between them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Runtime {
    /// Its process name as `ps` shows it: the session's process, and an agent ancestor by default.
    pub process: &'static str,
    /// The variable it sets in every shell its agent runs, holding the session's id.
    pub session_var: &'static str,
    /// Another variable it sets there, also marking a caller as an agent.
    pub marker: Option<&'static str>,
    resume: &'static str,
    /// Whether loom reads its transcripts (token counts, tool calls by id).
    pub transcripts: bool,
    /// The variable naming its config folder, and that folder's name when the variable is unset and its
    /// transcripts don't say (`setup::folder_name`).
    pub config_dir_var: &'static str,
    pub config_dir: Option<&'static str>,
}

pub const CLAUDE_CODE: Runtime = Runtime {
    process: "claude",
    session_var: "CLAUDE_CODE_SESSION_ID",
    marker: Some("CLAUDECODE"),
    resume: "claude --resume",
    transcripts: true,
    config_dir_var: "CLAUDE_CONFIG_DIR",
    config_dir: None,
};

pub const CODEX: Runtime = Runtime {
    process: "codex",
    session_var: "CODEX_THREAD_ID",
    marker: None,
    resume: "codex resume",
    transcripts: false,
    config_dir_var: "CODEX_HOME",
    config_dir: Some(".codex"),
};

pub const ALL: [Runtime; 2] = [CLAUDE_CODE, CODEX];

impl Runtime {
    /// The runtime a process (a `ps` command name, maybe a path) is.
    pub fn by_process(comm: &str) -> Option<Runtime> {
        let base = comm.rsplit('/').next().unwrap_or(comm).trim_start_matches('-');
        ALL.into_iter().find(|r| r.process == base)
    }

    /// The command that reopens session `id`.
    pub fn resume_command(&self, id: &str) -> String {
        format!("{} {id}", self.resume)
    }
}

/// Every variable a runtime sets in its agent's shells: what says who is calling, so commands may not change them.
pub fn session_markers() -> impl Iterator<Item = &'static str> {
    ALL.into_iter().flat_map(|r| std::iter::once(r.session_var).chain(r.marker))
}

/// The session id a runtime set for the calling shell, read through `var`.
pub fn env_session(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    ALL.iter().find_map(|r| var(r.session_var))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_path_names_its_runtime() {
        assert_eq!(Runtime::by_process("/opt/bin/codex"), Some(CODEX));
        assert_eq!(Runtime::by_process("claude"), Some(CLAUDE_CODE));
        assert_eq!(Runtime::by_process("node"), None);
        assert_eq!(CODEX.resume_command("t-1"), "codex resume t-1");
    }

    #[test]
    fn either_runtime_names_the_calling_session() {
        let codex = |k: &str| (k == "CODEX_THREAD_ID").then(|| "t-1".to_string());
        assert_eq!(env_session(codex).as_deref(), Some("t-1"));
        assert_eq!(env_session(|_| None), None);
        assert!(session_markers().any(|m| m == "CODEX_THREAD_ID"));
        assert!(session_markers().any(|m| m == "CLAUDECODE"));
    }
}
