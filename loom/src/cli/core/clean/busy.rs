//! What is running on this machine now, read from its process table and the shared heavy lock rather than from
//! loom's database: a loom pointed at another database (a test's, another install's) shares the same caches.

use std::collections::HashMap;
use std::path::Path;

/// pid → (parent pid, command line).
type Table = HashMap<u32, (u32, String)>;

/// The process table; unreadable is `None`. Test builds given `LOOM_TEST_PROCESSES` read it from that file (`ps -o
/// pid=,ppid=,args=` rows).
fn table() -> Option<Table> {
    #[cfg(any(test, feature = "test-fault"))]
    if let Some(p) = std::env::var_os("LOOM_TEST_PROCESSES").filter(|p| !p.is_empty()) {
        return std::fs::read_to_string(p).ok().map(|t| crate::sys::parse_ps(&t));
    }
    crate::sys::process_table(true)
}

/// Why the machine is not quiet for a cache prune: another heavy run's command is going, or the shared heavy lock
/// is held. An unreadable process table counts as busy.
pub(in crate::cli::core) fn heavy_run(cfg: &crate::config::Config) -> Option<String> {
    if let Some(lock) = cfg.guard.shared_heavy_lock.as_deref().map(crate::search::index::expand_home)
        && crate::server::machine::shared_lock_held(&lock)
    {
        return Some(format!("the shared heavy lock {} is held", lock.display()));
    }
    let Some(t) = table() else { return Some("the process table could not be read".into()) };
    live_heavy_run(&t, std::process::id())
}

/// Why `docker builder prune` must wait: a heavy run or a container build is going.
pub(in crate::cli::core) fn container_busy(cfg: &crate::config::Config) -> Option<String> {
    heavy_run(cfg).or_else(container_build_going)
}

/// A container image build going now, if any.
pub(in crate::cli::core) fn container_build_going() -> Option<String> {
    table().and_then(|t| container_build(&t))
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
        .filter(|(pid, _)| !mine.contains(pid) && has_child(**pid))
        .find(|(_, (_, args))| {
            let w = words(args);
            let after = |cmd: [&str; 2]| w.windows(2).position(|s| s == cmd).map(|i| &w[i + 2..]);
            let heavy =
                after(["lock", "run"]).is_some_and(|rest| rest.contains(&"heavy")) || after(["pr", "prove"]).is_some();
            w.first().is_some_and(|p| program(p) == "loom") && (heavy || w.len() == 1)
        })
        .map(|(pid, (_, args))| format!("heavy run pid {pid} ({}) is going", shorten(args)))
}

/// A container image build: `docker build`, `docker buildx build|bake`, `docker compose build`, `podman build`, ….
fn container_build(t: &Table) -> Option<String> {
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
    while let Some((ppid, _)) = t.get(chain.last().unwrap_or(&me))
        && *ppid != 0
        && !chain.contains(ppid)
    {
        chain.push(*ppid);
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
            assert!(container_build(&table(row)).is_some(), "{row}");
        }
        for row in ["1 0 docker ps", "1 0 docker builder prune -f", "1 0 cargo build", "1 0 sh -c x -- docker build"] {
            assert!(container_build(&table(row)).is_none(), "{row}");
        }
    }
}
