//! The writer's own records (spec §5.6): the reconnect window after a restart or promotion. While it is open, work
//! timers that fell due are held and run at `recovery.window_close` in due order; security expiries never wait.

use serde::{Deserialize, Serialize};

use super::{Op, World};
use crate::weft::verdict::Reject;

/// The default reconnect window, and its cap.
pub const WINDOW_MS: i64 = 15 * 60_000;
pub const WINDOW_MAX_MS: i64 = 60 * 60_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub opened_at: i64,
    pub until: i64,
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    match op.op {
        "recovery.window_open" => {
            if w.window.is_some() {
                return Err(Reject::IllegalTransition);
            }
            let length = op.i("length_ms").unwrap_or(WINDOW_MS);
            if !(0..=WINDOW_MAX_MS).contains(&length) {
                return Err(Reject::invariant("window"));
            }
            w.window = Some(Window { opened_at: op.at, until: op.at + length });
        }
        "recovery.window_close" => match &w.window {
            Some(win) if op.at >= win.until => w.window = None,
            _ => return Err(Reject::IllegalTransition),
        },
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}
