//! `loom secret` and `loom share` (CER-486): secrets go through the vault, files and reports through loom's own
//! durable store, never through a message's text or a scratchpad that a reboot clears.

use std::path::PathBuf;

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::domain::ops::{artefact, msg};
use crate::error::{Error, Result};
use crate::vault::{self, Store};

#[derive(Debug, Subcommand)]
pub enum SecretCmd {
    /// Store a value read from stdin under NAME (the owner's, from a terminal).
    Put { name: String },
    /// Let a session use NAME (the owner's).
    Grant {
        name: String,
        #[arg(long = "to")]
        session: String,
    },
    /// Take NAME back from a session (the owner's).
    Revoke {
        name: String,
        #[arg(long = "from")]
        session: String,
    },
    /// Run one command with NAME set in its environment; its output shows the value masked.
    Exec {
        name: String,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// The names in the vault and who may use each; never a value.
    List,
}

pub fn run(app: &mut App, cmd: SecretCmd) -> Result<Out> {
    let store = Store::for_db(app.db.path())?;
    match cmd {
        SecretCmd::Put { name } => {
            if !vault::valid_name(&name) {
                return Err(Error::usage(format!("a secret's name is an environment variable name, not {name:?}")));
            }
            if !app.read(|_, ctx| Ok(ctx.is_human()))? {
                return Err(Error::refused(
                    "only the owner puts a secret in the vault (`loom secret put` from a terminal)",
                ));
            }
            let value = vault::read_value(std::io::stdin().lock())?;
            store.put(&name, &value)?;
            let encrypted = store.encrypted();
            app.write(Source::Cli, |tx, ctx| vault::record_put(tx, ctx, &name, encrypted))?;
            let note = if encrypted { "" } else { " (a 0600 file: this machine has no Keychain, so not encrypted)" };
            Out::new(&json!({"name": name, "encrypted": encrypted}), format!("{name} is in the vault{note}"))
        }
        SecretCmd::Grant { name, session } => {
            app.write(Source::Cli, |tx, ctx| vault::grant(tx, ctx, &name, &session))?;
            Out::new(&json!({"name": name, "session": session}), format!("{session} may use {name}"))
        }
        SecretCmd::Revoke { name, session } => {
            app.write(Source::Cli, |tx, ctx| vault::revoke(tx, ctx, &name, &session))?;
            Out::new(&json!({"name": name, "session": session}), format!("{session} may no longer use {name}"))
        }
        SecretCmd::List => {
            let list = app.read(|r, _| vault::list(r))?;
            let text = if list.is_empty() {
                "The vault is empty. The owner adds a secret with `loom secret put NAME` (stdin).".to_string()
            } else {
                list.iter()
                    .map(|e| {
                        format!(
                            "{} · used by: {}",
                            e.name,
                            if e.sessions.is_empty() { "the owner".into() } else { e.sessions.join(", ") }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Out::new(&list, text)
        }
        SecretCmd::Exec { name, command } => {
            if !app.read(|r, ctx| vault::may_use(r, ctx, &name))? {
                return Err(Error::refused(format!(
                    "this session may not use {name}: the owner grants it (`loom secret grant {name} --to <session>`); \
                     ask with `loom decide ask`"
                )));
            }
            let value = store.get(&name)?.ok_or_else(|| Error::not_found("secret", &name))?;
            app.write(Source::Cli, |tx, ctx| vault::record_use(tx, ctx, &name, &command))?;
            let code = vault::exec(&name, &value, &command)?;
            Ok(Out { json: serde_json::Value::Null, text: String::new(), exit: code, raw: false })
        }
    }
}

/// `loom share <file> --to <member> | --work CER-n`: loom keeps the file (text scrubbed, images checked) and the
/// member or the item's thread gets a message naming it, so a report outlives the scratchpad it was written in.
#[derive(Debug, clap::Args)]
pub struct ShareArgs {
    pub file: PathBuf,
    #[arg(long, required_unless_present = "work")]
    pub to: Option<String>,
    #[arg(long)]
    pub work: Option<String>,
    #[arg(long)]
    pub note: Option<String>,
}

pub fn share(app: &mut App, a: ShareArgs) -> Result<Out> {
    let stored = super::room::store_file(app, &a.file)?;
    let name = a.file.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let to = a.to.clone().unwrap_or_else(|| "all".into());
    let text = match &a.note {
        Some(n) => format!("shared {name}: {n}"),
        None => format!("shared {name}"),
    };
    let (sent, art) = app.write(Source::Cli, |tx, ctx| {
        let post = msg::Post { to: Some(to.clone()), text: text.clone(), work: a.work.clone(), ..Default::default() };
        let sent = msg::post(tx, ctx, &post)?;
        let on = artefact::On { work: a.work.as_deref(), msg: Some(&sent.id), decision: None, desk: None };
        let art = artefact::record(tx, ctx, &name, &stored, &on, a.note.as_deref())?;
        Ok((sent, art))
    })?;
    let line =
        format!("{} kept as {} and sent ({}); `loom room artefact {}` copies it out", name, art.id, sent.id, art.id);
    Out::new(&json!({"artefact": art, "message": sent}), line)
}
