//! Rerunning a workflow outside pull_request CI is an owner act: the command asks the owner's proof, and a
//! refused proof reruns nothing. Its own test binary, since the proof mode and the terminal are set per process.

mod common;

use common::*;
use loom::cli::app::{App, Caller};
use loom::cli::core::run::{RunCmd, run};

#[cfg(unix)]
#[test]
fn a_rerun_outside_pr_ci_is_refused_without_the_owners_proof() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new("owner-rerun");
    let bin = temp_dir("owner-rerun-gh");
    let marker = bin.join("rerun-called");
    let gh = bin.join("gh");
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\ncase \"$*\" in *rerun*) touch {} ;; *actions/runs/42) echo '{{\"conclusion\":\"startup_failure\",\"event\":\"push\"}}' ;; *) exit 1 ;; esac\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    // SAFETY: this test binary runs this one test; nothing else reads the environment meanwhile.
    unsafe { std::env::set_var("PATH", path) };
    loom::owner::set_mode(loom::owner::Mode::Required);
    loom::owner::without_terminal();
    let mut app = App {
        db: loom::store::Db::open(&bin.join("loom.db")).unwrap(),
        cfg: env.cfg.clone(),
        clock: Box::new(loom::clock::FixedClock::new(env.now())),
        caller: Caller { check_ancestors: false, ..Default::default() },
        json: false,
    };
    let url = "https://github.com/acme/acme-app/actions/runs/42".to_string();
    let Err(err) = run(&mut app, RunCmd::Rerun { url }) else { panic!("rerun without the owner's proof") };
    assert_eq!(err.exit, 3, "{}", err.message);
    assert!(!marker.exists(), "nothing reran: {}", err.message);
}
