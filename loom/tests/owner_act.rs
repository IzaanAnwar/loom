//! An owner act from a terminal asks with loom's words, and a process with no terminal is refused
//! before any dialog. Its own test binary: the owner-proof mode is set once per process.

use loom::owner::{self, Mode};

#[test]
fn an_owner_act_without_a_terminal_is_refused_before_any_dialog() {
    owner::set_mode(Mode::Required);
    owner::without_terminal();
    let refused =
        owner::prove_act(owner::Act::Ordinary, "change loom's owner config: agent.ancestors = []").unwrap_err();
    assert!(refused.message.contains("no terminal") && refused.message.contains("on the board"), "{}", refused.message);
}
