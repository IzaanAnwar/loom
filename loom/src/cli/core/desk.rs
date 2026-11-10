//! `loom desk`: a session's private line to the owner (CER-316). The owner answers from the board's Room, and
//! that answer reaches the session as the owner's, through the room's inbox and the wake path.

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::domain::ops::{artefact, desk, msg};
use crate::error::Result;

#[derive(Debug, Subcommand)]
pub enum DeskCmd {
    /// Write to the owner's desk: a private thread between the owner and this session, maybe about an item.
    Say {
        text: String,
        /// The item it is about: the thread shows it, and so does the item's channel.
        #[arg(long)]
        work: Option<String>,
        /// A screenshot or text file to send with it (kept by loom), once per file.
        #[arg(long = "attach")]
        attach: Vec<std::path::PathBuf>,
    },
}

pub fn run(app: &mut App, cmd: DeskCmd) -> Result<Out> {
    match cmd {
        DeskCmd::Say { text, work, attach } => {
            let stored = attach
                .iter()
                .map(|p| {
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                    Ok((name, super::room::store_file(app, p)?))
                })
                .collect::<Result<Vec<_>>>()?;
            let dir = artefact::dir(app.db.path());
            let sent = app.write(Source::Cli, |tx, ctx| {
                let mut files = Vec::new();
                for (name, st) in &stored {
                    let session = ctx.session_id.clone();
                    let on =
                        artefact::On { work: work.as_deref(), msg: None, decision: None, desk: session.as_deref() };
                    let a = artefact::record(tx, ctx, name, st, &on, None)?;
                    let path = artefact::file(&dir, st).display().to_string();
                    files.push(msg::MsgFile { id: a.id, name: a.name, mime: st.mime.clone(), bytes: st.bytes, path });
                }
                desk::say(tx, ctx, &text, work.as_deref(), files)
            })?;
            let line = format!("{} is on the owner's desk; their answer reaches you as the owner's", sent.id);
            Out::new(&json!(sent), line)
        }
    }
}
