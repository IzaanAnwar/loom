//! Opening and describing sessions: the steps the CLI's `session` commands and the app's Sessions page share.

use serde::Serialize;

use crate::cli::app::App;
use crate::domain::model::Source;
use crate::domain::ops::resume::{self, Resume};
use crate::domain::ops::{describe, settings};
use crate::error::{Error, Result};
use crate::model_call::{self, Model};
use crate::terminal::{self, Terminal};

/// The licence to spend a model call: its field is private to this module, so only an owner's description
/// refresh here can make one, and nothing else in loom (the town above all) can call a model.
pub struct ModelPermit(());

/// A session's name, else the start of its id.
pub fn label(x: &Resume) -> String {
    x.name.clone().unwrap_or_else(|| x.session_id.chars().take(8).collect())
}

/// Opening a session is a person's act: agents and guests may only print the command.
fn person_only(app: &mut App) -> Result<()> {
    app.read(|_, ctx| match ctx.is_human() {
        true => Ok(()),
        false => Err(Error::refused(
            "only a person opens sessions: run it in your own terminal or use the app; `--print` shows the command",
        )),
    })
}

/// A resumed session; when no tab opened, why, and the line for the person to paste.
#[derive(Debug, Serialize)]
pub struct Resumed {
    #[serde(flatten)]
    pub session: Resume,
    pub opened: bool,
    pub not_opened: Option<String>,
    pub paste: Option<String>,
}

/// Opens `x` in a tab of `t`, or says why not; a tab that doesn't open releases the session's opening mark.
fn open_tab(app: &mut App, source: Source, x: &Resume, t: Terminal) -> Result<Option<String>> {
    let line = x.command.as_deref().unwrap_or_default();
    let opened = terminal::open(t, x.cwd.as_deref().unwrap_or_default(), line);
    let why = match &opened {
        Ok(Ok(())) => return Ok(None),
        Ok(Err(why)) => why.clone(),
        Err(e) => e.message.clone(),
    };
    app.write(source, |tx, ctx| resume::open_failed(tx, ctx, &x.session_id, &why))?;
    opened.map(|_| Some(why))
}

/// Opens a terminal tab on session `spec`, marked opening first so no second tab opens for it.
pub fn resume_session(app: &mut App, source: Source, spec: &str, t: Terminal) -> Result<Resumed> {
    person_only(app)?;
    let facts = crate::host::ResumeFacts::read();
    let x = app.write(source, |tx, ctx| {
        let x = resume::claim_one(tx, ctx, spec, &facts.probe())?;
        resume::backfill(tx, std::slice::from_ref(&x))?;
        Ok(x)
    })?;
    let not_opened = open_tab(app, source, &x, t)?;
    let paste = not_opened.as_ref().and(x.command.clone());
    Ok(Resumed { opened: not_opened.is_none(), not_opened, paste, session: x })
}

/// What a restore opened, and what it couldn't open with why.
#[derive(Debug, Serialize)]
pub struct Restored {
    pub opened: Vec<Resume>,
    pub failed: Vec<Failed>,
}

/// A session whose tab didn't open.
#[derive(Debug, Serialize)]
pub struct Failed {
    pub session_id: String,
    pub name: String,
    pub why: String,
    /// The line for the person to paste, when only the tab failed.
    pub paste: Option<String>,
}

/// Opens every session in the restore set (only `ids` when given), each marked opening first; one failure doesn't
/// stop the rest.
pub fn restore_sessions(
    app: &mut App,
    source: Source,
    within: Option<std::time::Duration>,
    ids: Option<&[String]>,
    t: Terminal,
) -> Result<Restored> {
    person_only(app)?;
    let facts = crate::host::ResumeFacts::read();
    let set = app.write(source, |tx, ctx| {
        let within = match within {
            Some(w) => w,
            None => settings::duration(&*tx, ctx.cfg, "session.restore_within")?,
        };
        let set = resume::claim_restore(tx, ctx, within, ids, &facts.probe())?;
        resume::backfill(tx, &set)?;
        Ok(set)
    })?;
    let mut done = Restored { opened: Vec::new(), failed: Vec::new() };
    for x in set {
        let (why, paste) = match open_tab(app, source, &x, t) {
            Ok(None) => {
                done.opened.push(x);
                continue;
            }
            Ok(Some(why)) => (why, x.command.clone()),
            Err(e) => (e.message, None),
        };
        done.failed.push(Failed { session_id: x.session_id.clone(), name: label(&x), why, paste });
    }
    Ok(done)
}

/// Why a Codex session's refresh is refused: no Codex call is proven to run with no tools, and the transcript it
/// reads may carry text written to steer a model.
pub const CODEX_REFUSED: &str = "Codex sessions aren't described by a model yet: loom can't prove a Codex call runs \
                                 with no tools. Write one with `loom session describe <session> --set \"...\"`";

/// Shows, refreshes or writes session `spec`'s description. A refresh asks Claude, and its answer is masked like the
/// question was; a Codex session's refresh is refused (`CODEX_REFUSED`).
pub fn describe_session(
    app: &mut App,
    source: Source,
    spec: &str,
    refresh: bool,
    text: Option<String>,
) -> Result<describe::Description> {
    let home = crate::host::home_dir();
    let live = Default::default();
    let probe = resume::Probe { home: &home, booted_at: None, runs: &|_, _| false, live: &live };
    let x = app.read(|r, ctx| resume::find(r, ctx.now, spec, &probe))?;
    let sid = x.session_id.clone();
    let words = match (text, refresh) {
        (Some(text), _) => Some((text, "hand")),
        (None, true) => {
            let req = app.read(|r, ctx| {
                describe::may_write(r, ctx, &sid)?;
                describe::request(r, ctx.cfg, &x, &home)
            })?;
            if req.runtime == crate::domain::runtime::CODEX {
                return Err(Error::refused(CODEX_REFUSED));
            }
            let answer = model_call::ask(&ModelPermit(()), &Model::Claude { config_dir: req.account }, &req.prompt)?;
            Some((answer, "model"))
        }
        (None, false) => None,
    };
    match words {
        Some((text, by)) => app.write(source, |tx, ctx| describe::set(tx, ctx, &sid, &text, by)),
        None => app.read(|r, _| {
            let s = r.session(&sid)?.ok_or_else(|| Error::not_found("session", &sid))?;
            describe::current(r, &s)
        }),
    }
}
