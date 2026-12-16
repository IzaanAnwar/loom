//! `loom feed` and `loom progress`: the board's Feed and Progress pages in the terminal.

use clap::Args;

use crate::cli::app::{App, Out};
use crate::domain::ops::{feed, progress};
use crate::error::{Error, Result};

#[derive(Args, Debug)]
pub struct FeedArgs {
    #[arg(long)]
    pub work: Option<String>,
    /// A `[gh.repos]` key (app), a repo name or owner/name.
    #[arg(long)]
    pub repo: Option<String>,
    #[arg(long)]
    pub person: Option<String>,
    /// A session id.
    #[arg(long)]
    pub session: Option<String>,
    /// push, pr, ci, deploy, release, stage, evidence, decision, room (comma-separated).
    #[arg(long)]
    pub kind: Option<String>,
    /// The `next` cursor of a previous page.
    #[arg(long)]
    pub before: Option<String>,
    /// Only lines since then: a duration back from now (`2h`, `1d`) or an RFC 3339 time.
    #[arg(long)]
    pub since: Option<String>,
    #[arg(long, default_value_t = 30)]
    pub limit: usize,
}

pub fn feed(app: &mut App, a: FeedArgs) -> Result<Out> {
    let f = feed::FeedFilter {
        work: a.work,
        repo: a.repo,
        person: a.person,
        session: a.session,
        kind: a.kind,
        before: a.before,
        changed_after: None,
        limit: Some(a.limit),
    };
    let now = app.clock.now();
    let since = a
        .since
        .as_deref()
        .map(|s| match crate::clock::parse_duration(s) {
            Ok(d) => Ok(now.minus(d)),
            Err(_) => s
                .parse::<crate::clock::Ts>()
                .map_err(|_| Error::usage(format!("--since {s:?}: a duration (2h) or an RFC 3339 time"))),
        })
        .transpose()?;
    let mut page = app.read(|r, ctx| feed::page(r, ctx, &f))?;
    if let Some(t) = since {
        let before = page.rows.len();
        page.rows.retain(|l| l.at >= t);
        if page.rows.len() < before {
            page.next = None;
        }
    }
    let mut lines: Vec<String> = page
        .rows
        .iter()
        .map(|l| {
            let items: Vec<&str> = l.works.iter().map(|w| w.id.as_str()).collect();
            let items = if items.is_empty() { String::new() } else { format!(" [{}]", items.join(", ")) };
            format!("{} {}{items}", l.at, l.text)
        })
        .collect();
    if lines.is_empty() {
        lines.push("Nothing in the feed for that filter.".into());
    }
    if let Some(next) = &page.next {
        lines.push(format!("more: loom feed --before '{next}'"));
    }
    Out::new(&page, lines.join("\n"))
}

#[derive(Args, Debug)]
pub struct ProgressArgs {
    /// How many weeks, this one included (1 to 26).
    #[arg(long, default_value_t = progress::WEEKS)]
    pub weeks: u32,
}

pub fn today(app: &mut App) -> Result<Out> {
    let today = app.read(crate::domain::ops::today::today)?;
    let board = &today.board;
    let mut lines = vec![format!("Today · {}", board.date), "\nNeeds you".into()];
    for row in &board.decisions {
        let d = &row.row.decision;
        lines.push(format!("{} {}\n{}\n{}", d.id, d.what, d.ask, d.unblocks));
        let context = &row.context;
        lines.extend(context.situation.iter().cloned());
        for (index, option) in d.options.iter().enumerate() {
            let description = context.descriptions.get(index).map(String::as_str).unwrap_or("");
            lines.push(format!("  {option}  {description}"));
        }
        for field in &context.fields {
            lines.push(format!("  {} = {}", field.name, field.value));
        }
        lines.extend(context.verify.iter().cloned());
        if let Some(diff) = &context.diff {
            lines.push(format!("Before\n{}\nAfter\n{}", diff.before, diff.after));
        }
    }
    for message in &board.asks {
        lines.push(format!("{} {}", message.id, message.text));
    }
    for pr in &board.reviews {
        lines.push(format!("Review {} ({})", pr.title.as_deref().unwrap_or("untitled"), pr.url));
    }
    lines.extend(board.blocked.iter().map(|work| {
        format!("Blocked · {} {} {}", work.id, work.title, work.block_note.as_deref().unwrap_or(""))
    }));
    for (heading, works) in [
        ("Today’s items", &board.today),
        ("In progress", &board.in_progress),
        ("Done today", &board.done_today),
    ] {
        lines.push(format!("\n{heading}"));
        lines.extend(works.iter().map(|w| format!("{} {}", w.id, w.title)));
    }
    lines.extend(board.warnings.iter().cloned());
    lines.push("\nThis week".into());
    let week = today.answers.iter().filter(|answer| answer.question != crate::domain::ops::today::Question::NeedsMe);
    lines.extend(week.map(|answer| answer.text.clone()));
    Out::new(&today, lines.join("\n"))
}

pub fn progress(app: &mut App, a: ProgressArgs) -> Result<Out> {
    let p = app.read(|r, ctx| progress::progress(r, ctx, Some(a.weeks)))?;
    let mut t = vec!["week        merged verified shipped started releases commits".to_string()];
    for w in &p.weeks {
        let day = w.start.to_string();
        t.push(format!(
            "{:<11} {:>6} {:>8} {:>7} {:>7} {:>8} {:>7}",
            &day[..10],
            w.merged,
            w.verified,
            w.shipped,
            w.started,
            w.releases,
            w.commits
        ));
    }
    t.push(String::new());
    for s in &p.stages {
        let h = |v: Option<f64>| v.map(|v| format!("{v:.1}h")).unwrap_or_else(|| "-".into());
        t.push(format!(
            "{:<12} median {} · p90 {} · n {} · waiting {} (oldest {})",
            s.stage.as_str(),
            h(s.median_h),
            h(s.p90_h),
            s.n,
            s.waiting,
            h(s.oldest_h)
        ));
    }
    Out::new(&p, t.join("\n"))
}
