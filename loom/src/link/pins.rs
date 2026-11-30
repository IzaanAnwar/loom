//! CER-632: trust on first use for teammates' laptop keys. The hub hands out the keys that secrets and files are
//! sealed to and opened with; this laptop pins each teammate laptop's key the first time it sees that person, so a
//! hub that later swaps a key is caught: a changed key is refused, and a laptop that appears later (a new laptop, or
//! one the hub invented) is used only once the owner has checked its fingerprint and trusts it (`loom team trust`).

use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Digest;

use crate::cli::app::{App, Out};
use crate::clock::Ts;
use crate::domain::model::Source;
use crate::domain::ops::{self, Ctx};
use crate::error::{Error, Result};
use crate::hub::model::LaptopKey as HubKey;
use crate::store::{Reader, Tx};

/// Meta `team.pin.<person>.<laptop token id>`.
const PIN: &str = "team.pin.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub person: String,
    pub token_id: String,
    pub public_key: String,
    /// False for a laptop that appeared after the first contact, until the owner trusts it.
    pub trusted: bool,
    pub first_seen: Ts,
}

/// A key as people compare it out of band: the first 16 bytes of its SHA-256, in groups of four hex digits.
pub fn fingerprint(public_hex: &str) -> String {
    let d = sha2::Sha256::digest(public_hex.to_ascii_lowercase().as_bytes());
    d.iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .chunks(2)
        .map(|c| c.concat())
        .collect::<Vec<_>>()
        .join(" ")
}

fn key_of(person: &str, token: &str) -> String {
    format!("{PIN}{}.{token}", person.to_lowercase())
}

pub fn pins(r: &dyn Reader, person: Option<&str>) -> Result<Vec<Pin>> {
    let prefix = match person {
        Some(p) => format!("{PIN}{}.", p.to_lowercase()),
        None => PIN.to_string(),
    };
    Ok(r.meta_prefix(&prefix)?.into_iter().filter_map(|(_, v)| serde_json::from_str(&v).ok()).collect())
}

fn put(tx: &mut dyn Tx, p: &Pin) -> Result<()> {
    tx.set_meta(&key_of(&p.person, &p.token_id), &serde_json::to_string(p)?)
}

/// The keys of `person` this laptop may use, after checking what the hub hands out against the pins. The first
/// contact with a person pins every laptop the hub shows; a laptop that appears later is pinned untrusted and the
/// owner is told; a pinned laptop whose key changed refuses the whole call.
pub fn trusted(tx: &mut dyn Tx, ctx: &Ctx, person: &str, keys: &[HubKey]) -> Result<Vec<HubKey>> {
    let known = pins(&*tx, Some(person))?;
    let first = known.is_empty();
    let mut out = Vec::new();
    for k in keys.iter().filter(|k| k.person_id.eq_ignore_ascii_case(person)) {
        match known.iter().find(|p| p.token_id == k.token_id) {
            Some(p) if !p.public_key.eq_ignore_ascii_case(&k.public_key) => {
                return Err(Error::refused(format!(
                    "{person}'s laptop {} now shows a different key ({}; pinned {}): nothing was sent or opened. If \
                     {person} reinstalled that laptop, compare the new fingerprint with {person} and run `loom team \
                     trust {person} --reset`",
                    k.token_id,
                    fingerprint(&k.public_key),
                    fingerprint(&p.public_key)
                )));
            }
            Some(p) if p.trusted => out.push(k.clone()),
            Some(_) => {}
            None => {
                let pin = Pin {
                    person: person.to_lowercase(),
                    token_id: k.token_id.clone(),
                    public_key: k.public_key.to_ascii_lowercase(),
                    trusted: first,
                    first_seen: ctx.now,
                };
                put(tx, &pin)?;
                if first {
                    out.push(k.clone());
                } else {
                    ops::team::tell_owner(
                        tx,
                        ctx,
                        &format!(
                            "{person} has a new laptop on the hub ({}, fingerprint {}); nothing is sealed to it until \
                             you check the fingerprint with {person} and run `loom team trust {person}`",
                            k.token_id,
                            fingerprint(&k.public_key)
                        ),
                    )?;
                }
            }
        }
    }
    Ok(out)
}

/// Whether `public_key` is a trusted pinned key of `person`.
pub fn is_trusted(r: &dyn Reader, person: &str, public_key: &str) -> Result<bool> {
    Ok(pins(r, Some(person))?.iter().any(|p| p.trusted && p.public_key.eq_ignore_ascii_case(public_key)))
}

/// `loom team`: teammates' laptop keys.
#[derive(Debug, Subcommand)]
pub enum TeamCmd {
    /// This laptop's key and every teammate laptop key it pinned, with fingerprints to compare with each person.
    Keys,
    /// Trust the laptops the hub shows for a teammate now (after comparing fingerprints with them); --reset forgets
    /// their pins first, for a reinstalled laptop whose key changed.
    Trust {
        person: String,
        #[arg(long)]
        reset: bool,
    },
}

pub fn run(app: &mut App, cmd: TeamCmd) -> Result<Out> {
    match cmd {
        TeamCmd::Keys => {
            let mine = super::sealed::key(app)?.public_hex();
            let all = app.read(|r, _| pins(r, None))?;
            let mut lines = vec![format!("this laptop: {}", fingerprint(&mine))];
            lines.extend(all.iter().map(|p| {
                format!(
                    "{} {} {} {} (since {})",
                    p.person,
                    p.token_id,
                    fingerprint(&p.public_key),
                    if p.trusted { "trusted" } else { "new, not trusted yet: `loom team trust`" },
                    p.first_seen
                )
            }));
            Out::new(&json!({"mine": fingerprint(&mine), "pins": all}), lines.join("\n"))
        }
        TeamCmd::Trust { person, reset } => {
            app.write(Source::Cli, |_, ctx| {
                super::sealed::person_only(ctx, "trusting a teammate's laptop keys")?;
                ops::team::teammate(ctx.cfg, &person)
                    .map(|_| ())
                    .ok_or_else(|| Error::usage(format!("{person:?} is not a [team] member")))
            })?;
            let keys = super::sealed::hub(app)?.keys(&person)?;
            let done = app.write(Source::Cli, |tx, ctx| {
                let known = pins(&*tx, Some(&person))?;
                if reset {
                    for p in &known {
                        tx.delete_meta(&key_of(&p.person, &p.token_id))?;
                    }
                } else if let Some((k, p)) = keys.iter().find_map(|k| {
                    known
                        .iter()
                        .find(|p| p.token_id == k.token_id && !p.public_key.eq_ignore_ascii_case(&k.public_key))
                        .map(|p| (k, p))
                }) {
                    return Err(Error::refused(format!(
                        "{person}'s laptop {} shows a different key than the pinned one ({} vs {}): run `loom team \
                         trust {person} --reset` once you have compared it with {person}",
                        k.token_id,
                        fingerprint(&k.public_key),
                        fingerprint(&p.public_key)
                    )));
                }
                let mut out = Vec::new();
                for k in &keys {
                    let first_seen =
                        known.iter().find(|p| p.token_id == k.token_id && !reset).map_or(ctx.now, |p| p.first_seen);
                    let pin = Pin {
                        person: person.to_lowercase(),
                        token_id: k.token_id.clone(),
                        public_key: k.public_key.to_ascii_lowercase(),
                        trusted: true,
                        first_seen,
                    };
                    put(tx, &pin)?;
                    out.push(pin);
                }
                Ok(out)
            })?;
            let text = if done.is_empty() {
                format!("{person} has no linked laptop with a key on the hub")
            } else {
                done.iter()
                    .map(|p| format!("trusted {} {} {}", p.person, p.token_id, fingerprint(&p.public_key)))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Out::new(&done, text)
        }
    }
}
