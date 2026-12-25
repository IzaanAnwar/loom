//! What is running on this machine now, read from its process table and the shared heavy lock rather than from
//! loom's database: a loom pointed at another database (a test's, another install's) shares the same caches.

use std::collections::HashMap;
use std::path::Path;

/// pid → (parent pid, command line).
type Table = HashMap<u32, (u32, String)>;

/// The process table and whether its rows hold whole command lines; unreadable (or `ps` past the deadline) is
/// `None`. Windows names programs only. Test builds given `LOOM_TEST_PROCESSES` read it from that file
/// (`ps -o pid=,ppid=,args=` rows).
fn table() -> Option<(Table, bool)> {
    #[cfg(any(test, feature = "test-fault"))]
    if let Some(p) = std::env::var_os("LOOM_TEST_PROCESSES").filter(|p| !p.is_empty()) {
        return std::fs::read_to_string(p).ok().map(|t| (crate::sys::parse_ps(&t), true));
    }
    #[cfg(unix)]
    {
        let rows =
            super::command::run_for(None, "ps", &["-A", "-ww", "-o", "pid=,ppid=,args="], super::command::DEADLINE);
        rows.ok().map(|t| (crate::sys::parse_ps(&t), true))
    }
    #[cfg(not(unix))]
    crate::sys::process_table(true).map(|t| (t, false))
}

const UNREADABLE: &str = "the process table could not be read";

/// Why the machine is not quiet for a cache prune: another heavy run's command is going, or the shared heavy lock
/// is held. An unreadable process table counts as busy.
pub(in crate::cli::core) fn heavy_run(cfg: &crate::config::Config) -> Option<String> {
    let lock = cfg.guard.shared_heavy_lock.as_deref().map(crate::search::index::expand_home);
    heavy_run_with(lock.as_deref(), || table().map(|(t, _)| t), std::process::id())
}

fn heavy_run_with(lock: Option<&Path>, table: impl FnOnce() -> Option<Table>, me: u32) -> Option<String> {
    if let Some(lock) = lock
        && crate::server::machine::shared_lock_held(lock)
    {
        return Some(format!("the shared heavy lock {} is held", lock.display()));
    }
    let Some(t) = table() else { return Some(UNREADABLE.into()) };
    live_heavy_run(&t, me)
}

/// Why `docker builder prune` must wait: a heavy run or a container build is going.
pub(in crate::cli::core) fn container_busy(cfg: &crate::config::Config) -> Option<String> {
    heavy_run(cfg).or_else(container_build_going)
}

/// A container image build going now, if any; one that can't be ruled out counts as going.
pub(in crate::cli::core) fn container_build_going() -> Option<String> {
    let Some((t, args)) = table() else { return Some(UNREADABLE.into()) };
    container_build(&t, args)
}

fn words(args: &str) -> Vec<&str> {
    args.split_whitespace().take_while(|w| *w != "--").collect()
}

fn program(word: &str) -> String {
    Path::new(word).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A loom heavy run (`lock run heavy`, `pr prove`) whose command has started, other than `me` and the runs it is
/// part of. Where the table names programs only (Windows), any loom with a child counts.
fn live_heavy_run(t: &Table, me: u32) -> Option<String> {
    let mine = ancestors(t, me);
    let has_child = |pid: u32| t.values().any(|(ppid, _)| *ppid == pid);
    t.iter()
        .filter(|(_, (_, args))| {
            let w = words(args);
            let after = |cmd: [&str; 2]| w.windows(2).position(|s| s == cmd).map(|i| &w[i + 2..]);
            let heavy =
                after(["lock", "run"]).is_some_and(|rest| rest.contains(&"heavy")) || after(["pr", "prove"]).is_some();
            w.first().is_some_and(|p| program(p) == "loom") && (heavy || w.len() == 1)
        })
        .find(|(pid, _)| !mine.contains(pid) && has_child(**pid))
        .map(|(pid, (_, args))| format!("heavy run pid {pid} ({}) is going", shorten(args)))
}

/// A container image build: `docker build`, `docker buildx build|bake`, `docker compose build`, `podman build`, ….
/// A table without command lines (`args` false) can't rule one out.
fn container_build(t: &Table, args: bool) -> Option<String> {
    if !args {
        return Some("the process table has no command lines, so a container build can't be ruled out".into());
    }
    const BUILDERS: &[&str] = &["docker", "docker-buildx", "docker-compose", "podman", "nerdctl", "buildctl"];
    t.iter()
        .find(|(_, (_, args))| {
            let w = words(args);
            w.first().is_some_and(|p| BUILDERS.contains(&program(p).as_str()))
                && w.iter().skip(1).any(|a| *a == "build" || *a == "bake")
        })
        .map(|(pid, (_, args))| format!("container build pid {pid} ({}) is going", shorten(args)))
}

/// `me` and every process above it.
fn ancestors(t: &Table, me: u32) -> Vec<u32> {
    let mut chain = vec![me];
    let mut at = me;
    while let Some(&(ppid, _)) = t.get(&at)
        && ppid != 0
        && !chain.contains(&ppid)
    {
        chain.push(ppid);
        at = ppid;
    }
    chain
}

fn shorten(args: &str) -> String {
    args.chars().take(60).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &str) -> Table {
        crate::sys::parse_ps(rows)
    }

    /// Another loom heavy run counts once its command is going; a run still waiting, and the run this process is
    /// part of, do not.
    #[test]
    fn only_another_started_heavy_run_is_busy() {
        let waiting = "100 1 /usr/local/bin/loom lock run heavy -- cargo test\n";
        assert_eq!(live_heavy_run(&table(waiting), 900), None, "waiting: no command yet");

        let going = format!("{waiting}101 100 cargo test\n");
        let why = live_heavy_run(&table(&going), 900).unwrap();
        assert!(why.contains("pid 100"), "{why}");

        let mine = format!("{going}900 101 /tmp/target/debug/loom lock run heavy -- true\n");
        assert_eq!(live_heavy_run(&table(&mine), 900), None, "the run this one runs inside");
        assert_eq!(live_heavy_run(&table(&going), 100), None, "this process itself");

        let flags = "150 1 loom lock run --wait 5m heavy -- make test\n151 150 make test\n";
        assert!(live_heavy_run(&table(flags), 900).is_some(), "options before the domain");
        let other = "200 1 loom --json pr prove https://x/pull/1\n201 200 sh -c cargo\n";
        assert!(live_heavy_run(&table(other), 900).is_some(), "a merge proof");
        let quiet = "300 1 loom room watch\n301 300 git fetch\n302 1 loom lock run qa -- x\n303 302 x\n";
        assert_eq!(live_heavy_run(&table(quiet), 900), None, "not a heavy run");
        let named = "400 1 loom\n401 400 x\n";
        assert!(live_heavy_run(&table(named), 900).is_some(), "a table of program names only");
    }

    /// Image builds count, whatever tool runs them; other container commands do not.
    #[test]
    fn container_builds_are_found() {
        for row in [
            "1 0 docker build -t x .",
            "1 0 /usr/local/bin/docker buildx build --load .",
            "1 0 docker-buildx buildx bake",
            "1 0 docker compose build api",
            "1 0 podman build .",
        ] {
            assert!(container_build(&table(row), true).is_some(), "{row}");
        }
        for row in ["1 0 docker ps", "1 0 docker builder prune -f", "1 0 cargo build", "1 0 sh -c x -- docker build"] {
            assert!(container_build(&table(row), true).is_none(), "{row}");
        }
    }
    /// A table of program names only (Windows) can't rule out an image build, so Docker waits.
    #[test]
    fn a_table_without_command_lines_counts_as_a_build() {
        let why = container_build(&table("1 0 docker\n2 0 loom\n"), false).unwrap();
        assert!(why.contains("no command lines"), "{why}");
    }

    /// Only the words before `--` name a heavy run: one wrapped as another lock's command is that lock's.
    #[test]
    fn a_heavy_run_named_after_the_command_separator_is_not_one() {
        let wrapped = "100 1 loom lock run qa -- loom lock run heavy -- x\n101 100 x\n";
        assert_eq!(live_heavy_run(&table(wrapped), 900), None);
    }

    /// A heavy run is loom's own: another program whose arguments read `lock run heavy` is not one.
    #[test]
    fn a_heavy_run_is_one_only_when_loom_runs_it() {
        let other = "100 1 lockf -k /tmp/x.lock loom lock run heavy -- x\n101 100 x\n";
        assert_eq!(live_heavy_run(&table(other), 900), None);
    }

    /// The shared heavy lock held makes the machine busy before the process table is read.
    #[test]
    fn a_held_shared_heavy_lock_is_busy() {
        let lock = std::env::temp_dir().join(format!("loom-busy-shared-lock-{}", std::process::id()));
        std::fs::create_dir_all(&lock).unwrap();
        let why = heavy_run_with(Some(&lock), || Some(Table::new()), 900);
        let _ = std::fs::remove_dir_all(&lock);
        assert!(why.is_some_and(|w| w.contains("shared heavy lock")));
        assert_eq!(heavy_run_with(Some(&lock), || Some(Table::new()), 900), None, "not held once gone");
    }

    /// A process table that can't be read counts as busy.
    #[test]
    fn an_unreadable_process_table_is_busy() {
        assert_eq!(heavy_run_with(None, || None, 900).as_deref(), Some(UNREADABLE));
    }
}
