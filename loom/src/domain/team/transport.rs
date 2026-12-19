//! How envelopes move between laptops. The hub implements `TeamTransport` over the network (a later change); tests
//! and the team-room rules use the in-memory one here. A transport only moves envelopes: what may leave a laptop
//! and what an arriving one does there are each laptop's own rules (`team::rules`), applied before `send` and after
//! `pull`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::envelope::Envelope;
use crate::error::{Error, Result};

/// What one `pull` returned: envelopes for the person, oldest first, and the cursor to pull after next time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pulled {
    pub envelopes: Vec<Envelope>,
    /// Opaque to the laptop; it keeps it (meta) and hands it back. `None` when nothing was ever pulled.
    pub cursor: Option<String>,
}

/// Moves envelopes between laptops through a hub.
pub trait TeamTransport {
    /// Hands envelopes to the hub. Idempotent by envelope id: sending one again (a retry after a lost answer)
    /// changes nothing. An error means none of them may be counted as sent.
    fn send(&mut self, envelopes: &[Envelope]) -> Result<()>;
    /// Envelopes addressed to `person` (to them, or to one of their sessions) after `cursor`, oldest first. The
    /// hub decides who `person` is from the laptop's credentials; a transport never returns another person's mail.
    fn pull(&mut self, person: &str, cursor: Option<&str>) -> Result<Pulled>;
}

/// An in-memory hub: every envelope in arrival order, once per id. Clone it to share one hub between laptops.
#[derive(Clone, Debug, Default)]
pub struct MemoryHub {
    inner: Arc<Mutex<HubState>>,
}

#[derive(Debug, Default)]
struct HubState {
    log: Vec<Envelope>,
    ids: BTreeMap<String, usize>,
    offline: bool,
}

impl MemoryHub {
    pub fn new() -> MemoryHub {
        MemoryHub::default()
    }

    /// A laptop's link to this hub.
    pub fn link(&self) -> MemoryTransport {
        MemoryTransport { hub: self.clone() }
    }

    /// Every envelope the hub holds, in arrival order: what a test asserts nothing outside the rules reached.
    pub fn all(&self) -> Vec<Envelope> {
        self.inner.lock().expect("hub lock").log.clone()
    }

    /// While offline every call fails, as a hub out of reach does.
    pub fn set_offline(&self, offline: bool) {
        self.inner.lock().expect("hub lock").offline = offline;
    }
}

/// One laptop's link to a `MemoryHub`.
#[derive(Clone, Debug)]
pub struct MemoryTransport {
    hub: MemoryHub,
}

impl TeamTransport for MemoryTransport {
    fn send(&mut self, envelopes: &[Envelope]) -> Result<()> {
        let mut h = self.hub.inner.lock().expect("hub lock");
        if h.offline {
            return Err(Error::internal("the team hub is out of reach"));
        }
        for e in envelopes {
            e.check()?;
        }
        for e in envelopes {
            if !h.ids.contains_key(&e.id) {
                let at = h.log.len();
                h.ids.insert(e.id.clone(), at);
                h.log.push(e.clone());
            }
        }
        Ok(())
    }

    fn pull(&mut self, person: &str, cursor: Option<&str>) -> Result<Pulled> {
        let h = self.hub.inner.lock().expect("hub lock");
        if h.offline {
            return Err(Error::internal("the team hub is out of reach"));
        }
        let after = match cursor {
            Some(c) => c.parse::<usize>().map_err(|_| Error::usage(format!("{c:?} is not a cursor of this hub")))?,
            None => 0,
        };
        let envelopes: Vec<Envelope> = h.log.iter().skip(after).filter(|e| e.to.person == person).cloned().collect();
        Ok(Pulled { envelopes, cursor: Some(h.log.len().to_string()) })
    }
}

#[cfg(test)]
mod tests {
    use super::super::envelope::{Address, TeamKind};
    use super::*;

    fn env(id: &str, to: &str) -> Envelope {
        Envelope {
            id: id.into(),
            from: Address { person: "acme-ana".into(), session: None },
            to: Address::parse(to).unwrap(),
            kind: TeamKind::Fyi,
            text: "hello".into(),
            work: None,
            work_label: None,
            accepts: vec![],
            covered_by: None,
            reply_to: None,
            detail: None,
            shared_work: None,
            sent_at: "2026-11-26T10:00:00Z".parse().unwrap(),
        }
    }

    #[test]
    fn the_memory_hub_keeps_each_envelope_once_and_pulls_only_the_persons_mail() {
        let hub = MemoryHub::new();
        let (mut a, mut b) = (hub.link(), hub.link());
        a.send(&[env("e1", "acme-bob"), env("e2", "acme-cy/Sora")]).unwrap();
        a.send(&[env("e1", "acme-bob")]).unwrap();
        assert_eq!(hub.all().len(), 2, "a retry is no second envelope");
        let first = b.pull("acme-bob", None).unwrap();
        assert_eq!(first.envelopes.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec!["e1"]);
        let again = b.pull("acme-bob", first.cursor.as_deref()).unwrap();
        assert!(again.envelopes.is_empty(), "the cursor moves past what was pulled");
        hub.set_offline(true);
        assert!(a.send(&[env("e3", "acme-bob")]).is_err());
        hub.set_offline(false);
        assert!(hub.all().iter().all(|e| e.id != "e3"), "a failed send leaves nothing behind");
    }
}
