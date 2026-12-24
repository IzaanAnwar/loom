//! A loom a test starts in the background is stopped when the test ends, a failed test included, so none outlives
//! it holding a lock.

use std::ops::{Deref, DerefMut};
use std::process::{Child, Command, Output};
use std::time::Duration;

/// How long a stopped loom has to stop its command and exit before it is killed outright.
const GRACE: Duration = Duration::from_secs(5);

/// A started loom; dropped while still running, it is stopped.
pub struct Started(Option<Child>);

pub trait Start {
    /// Spawns the command, stopped when the returned guard drops.
    fn start(&mut self) -> Started;
}

impl Start for Command {
    fn start(&mut self) -> Started {
        Started(Some(self.spawn().unwrap()))
    }
}

impl Started {
    pub fn wait_with_output(mut self) -> std::io::Result<Output> {
        self.0.take().expect("running").wait_with_output()
    }
}

impl Deref for Started {
    type Target = Child;
    fn deref(&self) -> &Child {
        self.0.as_ref().expect("running")
    }
}

impl DerefMut for Started {
    fn deref_mut(&mut self) -> &mut Child {
        self.0.as_mut().expect("running")
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        let Some(child) = self.0.take() else { return };
        stop(child);
    }
}

/// SIGTERM first, which loom passes on to its command's group; SIGKILL if it hasn't exited within `GRACE`. A loom
/// that ignores SIGTERM that long leaves its command running.
#[cfg(unix)]
fn stop(mut child: Child) {
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    let pid = child.id() as libc::pid_t;
    // SAFETY: kill(2) on our own unreaped child, so the pid is still its own.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let (tx, exited) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait());
    });
    if exited.recv_timeout(GRACE).is_err() {
        // SAFETY: kill(2) only sends a signal. The waiter may have reaped loom just now; a pid reused that fast is
        // not a real risk.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let _ = exited.recv_timeout(GRACE);
    }
}

#[cfg(not(unix))]
fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}
