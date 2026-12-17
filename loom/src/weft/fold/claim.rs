//! Claims (spec §6.8.3): one holder per claim; taking, renewing, releasing, a person moving one, and the writer's
//! lapse. The handoff that moves several at once is `message.rs`'s `msg.accept`.

use serde::{Deserialize, Serialize};

use super::{Obj, Op, World};
use crate::weft::verdict::Reject;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub holder: String,
    pub item: String,
    pub released: bool,
}

pub fn authorised(w: &World, op: &Op) -> bool {
    match (op.op, w.objs.get(op.obj)) {
        ("claim.renew" | "claim.release", Some(Obj::Claim(c))) => c.holder == op.author,
        // `claim.move` is a person's with authority (the registry admits persons only); `claim.lapse` the writer's.
        _ => true,
    }
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    match op.op {
        "claim.take" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let item = op.s("item").ok_or(Reject::invariant("item"))?.to_string();
            w.objs.insert(op.obj.into(), Obj::Claim(Claim { holder: op.author.into(), item, released: false }));
        }
        _ => {
            let Some(Obj::Claim(c)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
            if c.released {
                return Err(Reject::IllegalTransition);
            }
            match op.op {
                "claim.release" | "claim.lapse" => c.released = true,
                "claim.move" => c.holder = op.s("to").ok_or(Reject::invariant("to"))?.into(),
                "claim.renew" => {}
                _ => return Err(Reject::IllegalTransition),
            }
        }
    }
    Ok(())
}
