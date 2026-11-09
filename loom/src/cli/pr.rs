//! WI-4: the synced PRs, read-only (`loom sync gh` fills them).

use clap::{Subcommand, ValueEnum};

use crate::cli::app::{App, Out};
use crate::domain::model::PrState;
use crate::error::Result;
use crate::gh::SyncedPr;
use crate::store::PrQuery;

#[derive(Debug, Subcommand)]
pub enum PrCmd {
    /// PRs as last synced, newest opened first. No GitHub call.
    List {
        /// Only the self actor's PRs.
        #[arg(long)]
        mine: bool,
        /// Default: open and draft.
        #[arg(long)]
        state: Option<StateFilter>,
        /// `owner/name` or just `name`.
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum StateFilter {
    Open,
    Draft,
    Merged,
    Closed,
    All,
}

pub fn run(app: &mut App, cmd: PrCmd) -> Result<Out> {
    let PrCmd::List { mine, state, repo, limit } = cmd;
    let states = match state {
        None => vec![PrState::Open, PrState::Draft],
        Some(StateFilter::All) => PrState::ALL.to_vec(),
        Some(StateFilter::Open) => vec![PrState::Open],
        Some(StateFilter::Draft) => vec![PrState::Draft],
        Some(StateFilter::Merged) => vec![PrState::Merged],
        Some(StateFilter::Closed) => vec![PrState::Closed],
    };
    let prs = app.read(|r, ctx| {
        let me = ctx.cfg.me.id.as_str();
        let mut rows: Vec<SyncedPr> = r
            .prs(&PrQuery { states, ..Default::default() })?
            .into_iter()
            .filter(|p| repo.as_deref().is_none_or(|want| p.repo == want || p.repo.rsplit('/').next() == Some(want)))
            .map(|p| SyncedPr { own: p.author_id.as_deref() == Some(me), pr: p })
            .filter(|p| !mine || p.own)
            .collect();
        rows.sort_by(|a, b| b.pr.opened_at.cmp(&a.pr.opened_at).then_with(|| a.pr.url.cmp(&b.pr.url)));
        rows.truncate(limit.unwrap_or(usize::MAX));
        Ok(rows)
    })?;
    let text = prs
        .iter()
        .map(|p| {
            let title = p.pr.title.as_deref().unwrap_or_default();
            format!("{} {} ci {} {}{}", p.pr.url, p.pr.state, p.pr.ci, title, if p.own { "" } else { " (read-only)" })
        })
        .collect::<Vec<_>>()
        .join("\n");
    Out::new(&prs, text)
}
