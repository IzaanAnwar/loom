//! Time loom itself held work back: a run waiting for the machine (`gate`), for a slot (`queue`), and any command
//! retrying a busy database (`busy`), and each run loom turned away (`turned_away`). Each is recorded as
//! `loom.blocked` once it ends, a wait stopped by a signal included, so Insights shows it per day. A loom killed
//! outright (SIGKILL) records nothing.

use std::time::{Duration, Instant};

use crate::cli::app::App;
use crate::domain::model::Source;

/// Under this a hold is noise, not a block.
const WORTH_RECORDING: Duration = Duration::from_secs(1);

/// What one heavy run was held back by, apart from database retries (`busy`), which are counted per process.
#[derive(Debug, Default)]
pub struct Blocked {
    gate: Duration,
    queue: Duration,
}

/// When a wait began, and how long the database retries had paused this process by then.
#[derive(Clone, Copy, Debug)]
pub struct Mark {
    at: Instant,
    busy: Duration,
}

impl Blocked {
    pub fn start(&self) -> Mark {
        Mark { at: Instant::now(), busy: crate::store::busy::waited() }
    }

    /// Adds the time since `m` to the gate, less what database retries took meanwhile (those count as `busy`).
    pub fn gate_since(&mut self, m: Mark) {
        self.gate += since(m);
    }

    pub fn queue_since(&mut self, m: Mark) {
        self.queue += since(m);
    }

    /// Records each cause that held the run back for at least a second, and a run `turned_away` (sent to CI or
    /// refused) whatever its wait; best effort.
    pub fn record(&self, app: &mut App, command: &str, turned_away: bool) {
        record(app, GATE, self.gate, command);
        record(app, QUEUE, self.queue, command);
        if turned_away {
            emit(app, TURNED_AWAY, self.gate + self.queue, command);
        }
    }
}

fn since(m: Mark) -> Duration {
    let busy = crate::store::busy::waited().saturating_sub(m.busy);
    m.at.elapsed().saturating_sub(busy)
}

pub const GATE: &str = "gate";
pub const QUEUE: &str = "queue";
pub const BUSY: &str = "busy";
pub const TURNED_AWAY: &str = "turned_away";

/// Records that `cause` held `command` back for `held`, when that is at least a second.
pub fn record(app: &mut App, cause: &str, held: Duration, command: &str) {
    if held >= WORTH_RECORDING {
        emit(app, cause, held, command);
    }
}

/// One try at the write, never a wait: a busy database drops the record rather than hold the command up.
fn emit(app: &mut App, cause: &str, held: Duration, command: &str) {
    let data = serde_json::json!({
        "ms": held.as_millis() as u64,
        "command": crate::domain::mask::mask_command(command),
    });
    let before = app.db.deadline();
    let done = app.db.set_deadline(Instant::now()).and_then(|()| {
        app.write(Source::Cli, |tx, ctx| {
            let ev = ctx.event(crate::domain::event::ty::LOOM_BLOCKED).subject(cause).data(data);
            crate::domain::ops::emit(tx, ctx, ev).map(|_| ())
        })
    });
    let _ = match before {
        Some(at) => app.db.set_deadline(at),
        None => app.db.clear_deadline(),
    };
    if let Err(e) = done {
        crate::errln!("loom: could not record the time loom held this back: {}", e.message);
    }
}

/// At a command's end: the time its database writes spent retrying a busy database.
pub fn record_busy(app: &mut App, command: &str) {
    record(app, BUSY, crate::store::busy::waited(), command);
}
