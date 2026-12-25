//! The web board's pages as desktop operations. Each reads or writes through the same domain operations the
//! board's JSON API called, on the desktop's own database and as its owner; results are those same types. Owner-only
//! acts take one system check (Touch ID) with loom's words, as `decision.answer` and `settings.set` do.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use loom::cli::app::App;
use loom::contract::*;
use loom::domain::model::{
    Decision, DecisionKind, DecisionState, Event, Horizon, Pr, Source, WorkRef, WorkState,
};
use loom::domain::ops::{self, Ctx, decide, need_decision, proven};
use loom::error::{Error, Result};
use loom::store::{DecisionQuery, EventQuery, Reader, RunQuery, WorkQuery};
use serde_json::{Value, json};

use crate::runtime::{arguments, ask_native, empty, require_owner, value};

/// A page's timeline holds this many of the newest events, as the board's did.
const TIMELINE_MAX: usize = 2000;
/// The docs page lists this many documents agents opened.
const RECENT_DOCS: usize = 50;
/// Search's empty state lists the owner's last few prompts, as the board's palette does.
const RECENT_PROMPTS: usize = 3;
/// A CSV or TSV document shows at most this many rows.
const MAX_ROWS: usize = 5000;

/// Whether `operation` is a page's: every operation from `now.get` on.
pub(crate) fn handles(operation: Operation) -> bool {
    let first = Operation::ALL.iter().position(|op| *op == Operation::NowGet);
    let at = Operation::ALL.iter().position(|op| *op == operation);
    matches!((first, at), (Some(first), Some(at)) if at >= first)
}

/// Runs one page operation. `None` when `operation` is not a page's (the runtime answers it).
pub(crate) fn dispatch(app: &mut App, operation: Operation, args: Value) -> Option<Result<Value>> {
    use Operation::*;
    Some(match operation {
        // Now and Decisions.
        NowGet => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::cockpit::now(r, ctx)?))),
        HomeGet => empty(args).and_then(|()| home(app)),
        CardsList => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::cards::cards(r, ctx)?))),
        BoardGet => empty(args).and_then(|()| {
            read(app, &|r, ctx| {
                let working = ops::work::working_of(&ops::cards::cards(r, ctx)?);
                value(ops::work::board_with(r, ctx, None, working)?)
            })
        }),
        DecisionList => arguments::<DecisionListArgs>(args).and_then(|a| {
            let query = DecisionQuery { states: vec![a.state.unwrap_or(DecisionState::Open)], ..Default::default() };
            read(app, &|r, ctx| value(decision_rows(r, ctx, decide::latest(decide::list(r, &query)?, a.limit))?))
        }),
        DecisionGet => arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, ctx| decision_view(r, ctx, &a.id))),
        DecisionCard => {
            arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, ctx| value(ops::cockpit::card_for(r, ctx, &a.id)?)))
        }
        DecisionDone | DecisionDrop => arguments::<ItemArgs>(args).and_then(|a| close_decision(app, operation, &a.id)),
        DecisionExplain => arguments::<ExplainArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| value(decide::explain(tx, ctx, &a.id, a.note.as_deref())?))
        }),
        DecisionSupersede => arguments::<SupersedeArgs>(args).and_then(|a| supersede(app, a)),
        PlanApprove => arguments::<PlanApproveArgs>(args).and_then(|a| approve_plan(app, a)),
        PresenceSet => arguments::<AwayArgs>(args).and_then(|a| {
            let away = a.away_for.as_deref().map(loom::clock::parse_duration).transpose()?;
            owner_write(app, |tx, ctx| {
                ops::cockpit::set_away(tx, ctx, away.map(|d| ctx.now.plus(d)))?;
                value(ops::cockpit::now(&*tx, ctx)?)
            })
        }),

        NeedsYouGet => empty(args).and_then(|()| needs_you(app)),
        NeedsYouMerge => arguments::<NeedsYouMergeArgs>(args).and_then(|a| needs_you_merge(app, &a)),
        NeedsYouHold => arguments::<NeedsYouHoldArgs>(args).and_then(|a| needs_you_hold(app, &a)),
        NeedsYouBatch => arguments::<NeedsYouBatchArgs>(args).and_then(|a| needs_you_batch(app, &a)),
        NeedsYouRemind => arguments::<NeedsYouRemindArgs>(args).and_then(|a| {
            let hours = a.hours.unwrap_or(ops::needs_you::REMIND_HOURS);
            owner_write(app, |tx, ctx| Ok(json!({"id": a.id, "until": ops::needs_you::remind(tx, ctx, &a.id, hours)?})))
        }),
        NeedsYouRun => arguments::<NeedsYouRunArgs>(args).and_then(|a| needs_you_run(app, &a)),
        NeedsYouApply => arguments::<ItemArgs>(args).and_then(|a| needs_you_apply(app, &a.id)),

        // Room.
        RoomWho => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::room::who(r, ctx, true)?))),
        RoomNow => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::room_now::now(r, ctx)?))),
        RoomChannels => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::channel::channels(r, ctx)?))),
        RoomStream => arguments::<StreamArgs>(args).and_then(|a| {
            let channel = a.channel.clone().unwrap_or_else(|| ops::channel::ALL.to_string());
            read(app, &|r, ctx| value(ops::channel::stream(r, ctx, &channel, a.before, a.notices)?))
        }),
        RoomRead => arguments::<ReadArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| value(ops::channel::mark_read(tx, ctx, &a.channel, a.upto)?))
        }),
        RoomMessage => {
            arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, ctx| value(ops::room::show(r, ctx, &a.id)?)))
        }
        RoomPost => arguments::<PostArgs>(args).and_then(|a| room_post(app, a)),
        RoomThreads => arguments::<HoursArgs>(args).and_then(|a| {
            let hours = a.hours.unwrap_or(24 * 7).min(24 * 90);
            read(app, &|r, ctx| value(ops::room::threads(r, ctx.now.minus(Duration::from_secs(hours * 3600)))?))
        }),
        RoomThread => {
            arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, ctx| value(ops::room::item_thread(r, ctx, &a.id)?)))
        }
        RoomDigest => arguments::<HoursArgs>(args).and_then(|a| {
            let hours = a.hours.unwrap_or(24).min(24 * 30);
            read(app, &|r, ctx| value(ops::room::digest(r, ctx.now, ctx.now.minus(Duration::from_secs(hours * 3600)))?))
        }),
        RoomSearch => arguments::<RoomSearchArgs>(args).and_then(|a| {
            read(app, &|r, ctx| value(ops::room::search(r, ctx, &a.q, a.work.as_deref(), ops::room::SEARCH_LIMIT)?))
        }),
        RoomOwner => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::owner_room::overview(r, ctx)?))),
        RoomSnapshot => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::near::view::snapshot(r, ctx)?))),
        RoomEvents => arguments::<RoomEventsArgs>(args).and_then(|a| {
            let limit = a.limit.unwrap_or(ops::near::view::EVENTS_MAX);
            read(app, &|r, ctx| value(ops::near::view::events(r, ctx, a.since_seq, limit)?))
        }),
        RoomDeskPin => arguments::<DeskPinArgs>(args)
            .and_then(|a| owner_write(app, |tx, ctx| value(ops::near::pin(tx, ctx, &a.session, a.x, a.z)?))),
        RoomDeskUnpin => arguments::<DeskArgs>(args)
            .and_then(|a| owner_write(app, |tx, ctx| value(ops::near::unpin(tx, ctx, &a.session)?))),
        RoomDeskHold => arguments::<DeskHoldArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| value(ops::near::hold(tx, ctx, Duration::from_secs(a.secs))?))
        }),
        SecretSend => arguments::<SecretSendArgs>(args).and_then(|a| secret_send(app, a)),
        SecretWaiting => {
            empty(args).and_then(|()| read(app, &|r, ctx| value(loom::link::sealed::waiting(r, ctx.now)?)))
        }
        SecretOpen => arguments::<ItemArgs>(args).and_then(|a| secret_open(app, &a.id)),

        // Agents and runs.
        AgentsList => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::home::agents(r, ctx)?))),
        RunGet => arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, _| run_view(r, &a.id))),
        SessionGet => arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, ctx| session_view(r, ctx, &a.id))),
        SessionMessage => arguments::<MessageArgs>(args)
            .and_then(|a| owner_write(app, |tx, ctx| value(ops::msg::send(tx, ctx, &a.id, &a.text)?))),
        SessionName => arguments::<NameArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| value(ops::claim::name_session(tx, ctx, Some(&a.id), &a.name)?))
        }),
        CoordGet => empty(args).and_then(|()| coord(app)),
        TeamGet => arguments::<DaysArgs>(args)
            .and_then(|a| read(app, &|r, ctx| value(ops::progress::team(r, ctx, a.days)?))),
        CapacityGet => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::capacity::compute(r, ctx)?))),
        ClaimRelease => arguments::<ClaimArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| Ok(json!({"released": ops::claim::release(tx, ctx, a.kind, &a.target)?})))
        }),
        AreaRelease => arguments::<AreaArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| {
                Ok(json!({"released": ops::area::unclaim(tx, ctx, &a.repo, a.glob.as_deref())?}))
            })
        }),

        // The item page.
        WorkGet => arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, ctx| work_view(r, ctx, &a.id))),
        WorkWhy => arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, ctx| value(ops::why::why(r, ctx, &a.id)?))),
        WorkComment => arguments::<CommentArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| value(ops::comment::add(tx, ctx, &a.id, &a.body_md, a.mirror)?))
        }),
        WorkHandoffSet => arguments::<HandoffArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| value(ops::handoff::write(tx, ctx, &a.id, &a.body_md, false)?))
        }),
        WorkPlan => arguments::<PlanArgs>(args)
            .and_then(|a| owner_write(app, |tx, ctx| value(ops::plan::plan(tx, ctx, &a.id, a.horizon, a.rank)?))),
        WorkPlanLive => {
            arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, ctx| value(ops::proposal::live(r, ctx, &a.id)?)))
        }
        WorkPlanReport => arguments::<ItemArgs>(args)
            .and_then(|a| read(app, &|r, ctx| value(ops::report::plan_report(r, ctx, &a.id)?))),
        WorkBurnUp => {
            arguments::<ItemArgs>(args).and_then(|a| read(app, &|r, ctx| value(ops::digest::burn_up(r, ctx, &a.id)?)))
        }
        WorkPrLink | WorkPrDismiss => arguments::<PrLinkArgs>(args).and_then(|a| pr_link(app, operation, a)),

        // Roadmap and plans.
        RoadmapGet => arguments::<RoadmapArgs>(args).and_then(|a| {
            let done_since = a.done_since.as_deref().map(str::parse).transpose()?;
            let query = ops::roadmap::RoadmapQuery { done_since, ..Default::default() };
            read(app, &|r, ctx| value(ops::roadmap::roadmap(r, ctx, &query)?))
        }),
        RoadmapSeen => arguments::<SeenArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| Ok(json!({"seen_seq": ops::roadmap::mark_seen(tx, ctx, a.seq)?})))
        }),
        RoadmapPromote => arguments::<PromoteArgs>(args).and_then(|a| promote(app, &a.id)),
        EpicsList => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::epic_rows::rows(r, ctx)?))),
        PlannedGet => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::plan::planned(r, ctx)?))),
        PlannedIssue => arguments::<IssueArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| value(ops::plan::plan_issue(tx, ctx, &a.issue, a.horizon)?))
        }),
        PlannedPark => arguments::<ParkArgs>(args).and_then(|a| {
            owner_write(app, |tx, ctx| Ok(json!({"parked": ops::plan::park_issues(tx, ctx, &a.refs)?})))
        }),
        OverviewGet => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::roadmap::overview(r, ctx)?))),
        ProgressGet => arguments::<WeeksArgs>(args)
            .and_then(|a| read(app, &|r, ctx| value(ops::progress::progress(r, ctx, a.weeks)?))),
        FlowGet => arguments::<WeeksArgs>(args).and_then(|a| {
            let weeks = a.weeks.unwrap_or(12).clamp(2, 52);
            read(app, &|r, ctx| value(ops::forecast::flow(r, ctx, weeks)?))
        }),

        // Insights and KPIs.
        InsightsGet => arguments::<WindowArgs>(args).and_then(|a| {
            if a.by.is_some() {
                return Err(Error::usage("insights take a window only"));
            }
            read(app, &|r, ctx| value(loom::kpi::insights::query(r, ctx.cfg, ctx.now, a.window.as_deref())?))
        }),
        InsightsTeam => arguments::<TeamInsightsArgs>(args).and_then(|a| team_insights(app, a)),
        KpiGet => arguments::<WindowArgs>(args).and_then(|a| {
            read(app, &|r, ctx| value(loom::kpi::query(r, ctx.cfg, ctx.now, a.window.as_deref(), a.by.as_deref())?))
        }),

        // Releases, reviews, rules, mistakes and learning.
        ReleasesGet => empty(args).and_then(|()| read(app, &releases)),
        TrainGet => arguments::<TrainArgs>(args).and_then(|a| {
            read(app, &|r, ctx| value(ops::train::train(r, ctx.cfg, ctx.now, a.repo.as_deref())?))
        }),
        ReviewList => empty(args).and_then(|()| {
            let (cfg, edits) = app.read(|r, ctx| Ok((ctx.cfg.clone(), ops::review::all_edits(r)?)))?;
            value(ops::review::profiles(&cfg, edits))
        }),
        ReviewSet => arguments::<ReviewSetArgs>(args).and_then(|a| review_set(app, a)),
        RulesList => empty(args).and_then(|()| read(app, &|r, _| value(ops::rule::list(r, true)?))),
        RuleConfirm | RuleRetire => rule_act(app, operation, args),
        MistakesList => arguments::<ops::mistake::Filter>(args).and_then(|f| {
            read(app, &|r, ctx| {
                let stats = ops::mistake::stats(r, ctx.cfg, &f, ctx.now)?;
                let limited = ops::mistake::Filter { limit: Some(f.limit.unwrap_or(200)), ..f.clone() };
                Ok(json!({"mistakes": ops::mistake::list(r, ctx.cfg, &limited)?, "stats": stats}))
            })
        }),
        MistakeNote => arguments::<MistakeNoteArgs>(args).and_then(|a| {
            let note = ops::mistake::Annotation {
                detected_by: a.detected_by,
                fix: a.fix,
                impact: a.impact,
                note: a.text,
                ..Default::default()
            };
            owner_write(app, |tx, ctx| value(ops::mistake::note(tx, ctx, &a.id, &note)?.mistake))
        }),
        LearningGet => {
            empty(args).and_then(|()| read(app, &|r, ctx| value(ops::learning::page(r, ctx.cfg, ctx.now)?)))
        }

        // Docs, search, feed, digest and settings.
        DocView => arguments::<DocArgs>(args).and_then(|a| doc_view(app, &a.path)),
        DocsRecent => empty(args).and_then(|()| {
            let roots = loom::doc::Roots::from_config(&app.cfg, app.db.path());
            let docs = app.read(|r, _| ops::doc::recent(r, RECENT_DOCS))?;
            let roots: Vec<String> = roots.allowed().iter().map(|p| p.to_string_lossy().into_owned()).collect();
            Ok(json!({"roots": roots, "docs": docs}))
        }),
        SearchQuery => arguments::<SearchArgs>(args).and_then(|a| search(app, a)),
        SearchPreview => arguments::<SearchPreviewArgs>(args).and_then(|a| {
            let db = loom::store::search::SearchDb::open(app.db.path(), true)?;
            let preview = loom::search::engine::preview(&db, &a.id)?;
            value(preview.ok_or_else(|| Error::not_found("search doc", &a.id))?)
        }),
        SearchChat => arguments::<SearchChatArgs>(args).and_then(|a| search_chat(app, a)),
        SearchRecent => empty(args).and_then(|()| {
            let db = loom::store::search::SearchDb::open(app.db.path(), true)?;
            value(loom::search::engine::recent_prompts(&db, &app.cfg, RECENT_PROMPTS)?)
        }),
        SearchLog => arguments::<SearchLogArgs>(args).and_then(|a| {
            let mut db = loom::store::search::SearchDb::open(app.db.path(), false)?;
            let logged = db.log_palette(app.clock.now(), &a.q, a.results, a.clicked_rank, a.ms_to_click)?;
            Ok(json!({ "logged": logged }))
        }),
        FeedGet => arguments::<FeedArgs>(args).and_then(|a| {
            let filter = ops::feed::FeedFilter {
                work: a.work,
                repo: a.repo,
                person: a.person,
                session: a.session,
                kind: a.kind,
                before: a.before,
                since: None,
                changed_after: None,
                limit: a.limit,
            };
            read(app, &|r, ctx| value(ops::feed::page(r, ctx, &filter)?))
        }),
        DigestGet => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::digest::digest(r, ctx)?))),
        SettingsGet => empty(args).and_then(|()| {
            if app.read(|_, ctx| Ok(require_owner(ctx).is_ok()))? {
                loom::cli::core::throttle::refresh_orgs(app, Source::Ui)?;
            }
            read(app, &|r, ctx| {
                let user_config = loom::config::Config::user_dir().map(|d| d.join("loom.toml").display().to_string());
                Ok(json!({
                    "config": ctx.cfg.source,
                    "user_config": user_config,
                    "guard": ctx.cfg.guard,
                    "version": env!("CARGO_PKG_VERSION"),
                    "repo_prefixes": ctx.cfg.gh.name_prefixes,
                    "capacity": capacity_view(r, ctx)?,
                    "grant": ops::grant::active(r, ctx.now)?,
                    "yard": loom::domain::town::yard::budget(r, ctx)?,
                }))
            })
        }),
        SettingsList => empty(args).and_then(|()| read(app, &|r, ctx| value(ops::settings::list(r, ctx.cfg)?))),
        CapacitySet => arguments::<CapacityArgs>(args).and_then(|a| capacity_set(app, a)),

        // This Mac's health.
        HealthGet => empty(args).and_then(|()| health(app)),
        CleanPreview => empty(args).and_then(|()| {
            app.read(|_, ctx| require_owner(ctx))?;
            value(loom::cli::core::clean::clean(app, false)?)
        }),
        CleanApply => arguments::<CleanApplyArgs>(args).and_then(|a| clean_apply(app, a)),
        IdleList => empty(args).and_then(|()| value(loom::host::idle::list())),
        IdleStop => arguments::<IdleStopArgs>(args).and_then(|a| idle_stop(app, a)),

        // Sessions.
        SessionsList => empty(args).and_then(|()| sessions_list(app)),
        SessionResume => arguments::<ItemArgs>(args).and_then(|a| session_resume(app, &a.id)),
        SessionsRestore => arguments::<SessionsRestoreArgs>(args).and_then(|a| sessions_restore(app, &a.ids)),
        SessionDescribe => arguments::<SessionDescribeArgs>(args).and_then(|a| session_describe(app, a)),

        // Full throttle.
        ThrottleOn => arguments::<ThrottleOnArgs>(args).and_then(|a| throttle_on(app, a)),
        ThrottleOff => empty(args).and_then(|()| {
            owner_write(app, |tx, ctx| Ok(json!({"on": false, "was": ops::throttle::off(tx, ctx)?})))
        }),
        // The owner's levers on agents and items.
        op if crate::steer::handles(op) => crate::steer::dispatch(app, op, args),

        _ => return None,
    })
}

/// Full throttle on for `for` (24h when left out): the owner confirms loom's words, its end and the logins it
/// covers, with one system check, as `loom throttle full` asks. The logins are checked again as it is written.
fn throttle_on(app: &mut App, a: ThrottleOnArgs) -> Result<Value> {
    if a.span.is_some() && a.until.is_some() {
        return Err(Error::usage("give `for` or `until`, not both"));
    }
    let span = a.span.as_deref().map(loom::clock::parse_duration).transpose()?;
    app.read(|_, ctx| require_owner(ctx))?;
    loom::cli::core::throttle::refresh_orgs(app, Source::Ui)?;
    let terms = app.read(|r, ctx| ops::throttle::terms(r, ctx, a.until.or(span.map(|d| ctx.now.plus(d)))))?;
    confirm(app, loom::owner::Act::FullThrottle, &ops::throttle::words(terms.until, &terms.owners, &terms.orgs))?;
    owner_write(app, |tx, ctx| {
        if ops::throttle::terms(&*tx, ctx, Some(terms.until))? != terms {
            let why = "the logins full throttle covers changed, or their organisations did. Turn it on again";
            return Err(Error::refused(why));
        }
        Ok(json!({"on": true, "throttle": ops::throttle::on(tx, ctx, Some(terms.until))?}))
    })
}

/// Recent sessions with their resume command, restore mark and description.
fn sessions_list(app: &mut App) -> Result<Value> {
    let facts = loom::host::ResumeFacts::read();
    app.read(|r, ctx| {
        let within = ops::settings::duration(r, ctx.cfg, "session.restore_within")?;
        let mut rows = Vec::new();
        for x in ops::resume::list(r, ctx.now, within, &facts.probe())? {
            let mut row = value(&x)?;
            if let Some(s) = r.session(&x.session_id)? {
                row["description"] = value(ops::describe::current(r, &s)?)?;
            }
            rows.push(row);
        }
        Ok(Value::Array(rows))
    })
}

/// A session's description: shown, refreshed by its runtime's small model, or written by the owner.
fn session_describe(app: &mut App, a: SessionDescribeArgs) -> Result<Value> {
    value(loom::sessions::describe_session(app, Source::Ui, &a.id, a.refresh, a.text)?)
}

/// The `session.terminal` setting, else Ghostty or iTerm when installed, else Terminal.
pub(crate) fn session_terminal(app: &mut App) -> Result<loom::terminal::Terminal> {
    let setting = app.read(|r, ctx| ops::settings::get(r, ctx.cfg, "session.terminal"))?;
    loom::terminal::choose(&setting, None, &loom::terminal::installed)
}

/// Opens one session in a new terminal tab; refused while it runs or opens.
fn session_resume(app: &mut App, id: &str) -> Result<Value> {
    let terminal = session_terminal(app)?;
    value(loom::sessions::resume_session(app, Source::Ui, id, terminal)?)
}

/// Opens the restore set the page showed (`ids`), one tab each; returns those opened and those that failed.
fn sessions_restore(app: &mut App, ids: &[String]) -> Result<Value> {
    let terminal = session_terminal(app)?;
    value(loom::sessions::restore_sessions(app, Source::Ui, None, Some(ids), terminal)?)
}

pub(crate) fn read(app: &mut App, f: &dyn Fn(&dyn Reader, &Ctx) -> Result<Value>) -> Result<Value> {
    app.read(|r, ctx| f(r, ctx))
}

/// A write only the desktop's owner makes, as the board's signed-in owner.
pub(crate) fn owner_write(app: &mut App, f: impl FnOnce(&mut dyn loom::store::Tx, &Ctx) -> Result<Value>) -> Result<Value> {
    app.write(Source::Ui, |tx, ctx| {
        require_owner(ctx)?;
        f(tx, ctx)
    })
}

/// The owner confirms an act with loom's words: one system check (Touch ID or the password) for a critical act
/// (`owner::Act`), none for an ordinary one (the signed-in owner, as on the board), never for a test database.
/// Nothing is written when it is declined.
pub(crate) fn confirm(app: &mut App, act: loom::owner::Act, words: &str) -> Result<()> {
    let ask = app.read(|r, ctx| {
        require_owner(ctx)?;
        ask_native(r)
    })?;
    if ask { loom::owner::confirm_action(act, words) } else { Ok(()) }
}

/// One line of an owner's text in a confirm dialog.
pub(crate) fn line(text: &str) -> String {
    let first = text.lines().next().unwrap_or_default().trim();
    if first.chars().count() > 120 { format!("{}…", first.chars().take(119).collect::<String>()) } else { first.into() }
}

/// Needs you: scripts that ended answer their asks and stale rows close first, then every row the owner can act
/// on, most blocking first, with any merge or script started from it.
fn needs_you(app: &mut App) -> Result<Value> {
    record_ended(app)?;
    let runs = merge_runs();
    owner_write(app, |tx, ctx| {
        ops::needs_you::sweep(tx, ctx)?;
        let mut list = ops::needs_you::list(&*tx, ctx.cfg, ctx.now)?;
        list.show_merges(&runs);
        list.show_scripts(&scripts_running());
        value(list)
    })
}

/// Scripts started from Needs you, by ask id: None while running, then the answer and last lines their end gave.
static SCRIPTS: Mutex<BTreeMap<String, Option<(String, String)>>> = Mutex::new(BTreeMap::new());

fn scripts_running() -> Vec<String> {
    let scripts = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner());
    scripts.iter().filter(|(_, done)| done.is_none()).map(|(id, _)| id.clone()).collect()
}

/// Each script that ended since the last look answers its ask ("Ran" or "Failed (exit N)") with its last lines.
/// One that can't be recorded stays in the registry for the next look. A run started by an app that quit before it
/// ended is answered "Interrupted".
fn record_ended(app: &mut App) -> Result<()> {
    let ended: Vec<(String, String, String)> = {
        let scripts = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner());
        scripts.iter().filter_map(|(id, done)| done.clone().map(|(a, t)| (id.clone(), a, t))).collect()
    };
    for (id, answer, tail) in ended {
        owner_write(app, |tx, ctx| {
            ops::needs_you::ended(tx, ctx, &id, &answer, &tail)?;
            Ok(Value::Null)
        })?;
        SCRIPTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    }
    let watched: Vec<String> = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
    owner_write(app, |tx, ctx| value(ops::needs_you::interrupted(tx, ctx, &watched)?))?;
    Ok(())
}

/// The owner puts a row on hold with why, or takes it off.
fn needs_you_hold(app: &mut App, args: &NeedsYouHoldArgs) -> Result<Value> {
    owner_write(app, |tx, ctx| {
        ops::needs_you::set_hold(tx, ctx, &args.subject, args.on, args.reason.as_deref())?;
        Ok(json!({"subject": args.subject, "on": args.on}))
    })
}

/// Merges started from Needs you, by PR url, with when each ended.
static MERGES: Mutex<BTreeMap<String, (ops::needs_you::MergeRun, Option<Instant>)>> = Mutex::new(BTreeMap::new());

/// How long an ended merge's last words stay on its row.
const MERGE_SAID_FOR: Duration = Duration::from_secs(600);

fn merge_runs() -> BTreeMap<String, ops::needs_you::MergeRun> {
    let mut runs = MERGES.lock().unwrap_or_else(|e| e.into_inner());
    runs.retain(|_, (_, ended)| ended.is_none_or(|at| at.elapsed() < MERGE_SAID_FOR));
    runs.iter().map(|(pr, (run, _))| (pr.clone(), run.clone())).collect()
}

fn set_merge(pr: &str, running: bool, said: String) {
    let run = ops::needs_you::MergeRun { running, said };
    let ended = (!running).then(Instant::now);
    MERGES.lock().unwrap_or_else(|e| e.into_inner()).insert(pr.to_string(), (run, ended));
}

/// The Merge button of a ready PR's row: only a PR Needs you shows ready, at the head it showed, after the owner's
/// system check with loom's words. It runs the merge `loom pr merge` runs, pinned to that head, on its own thread so
/// the app stays live; the row shows how it goes.
fn needs_you_merge(app: &mut App, args: &NeedsYouMergeArgs) -> Result<Value> {
    if merge_runs().get(&args.pr).is_some_and(|run| run.running) {
        return Err(Error::refused(format!("{} is already merging", args.pr)));
    }
    let words = app.read(|r, ctx| {
        require_owner(ctx)?;
        ops::needs_you::merge_words(r, ctx.cfg, ctx.now, &args.pr, &args.head)
    })?;
    confirm(app, loom::owner::Act::Merge, &words)?;
    let (owner, name, number) = loom::gh::parse_pr_url(&args.pr)?;
    let mut command = loom::cli::pr::merge_command(&format!("{owner}/{name}"), number, &[]);
    command.env("PATH", merge_path()).env("MWG_EXPECT_HEAD", &args.head);
    set_merge(&args.pr, true, "merging…".into());
    let pr = args.pr.clone();
    std::thread::spawn(move || {
        let (ok, said) = match command.output() {
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stderr);
                let last: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).rev().take(2).collect();
                (out.status.success(), last.into_iter().rev().collect::<Vec<_>>().join(" "))
            }
            Err(e) => (false, format!("cannot run the merge: {e}")),
        };
        set_merge(&pr, false, if ok { "merged".into() } else { format!("the merge stopped: {said}") });
    });
    Ok(json!({"merging": args.pr}))
}

/// A bulk button: one system check whose words list every row covers exactly those rows at the heads shown; the
/// record keeps those words. Gates are approved together in one write, rechecked there, so either all pass or none
/// does. Merges run one after another on their own thread, each pinned to its head; each row shows how its merge went.
fn needs_you_batch(app: &mut App, args: &NeedsYouBatchArgs) -> Result<Value> {
    use ops::needs_you::{BulkKind, batch_words};
    let running = merge_runs();
    if args.items.iter().any(|i| running.get(&i.id).is_some_and(|run| run.running)) {
        return Err(Error::refused("one of these PRs is already merging"));
    }
    let batch = app.read(|r, ctx| {
        require_owner(ctx)?;
        batch_words(r, ctx.cfg, ctx.now, args.kind, &args.items)
    })?;
    confirm(app, batch.act, &batch.words)?;
    let ids: Vec<String> = args.items.iter().map(|i| i.id.clone()).collect();
    if args.kind == BulkKind::Approve {
        // Only the gates still ready: the ones the words leave out are neither recorded nor approved.
        let ids: Vec<String> = batch.gates.iter().map(|g| g.id.clone()).collect();
        return owner_write(app, |tx, ctx| {
            if batch_words(&*tx, ctx.cfg, ctx.now, args.kind, &args.items)?.words != batch.words {
                return Err(Error::refused("these gates changed while confirming: look at Needs you again"));
            }
            ops::needs_you::batched(tx, ctx, args.kind, &batch.words, &ids)?;
            for gate in &batch.gates {
                let how = decide::How {
                    relayed: false,
                    context: Some(format!("the owner's one confirmation of a batch: {}", batch.words)),
                    head: gate.head.clone(),
                };
                decide::answer_with(tx, ctx, &gate.id, &gate.answer, &how)??;
            }
            Ok(json!({"approved": ids}))
        });
    }
    owner_write(app, |tx, ctx| {
        ops::needs_you::batched(tx, ctx, args.kind, &batch.words, &ids)?;
        Ok(Value::Null)
    })?;
    let mut merges = Vec::new();
    for item in &args.items {
        let (owner, name, number) = loom::gh::parse_pr_url(&item.id)?;
        let mut command = loom::cli::pr::merge_command(&format!("{owner}/{name}"), number, &[]);
        command.env("PATH", merge_path()).env("MWG_EXPECT_HEAD", item.head.as_deref().unwrap_or_default());
        set_merge(&item.id, true, "waiting to merge…".into());
        merges.push((item.id.clone(), command));
    }
    std::thread::spawn(move || {
        for (pr, mut command) in merges {
            set_merge(&pr, true, "merging…".into());
            let (ok, said) = run_merge(&mut command);
            set_merge(&pr, false, if ok { "merged".into() } else { format!("the merge stopped: {said}") });
        }
    });
    Ok(json!({"merging": ids}))
}

/// Runs one merge command: whether it merged, and its last words.
fn run_merge(command: &mut std::process::Command) -> (bool, String) {
    match command.output() {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stderr);
            let last: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).rev().take(2).collect();
            (out.status.success(), last.into_iter().rev().collect::<Vec<_>>().join(" "))
        }
        Err(e) => (false, format!("cannot run the merge: {e}")),
    }
}

/// A Run ask's button: once the owner confirms loom's words with his system check, the exact text he was shown
/// (read once, hash checked) runs as bash's command in the folder the agent asked from, on their own thread. A script
/// runs at most once; its end answers the ask.
fn needs_you_run(app: &mut App, args: &NeedsYouRunArgs) -> Result<Value> {
    use ops::needs_you::{RUN_TIMEOUT, execute, pinned_text, run_plan, started};
    record_ended(app)?;
    let plan = app.read(|r, ctx| {
        require_owner(ctx)?;
        run_plan(r, &args.id, &args.sha256)
    })?;
    {
        let mut scripts = SCRIPTS.lock().unwrap_or_else(|e| e.into_inner());
        if scripts.contains_key(&args.id) {
            return Err(Error::refused(format!("{} is already running", args.id)));
        }
        scripts.insert(args.id.clone(), None);
    }
    let release = || SCRIPTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&args.id);
    let begun = confirm(app, loom::owner::Act::Script, &plan.words)
        .and_then(|()| pinned_text(&plan))
        .and_then(|text| owner_write(app, |tx, ctx| started(tx, ctx, &plan).map(|()| Value::Null)).map(|_| text));
    let text = match begun {
        Ok(text) => text,
        Err(e) => {
            release();
            return Err(e);
        }
    };
    let id = args.id.clone();
    std::thread::spawn(move || {
        let ended = execute(&plan, text, RUN_TIMEOUT);
        SCRIPTS.lock().unwrap_or_else(|e| e.into_inner()).insert(id, Some(ended));
    });
    Ok(json!({"running": args.id}))
}

/// An Apply ask's button: the setting is set through the settings path, under the owner's system check with
/// `key = value (now …)` for a critical or owner-only key (the app's own sheet shows the same for any other), then
/// the ask is answered "Applied".
fn needs_you_apply(app: &mut App, id: &str) -> Result<Value> {
    let plan = app.read(|r, ctx| {
        require_owner(ctx)?;
        ops::needs_you::apply_plan(r, ctx.cfg, id)
    })?;
    let args = SettingArgs { key: plan.key.clone(), value: Some(plan.value.clone()) };
    crate::runtime::set_setting_for(app, args, plan.act, Some(&plan.words))?;
    owner_write(app, |tx, ctx| {
        if ops::needs_you::apply_plan(&*tx, ctx.cfg, id).is_err() {
            return Ok(json!({"applied": plan.key}));
        }
        value(decide::answer_with(tx, ctx, id, "Applied", &decide::How::default())??)
    })
}

/// The PATH the merge runs with: the app starts with a short one, so loom's and gh's usual homes come first.
fn merge_path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let rest = std::env::var("PATH").unwrap_or_default();
    format!("{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin:{rest}")
}

fn home(app: &mut App) -> Result<Value> {
    use ops::home::{HomePart, assemble, home_part};
    let home = app.read(|r, ctx| {
        let head = home_part(r, ctx, HomePart::Head)?;
        let live = home_part(r, ctx, HomePart::Live)?;
        let rest = home_part(r, ctx, HomePart::Rest)?;
        let throttle = ops::throttle::active(r, ctx.now)?;
        Ok((assemble(ctx, head, live, rest), r.locks()?, ops::grant::active(r, ctx.now)?, ctx.cfg.clone(), throttle))
    })?;
    let (home, locks, grant, cfg, throttle) = home;
    let mut view = value(home)?;
    view["throttle"] = value(throttle.as_ref().map(|t| json!({"throttle": t, "line": ops::throttle::line(&cfg, t)})))?;
    view["machine"] = value(loom::server::machine::read(&cfg, locks, grant))?;
    view["demo"] = false.into();
    Ok(view)
}

fn timeline(r: &dyn Reader, query: EventQuery) -> Result<Vec<Event>> {
    let mut events = r.events(&EventQuery { newest_first: true, limit: Some(TIMELINE_MAX), ..query })?;
    events.sort_by(|a, b| a.ts.cmp(&b.ts).then(a.seq.cmp(&b.seq)));
    Ok(events)
}

fn work_ref(r: &dyn Reader, id: Option<&str>) -> Result<Option<WorkRef>> {
    Ok(match id {
        Some(id) => r.work(id)?.map(|w| WorkRef::from(&w)),
        None => None,
    })
}

fn decision_view(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Value> {
    let decision = decide::get(r, id)?;
    let events = timeline(r, EventQuery { decision_id: Some(id.to_string()), ..Default::default() })?;
    let conflicts: Vec<_> = decide::conflicts(r, ctx.now)?
        .into_iter()
        .filter(|c| c.decision == id || c.other.as_deref() == Some(id))
        .collect();
    let owner_confirms = match decision.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten() {
        Some(parent) if decision.state != DecisionState::Open => {
            ops::proposal::waits_on_owner(r, ctx, &decision, &parent)?
        }
        _ => false,
    };
    Ok(json!({
        "work": work_ref(r, decision.work_id.as_deref())?,
        "answers": decide::history(r, id)?,
        "decision": decision,
        "events": events,
        "conflicts": conflicts,
        "owner_confirms": owner_confirms,
    }))
}

/// Done or Drop. Closing a gate is the owner's, with loom's words in the system check.
fn close_decision(app: &mut App, operation: Operation, id: &str) -> Result<Value> {
    let decision = app.read(|r, ctx| {
        require_owner(ctx)?;
        need_decision(r, id)
    })?;
    if decision.gate_for.is_some() {
        // Closing or dropping a gate lets what it holds through, unapproved: the dialog says so.
        let act = loom::owner::Act::of_gate(decision.gate_for);
        let words = format!("Let gate {} through without approval: {}", decision.id, line(&decision.what));
        confirm(app, act, &words)?;
    }
    owner_write(app, |tx, ctx| {
        if need_decision(&*tx, id)? != decision {
            return Err(Error::refused("this decision changed. Review the current request first"));
        }
        let closed = if operation == Operation::DecisionDone { decide::done(tx, ctx, id)? } else { decide::drop(tx, ctx, id, None)? };
        value(closed)
    })
}

/// A new answer to an answered decision. Turning a gate to an approval takes the same owner proof as approving it
/// first, bound to the PR head it shows; the head is checked again as the answer is written.
fn supersede(app: &mut App, a: SupersedeArgs) -> Result<Value> {
    let (decision, approval) = app.read(|r, ctx| {
        require_owner(ctx)?;
        let decision = need_decision(r, &a.id)?;
        let approval = (decision.gate_for.is_some() && decide::gate_approves(decision.kind, &decision.options, &a.answer))
            .then(|| proven::gate_prompt(r, &decision))
            .transpose()?;
        Ok((decision, approval))
    })?;
    if let Some((words, head)) = approval {
        let ask = app.read(|r, _| ask_native(r))?;
        let act = loom::owner::Act::of_gate(decision.gate_for);
        let proof =
            proven::Proven::by(words, head, &|text| if ask { loom::owner::confirm_action(act, text) } else { Ok(()) })?;
        return owner_write(app, |tx, ctx| value(proven::supersede(tx, ctx, &decision, &a.answer, &a.reason, &proof)?));
    }
    if decision.gate_for.is_some() {
        // Not an approval (that took the branch above): ordinary.
        let act = loom::owner::Act::Ordinary;
        confirm(app, act, &format!("Change the answer to gate {} to \"{}\"", decision.id, line(&a.answer)))?;
    }
    owner_write(app, |tx, ctx| {
        if need_decision(&*tx, &a.id)? != decision {
            return Err(Error::refused("this decision changed. Review the current request first"));
        }
        value(decide::supersede(tx, ctx, &a.id, &a.answer, &a.reason, &decide::How::default())?)
    })
}

/// "Approve and create": an approval is the owner's, confirmed with the plan's own words.
fn approve_plan(app: &mut App, a: PlanApproveArgs) -> Result<Value> {
    let (decision, parent) = app.read(|r, ctx| {
        require_owner(ctx)?;
        Ok((need_decision(r, &a.decision)?, ops::need_work(r, &a.id)?))
    })?;
    if decision.kind != DecisionKind::Approval || decision.work_id.as_deref() != Some(parent.id.as_str()) {
        return Err(Error::usage(format!("{} is not the plan approval of {}", decision.id, parent.id)));
    }
    let words = format!("Approve plan {} and create its items under {}: {}", decision.id, parent.id, line(&parent.title));
    confirm(app, loom::owner::Act::of_plan(), &words)?;
    owner_write(app, |tx, ctx| {
        if need_decision(&*tx, &a.decision)? != decision {
            return Err(Error::refused("this plan changed. Review the current proposal first"));
        }
        value(ops::proposal::approve(tx, ctx, &a.id, &a.decision)?)
    })
}

fn room_post(app: &mut App, a: PostArgs) -> Result<Value> {
    use ops::msg::Kind;
    let kind = match (a.reply_to.is_some(), a.kind.as_deref()) {
        (true, _) => Kind::Reply,
        (false, None | Some("fyi")) => Kind::Fyi,
        (false, Some("request")) => Kind::Request,
        (false, Some("handoff")) => Kind::Handoff,
        (false, Some(k)) => return Err(Error::usage(format!("unknown message kind {k:?}: fyi, request or handoff"))),
    };
    if kind == Kind::Handoff && a.work.is_none() {
        return Err(Error::usage("a handoff names its item"));
    }
    let by = a.by.as_deref().map(loom::clock::parse_duration).transpose()?;
    owner_write(app, |tx, ctx| {
        let work = match a.work.as_deref() {
            // A shared item's thread is posted to by its shared id; `msg::post` keeps it apart from local items.
            Some(w) if w.parse::<loom::contract::SharedId>().is_ok() => Some(w.to_string()),
            Some(w) => Some(ops::need_work(&*tx, w)?.id),
            None => None,
        };
        let post = ops::msg::Post {
            kind,
            to: a.to,
            to_teammate: a.teammate,
            text: a.text,
            work,
            reply_to: a.reply_to,
            by: by.map(|d| ctx.now.plus(d)),
            ..Default::default()
        };
        value(ops::msg::post(tx, ctx, &post)?)
    })
}

/// A secret to one teammate, sealed to each of their linked laptops; the value is never echoed back.
fn secret_send(app: &mut App, a: SecretSendArgs) -> Result<Value> {
    use loom::domain::team::sealed::SealedKind;
    app.read(|_, ctx| require_owner(ctx))?;
    let sent = loom::link::sealed::send(app, Source::Ui, SealedKind::Secret, &a.to, &a.label, None, a.value.into_bytes())?;
    value(sent)
}

/// Opens one send, once: a secret's value, or a file saved to the Downloads folder.
fn secret_open(app: &mut App, id: &str) -> Result<Value> {
    use loom::domain::team::sealed::SealedKind;
    app.read(|_, ctx| require_owner(ctx))?;
    let now = app.clock.now();
    let w = app.read(|r, _| loom::link::sealed::find(r, now, id))?;
    match w.kind {
        SealedKind::Secret => {
            let opened = loom::link::sealed::take(app, Source::Ui, id)?;
            Ok(json!({
                "id": w.id, "kind": "secret", "label": w.label, "from": w.from,
                "value": String::from_utf8_lossy(&opened.bytes),
            }))
        }
        SealedKind::File | SealedKind::Attachment => {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from).ok_or_else(|| Error::usage("no home folder"))?;
            let (_, path) = loom::link::sealed::take_into(app, Source::Ui, &w, &home.join("Downloads"))?;
            Ok(json!({"id": w.id, "kind": "file", "label": w.label, "from": w.from, "saved": path}))
        }
    }
}

fn run_view(r: &dyn Reader, id: &str) -> Result<Value> {
    let run = r.run(id)?.ok_or_else(|| Error::not_found("run", id))?;
    let parent = match &run.parent_run_id {
        Some(p) => r.run(p)?,
        None => None,
    };
    let children = r.runs(&RunQuery { parent_run_id: Some(id.to_string()), ..Default::default() })?;
    let events = timeline(r, EventQuery { run_id: Some(id.to_string()), ..Default::default() })?;
    let mut names = BTreeMap::new();
    for x in std::iter::once(&run).chain(parent.as_ref()).chain(&children) {
        names.insert(x.id.clone(), ops::names::run_name(r, x)?);
    }
    Ok(json!({
        "work": work_ref(r, run.work_id.as_deref())?,
        "run": run, "parent": parent, "children": children, "events": events, "names": names,
    }))
}

fn session_view(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Value> {
    let session = r.session(id)?.ok_or_else(|| Error::not_found("session", id))?;
    Ok(json!({
        "lane": ops::home::lane(r, ctx, &session)?,
        "areas": ops::area::active(r, ctx.now, Some(id))?,
        "claims": r.claims(Some(id))?,
        "repos": ops::area::session_repos(r, ctx.cfg, &session)?,
        "messages": ops::msg::thread(r, ctx.now, id)?,
        "finished": ops::session::finished(r, id, ctx.now)?,
        "session": session,
    }))
}

/// Coordination: live processes, locks, claims and the machine's health.
fn coord(app: &mut App) -> Result<Value> {
    let cfg = app.cfg.clone();
    let pids = loom::host::named(ops::process::ORBSTACK);
    let rss = loom::host::rss(&pids);
    let orbstack: Vec<loom::host::Proc> = pids
        .iter()
        .map(|p| loom::host::Proc {
            pid: *p,
            command: ops::process::ORBSTACK.into(),
            rss_bytes: rss.get(p).copied(),
            ..Default::default()
        })
        .collect();
    let (facts, health) = loom::server::machine::health(&cfg);
    let (listeners, host) = (loom::host::listeners(), loom::host::hostname());
    let coord = app.read(|r, ctx| {
        let seen = ops::process::Seen { listeners: &listeners, orbstack: &orbstack, host: &host, alive: &loom::host::alive };
        let procs = ops::process::view(r, ctx, &seen)?.into_iter().filter(|p| p.alive).collect();
        ops::coord::view(r, ctx, procs)
    })?;
    let mut view = value(coord)?;
    // Every session's claims and areas, each with who holds it: the owner frees one a stopped session left.
    let (claims, areas) = app.read(|r, ctx| Ok((ops::coord::held_claims(r)?, ops::area::active(r, ctx.now, None)?)))?;
    view["claims"] = value(claims)?;
    view["areas"] = value(areas)?;
    view["facts"] = value(facts)?;
    view["health"] = value(health)?;
    view["guard"] = value(&cfg.guard)?;
    Ok(view)
}

/// The item page: the item with its proof matrix, lineage (PRs, CI, deploys), thread, handoff, children's progress
/// and facts.
fn work_view(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Value> {
    let mut detail = ops::work::show(r, id)?;
    ops::proof::fill(r, ctx.cfg, ctx.now, &mut detail)?;
    let lineage = ops::lineage::for_work(r, ctx.cfg, ctx.now, &detail.work)?;
    let decisions = decision_rows(r, ctx, std::mem::take(&mut detail.decisions))?;
    let mut view = value(&detail)?;
    view["decisions"] = value(decisions)?;
    view["lineage"] = value(lineage)?;
    view["thread"] = value(ops::thread::for_work(r, id)?)?;
    view["handoff"] = value(ops::handoff::get(r, id)?)?;
    view["progress"] = value(ops::roadmap::progress_of(r, ctx, id)?)?;
    view["facts"] = value(ops::item_facts::for_work(r, ctx, id)?)?;
    Ok(view)
}

/// Decisions as the apps list them, each saying who answered it.
fn decision_rows(r: &dyn Reader, ctx: &Ctx, decisions: Vec<Decision>) -> Result<Vec<DecisionRow>> {
    decisions.into_iter().map(|d| decide::answered_row(r, &ctx.cfg.me.id, d)).collect()
}

fn pr_link(app: &mut App, operation: Operation, a: PrLinkArgs) -> Result<Value> {
    loom::gh::parse_pr_url(&a.pr)?;
    owner_write(app, |tx, ctx| {
        let pr: Pr = if operation == Operation::WorkPrLink {
            loom::gh::sync::link_pr(tx, ctx, &a.id, &a.pr)?
        } else {
            let reason = a.reason.as_deref().unwrap_or("not this item's PR (dismissed in the app)");
            loom::gh::sync::unlink_pr(tx, ctx, &a.id, &a.pr, reason)?
        };
        value(pr)
    })
}

/// Promoting is the owner's: the epic and its children still waiting go on now. A plan, never a stage.
fn promote(app: &mut App, id: &str) -> Result<Value> {
    let (epic, waiting) = app.read(|r, ctx| {
        require_owner(ctx)?;
        let epic = ops::need_work(r, id)?;
        let waiting: Vec<String> = r
            .works(&WorkQuery { parent_id: Some(epic.id.clone()), ..Default::default() })?
            .into_iter()
            .filter(|w| matches!(w.state, WorkState::Backlog | WorkState::Todo) && w.horizon != Horizon::Now)
            .map(|w| w.id)
            .collect();
        Ok((epic, waiting))
    })?;
    let words = format!("Put {} and {} waiting children on now: {}", epic.id, waiting.len(), line(&epic.title));
    confirm(app, loom::owner::Act::Ordinary, &words)?;
    owner_write(app, |tx, ctx| {
        let mut planned = Vec::new();
        if epic.horizon != Horizon::Now {
            planned.push(ops::plan::plan(tx, ctx, &epic.id, Horizon::Now, None)?.id);
        }
        for child in &waiting {
            planned.push(ops::plan::plan(tx, ctx, child, Horizon::Now, None)?.id);
        }
        Ok(json!({"planned": planned}))
    })
}

/// The hub's team insights and its weekly charts. Both are the hub's facts; this laptop only reads them.
fn team_insights(app: &mut App, a: TeamInsightsArgs) -> Result<Value> {
    let days = a.days.unwrap_or(30).clamp(1, 365);
    let weeks = a.weeks.unwrap_or(12).clamp(1, 52);
    let hub = loom::link::linked_hub(app)?.ok_or_else(|| Error::refused("link this laptop to a hub with loom link join"))?;
    hub.team_insights(days, weeks)
}

fn releases(r: &dyn Reader, ctx: &Ctx) -> Result<Value> {
    let mut releases = r.releases()?;
    releases.sort_by_key(|r| std::cmp::Reverse(r.recorded_at));
    let services = loom::gh::release::status(r, &ctx.cfg.gh)?;
    let detected: std::collections::BTreeSet<String> = r
        .events(&EventQuery { kinds: vec![loom::domain::event::ty::RELEASE_RECORDED.into()], ..Default::default() })?
        .into_iter()
        .filter(|e| e.source == Source::Sync)
        .filter_map(|e| e.subject)
        .collect();
    let checked = loom::domain::project::checked_releases(r, i64::MAX - 1)?;
    let due = ops::truth::CHECKS_DUE.as_secs() as i64;
    let mut rows = Vec::new();
    for release in releases {
        let work = release.work_ids.iter().filter_map(|id| work_ref(r, Some(id)).transpose()).collect::<Result<Vec<_>>>()?;
        let is_checked = checked.contains(&release.id);
        let mut row = value(&release)?;
        row["work"] = value(work)?;
        row["detected"] = detected.contains(&release.id).into();
        row["checked"] = is_checked.into();
        row["checks_missing"] = (!is_checked && ctx.now.secs_since(release.recorded_at) >= due).into();
        rows.push(row);
    }
    Ok(json!({
        "at": ctx.now,
        "synced_at": r.prs_synced_at()?,
        "services": services,
        "releases": rows,
        "leases": ops::lock::release_leases(r, ctx.now)?,
    }))
}

/// The owner's review profile for a repo: confirmed once, as every owner-only setting.
fn review_set(app: &mut App, a: ReviewSetArgs) -> Result<Value> {
    confirm(app, loom::owner::Act::Ordinary, &format!("Change the review profile of {}", line(&a.repo)))?;
    let (cfg, key, edits) = app.write(Source::Ui, |tx, ctx| {
        require_owner(ctx)?;
        ops::review::set(tx, ctx, &a.repo, &a.body_md, a.why.as_deref())?;
        let key = ops::review::key_of(ctx.cfg, &a.repo)?;
        Ok((ctx.cfg.clone(), key.clone(), ops::review::edits(&*tx, &key)?))
    })?;
    value(ops::review::profile(&cfg, &key, edits)?)
}

/// Accept (confirm) or reject (retire) a rule: the owner's, with the rule's own words in the system check.
fn rule_act(app: &mut App, operation: Operation, args: Value) -> Result<Value> {
    let (id, why) = if operation == Operation::RuleConfirm {
        (arguments::<ItemArgs>(args)?.id, None)
    } else {
        let a: RetireArgs = arguments(args)?;
        (a.id, Some(a.why))
    };
    let rule = app.read(|r, ctx| {
        require_owner(ctx)?;
        r.rules(true)?.into_iter().find(|rule| rule.id == id).ok_or_else(|| Error::not_found("rule", &id))
    })?;
    let verb = if why.is_none() { "Accept" } else { "Retire" };
    confirm(app, loom::owner::Act::Ordinary, &format!("{verb} rule {}: {}", rule.id, line(&rule.text)))?;
    owner_write(app, |tx, ctx| {
        let done = match &why {
            None => ops::rule::confirm(tx, ctx, &id)?,
            Some(why) => ops::rule::retire(tx, ctx, &id, why)?,
        };
        value(done)
    })
}

/// A local document the reader may show (`loom doc open`): its kind, and its text for the kinds read as text.
/// Images and PDFs are shown by the app from `path`, which passed the reader's allowed folders.
fn doc_view(app: &mut App, path: &str) -> Result<Value> {
    use loom::doc::Kind;
    if path.trim().is_empty() {
        return Err(Error::usage("path is required"));
    }
    let roots = loom::doc::Roots::from_config(&app.cfg, app.db.path());
    let doc = roots.resolve(Path::new(path))?;
    let meta = std::fs::metadata(&doc.path)?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| loom::clock::Ts::from_unix_ms(d.as_millis() as i64));
    let mut view = json!({
        "path": doc.path,
        "name": doc.path.file_name().map(|n| n.to_string_lossy().into_owned()),
        "dir": doc.path.parent().map(|d| d.to_string_lossy().into_owned()),
        "kind": doc.kind,
        "size": doc.size,
        "modified": modified,
        "truncated": false,
    });
    if doc.kind.is_text() {
        let (_, text) = roots.read_text(&doc.path)?;
        match doc.kind {
            Kind::Csv | Kind::Tsv => {
                let (rows, cut) = loom::doc::table(&text, doc.kind == Kind::Tsv, MAX_ROWS)?;
                view["rows"] = value(rows)?;
                view["truncated"] = cut.into();
            }
            _ => {
                if doc.kind == Kind::Code {
                    view["language"] = doc.path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).into();
                }
                view["text"] = text.into();
            }
        }
    }
    Ok(view)
}

/// The owner's search: the words and, unless `quick`, loom's rows caught up first and the meaning leg on the keeper's
/// model (this app's when it keeps the index, `loom serve`'s over the socket when that does).
fn search(app: &mut App, a: SearchArgs) -> Result<Value> {
    use loom::search::{engine, fresh, sock};
    let path = app.db.path().to_path_buf();
    // Only the full pass catches up: the as-you-type pass never waits for the index's writer turn.
    if !a.quick {
        fresh::catch_up_quietly(&path, &app.cfg);
    }
    let request = engine::Request {
        q: a.q,
        kinds: a.kinds,
        limit: a.limit.unwrap_or(20).clamp(1, engine::MAX_ROWS),
        now: Some(app.clock.now()),
        embed: (!a.quick).then(|| sock::embed_for(&path)),
        semantic: Some(sock::status_for(&path)),
        quick: a.quick,
        correct: !a.exact,
        ..Default::default()
    };
    let db = loom::store::search::SearchDb::open(&path, true)?;
    value(engine::search(&db, &app.cfg, &request)?)
}

/// A conversation moment a search hit opens at.
fn search_chat(app: &mut App, a: SearchChatArgs) -> Result<Value> {
    let db = loom::store::search::SearchDb::open(app.db.path(), true)?;
    let (path, session) = loom::search::chat::transcript_of(&db, &a.session)?;
    let cwd = app.read(|r, _| Ok(r.session(&a.session)?.and_then(|x| x.cwd)))?;
    value(loom::search::chat::view(&path, &a.session, session, a.at, cwd.as_deref())?)
}

fn capacity_view(r: &dyn Reader, ctx: &Ctx) -> Result<Value> {
    let settings = ops::capacity::settings(r)?;
    Ok(json!({
        "builders": ops::capacity::builders_limit(r, ctx.cfg)?,
        "builders_default": ctx.cfg.capacity.builders,
        "heavy": ops::lock::holders(r, ctx.cfg, "heavy")?,
        "heavy_default": ctx.cfg.domain.get("heavy").map_or(1, |d| d.holders.max(1)),
        "pools": settings.pools,
    }))
}

/// The builder and heavy-run limits are owner-only settings: one system check with the new numbers.
fn capacity_set(app: &mut App, a: CapacityArgs) -> Result<Value> {
    use ops::capacity::Change;
    let mut changes = Vec::new();
    let mut words = Vec::new();
    if let Some(n) = a.builders {
        changes.push(Change::Builders(n));
        words.push(format!("builders to {n}"));
    }
    if a.clear_builders == Some(true) {
        if a.builders.is_some() {
            return Err(Error::usage("give builders or clear_builders, not both"));
        }
        changes.push(Change::ClearBuilders);
        words.push("drop the builder ceiling (builders follow the machine)".to_string());
    }
    if let Some(n) = a.heavy {
        changes.push(Change::Holders("heavy".into(), n));
        words.push(format!("heavy runs to {n}"));
    }
    if changes.is_empty() {
        return Err(Error::usage("nothing to change"));
    }
    confirm(app, loom::owner::Act::Ordinary, &format!("Set loom's capacity: {}", words.join(", ")))?;
    owner_write(app, |tx, ctx| {
        for change in changes {
            ops::capacity::set(tx, ctx, change, a.why.as_deref())?;
        }
        capacity_view(&*tx, ctx)
    })
}

/// The health strip: the host's facts read now, against loom's limits.
fn health(app: &mut App) -> Result<Value> {
    let work = loom::server::machine::work_dir(&app.cfg);
    let facts = loom::host::facts(&work);
    let total = loom::host::df(&work).map(|(_, total)| total);
    let idle = loom::host::idle::list().len();
    let running = loom::cli::core::heavy::running_now(app, None)?;
    app.read(|r, ctx| value(ops::machine_health::view(r, ctx, &facts, total, idle, &running)?))
}

/// Removes the items the owner saw in the preview, and says what each freed.
fn clean_apply(app: &mut App, a: CleanApplyArgs) -> Result<Value> {
    if a.only.is_empty() {
        return Err(Error::usage("nothing to remove"));
    }
    let n = a.only.len();
    let words = format!("Free up space: remove {n} item{}", if n == 1 { "" } else { "s" });
    confirm(app, loom::owner::Act::Ordinary, &words)?;
    let report = loom::cli::core::clean::clean_only(app, &a.only)?;
    loom::cli::core::clean::tell_room(app, &report);
    value(report)
}

/// Stops loom's own leftover processes among `pids`; any other pid is kept, with why.
fn idle_stop(app: &mut App, a: IdleStopArgs) -> Result<Value> {
    if a.pids.is_empty() {
        return Err(Error::usage("no process named"));
    }
    let n = a.pids.len();
    let words = format!("Stop {n} of loom's leftover process{}", if n == 1 { "" } else { "es" });
    confirm(app, loom::owner::Act::Ordinary, &words)?;
    value(loom::host::idle::stop(&a.pids))
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom::cli::app::Caller;
    use loom::clock::SystemClock;
    use loom::config::Config;

    fn scratch(name: &str) -> App {
        scratch_with(name, "")
    }

    fn scratch_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("loom-ffi-pages-{name}-{}", std::process::id()))
    }

    fn scratch_with(name: &str, config: &str) -> App {
        let dir = scratch_dir(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config::layered(config, "test config").unwrap();
        // Search reads no transcripts or docs of this machine's: the default accounts glob names the owner's own.
        if !config.contains("[search]") {
            cfg.search.transcripts.clear();
            cfg.search.docs.clear();
            cfg.search.accounts = Some(String::new());
        }
        // loom/.cargo/config.toml births test databases without owner proof: no Touch ID is asked.
        App::open_embedded(cfg, &dir.join("loom.db"), Caller::default(), Box::new(SystemClock)).unwrap()
    }

    fn fixtures() -> serde_json::Map<String, Value> {
        serde_json::from_str(include_str!("../../fixtures/contract/page-args.json")).unwrap()
    }

    fn page_ops() -> &'static [Operation] {
        let first = Operation::ALL.iter().position(|op| *op == Operation::NowGet).unwrap();
        &Operation::ALL[first..]
    }

    /// Every page operation is answered here, never by the runtime's other arms.
    #[test]
    fn every_page_operation_is_dispatched() {
        let mut app = scratch("dispatch");
        for op in page_ops() {
            // A refused or failed call still dispatched; `None` would mean the operation fell through.
            assert!(dispatch(&mut app, *op, json!({"unexpected": true})).is_some(), "{} is not dispatched", op.name());
        }
        assert!(dispatch(&mut app, Operation::Today, json!({})).is_none(), "the runtime keeps its own operations");
        assert!(page_ops().iter().all(|op| handles(*op)) && !handles(Operation::GithubReposPick));
    }

    /// Each page's read answers on a new database with its fixture's arguments (or says what is missing).
    #[test]
    fn page_reads_answer_on_an_empty_database() {
        let mut app = scratch("reads");
        let args = fixtures();
        let reads = [
            ("now.get", "cards"),
            ("home.get", "machine"),
            ("cards.list", ""),
            ("board.get", "columns"),
            ("decision.list", ""),
            ("room.who", "members"),
            ("room.now", "outcomes"),
            ("room.channels", ""),
            ("room.threads", ""),
            ("room.digest", ""),
            ("room.owner", ""),
            ("room.snapshot", "spots"),
            ("room.events", "presence"),
            ("secret.waiting", ""),
            ("agents.list", ""),
            ("team.get", ""),
            ("capacity.get", ""),
            ("roadmap.get", ""),
            ("epics.list", ""),
            ("planned.get", ""),
            ("overview.get", ""),
            ("progress.get", ""),
            ("flow.get", ""),
            ("insights.get", ""),
            ("kpi.get", ""),
            ("releases.get", "services"),
            ("rules.list", ""),
            ("mistakes.list", "stats"),
            ("learning.get", ""),
            ("docs.recent", "roots"),
            ("feed.get", "rows"),
            ("digest.get", ""),
            ("settings.get", "capacity"),
            ("settings.list", ""),
            ("health.get", "disk"),
            ("idle.list", ""),
            ("search.recent", ""),
            ("search.query", "groups"),
        ];
        for (name, key) in reads {
            let op = Operation::parse(name).unwrap();
            let mut given = args[name].clone();
            // A filter naming fixture rows narrows to nothing on an empty database; the read itself must answer.
            if matches!(name, "feed.get" | "mistakes.list") {
                given = json!({});
            }
            let answer = dispatch(&mut app, op, given).unwrap().unwrap_or_else(|e| panic!("{name}: {}", e.message));
            if !key.is_empty() {
                assert!(answer.get(key).is_some(), "{name} answers with {key}: {answer}");
            }
        }
    }

    /// Reads of one record name what is missing; arguments are checked against the contract.
    #[test]
    fn page_reads_of_a_missing_record_say_so() {
        let mut app = scratch("missing");
        let args = fixtures();
        for name in [
            "decision.get",
            "decision.card",
            "run.get",
            "session.get",
            "work.get",
            "work.why",
            "room.thread",
            "search.preview",
            "search.chat",
        ] {
            let op = Operation::parse(name).unwrap();
            let error = dispatch(&mut app, op, args[name].clone()).unwrap().unwrap_err();
            assert!(error.message.contains("no ") || error.message.contains("not found"), "{name}: {}", error.message);
        }
        let error = dispatch(&mut app, Operation::NowGet, json!({"x": 1})).unwrap().unwrap_err();
        assert!(error.message.contains("empty JSON object"));
        let error = dispatch(&mut app, Operation::RoomPost, json!({"text": "hi", "colour": "red"})).unwrap().unwrap_err();
        assert!(error.message.contains("invalid arguments"));
    }

    /// The item page holds the proof matrix, lineage, thread and handoff; the owner's comment and handoff
    /// land on it; a plan change never moves the stage.
    #[test]
    fn item_page_writes_reach_the_item() {
        let mut app = scratch("item");
        let created = app
            .write(Source::Ui, |tx, ctx| {
                let input = loom::domain::input::WorkCreate {
                    title: "Example item".into(),
                    kind: Some(loom::domain::model::WorkType::Feature),
                    ..Default::default()
                };
                ops::work::create(tx, ctx, &input)
            })
            .unwrap();
        let id = created.work.id.clone();
        let call = |app: &mut App, op: Operation, args: Value| dispatch(app, op, args).unwrap().unwrap();
        call(&mut app, Operation::WorkComment, json!({"id": id, "body_md": "looks right"}));
        call(&mut app, Operation::WorkHandoffSet, json!({"id": id, "body_md": "next: QA"}));
        let before = call(&mut app, Operation::WorkGet, json!({"id": id}));
        call(&mut app, Operation::WorkPlan, json!({"id": id, "horizon": "later"}));
        let view = call(&mut app, Operation::WorkGet, json!({"id": id}));
        for key in ["work", "lineage", "thread", "handoff", "facts", "comments"] {
            assert!(view.get(key).is_some(), "the item page has {key}: {view}");
        }
        assert_eq!(view["work"]["horizon"], "later");
        assert_eq!(view["work"]["stage"], before["work"]["stage"], "a plan never moves the stage");
        assert_eq!(view["comments"][0]["body_md"], "looks right");
        assert!(view["handoff"]["body_md"].as_str().unwrap().contains("next: QA"));
        let why = call(&mut app, Operation::WorkWhy, json!({"id": id}));
        assert!(why.is_object());
        let promoted = call(&mut app, Operation::RoadmapPromote, json!({"id": id}));
        assert_eq!(promoted["planned"], json!([id]), "promote puts the epic on now");
    }

    /// The owner turns full throttle on for a span and off again from the app; a session's window may do neither.
    #[test]
    fn the_owner_turns_full_throttle_on_and_off() {
        let config = "[self]\nid = \"sam\"\ngh_login = \"sam-gh\"\n\
                      [gh.repos]\napp = \"acme/app\"\ntools = \"sam-gh/tools\"\n";
        let mut app = scratch_with("throttle", config);
        let call = |app: &mut App, op: Operation, args: Value| dispatch(app, op, args).unwrap();
        let reach = app.read(|r, ctx| ops::throttle::reach(r, ctx.cfg, None)).unwrap();
        let (covers, misses) = (vec!["sam-gh/tools".to_string()], vec!["acme/app".to_string()]);
        assert_eq!((reach.from, reach.covers, reach.misses), ("self", covers, misses));
        let on = call(&mut app, Operation::ThrottleOn, json!({"for": "4h"})).unwrap();
        assert_eq!((&on["on"], &on["throttle"]["owners"]), (&json!(true), &json!(["sam-gh"])), "{on}");
        let until: loom::clock::Ts = serde_json::from_value(on["throttle"]["until"].clone()).unwrap();
        let now = app.clock.now();
        assert!(until > now.plus(Duration::from_secs(3 * 3600)) && until <= now.plus(Duration::from_secs(4 * 3600)));
        let too_long = call(&mut app, Operation::ThrottleOn, json!({"for": "8d"})).unwrap_err();
        assert!(too_long.message.contains("at most 7 days"), "{}", too_long.message);

        let path = app.db.path().to_path_buf();
        let session = Caller { session_id: Some("s1".into()), ..Default::default() };
        let mut agent = App::open_embedded(app.cfg.clone(), &path, session, Box::new(SystemClock)).unwrap();
        for (op, args) in [(Operation::ThrottleOn, json!({})), (Operation::ThrottleOff, json!({}))] {
            let refused = call(&mut agent, op, args).unwrap_err();
            assert!(refused.message.contains("desktop owner"), "{}: {}", op.name(), refused.message);
        }

        let off = call(&mut app, Operation::ThrottleOff, json!({})).unwrap();
        assert_eq!((&off["on"], &off["was"]["until"]), (&json!(false), &on["throttle"]["until"]), "{off}");
        assert!(app.read(|r, ctx| ops::throttle::active(r, ctx.now)).unwrap().is_none());
        let again = call(&mut app, Operation::ThrottleOff, json!({})).unwrap();
        assert_eq!(again["was"], Value::Null, "off twice changes nothing");
    }

    /// With logins that own none of the configured repos, full throttle would cover nothing, and loom says so.
    #[test]
    fn full_throttle_says_which_repos_it_would_cover() {
        let config = "[self]\nid = \"sam\"\ngh_login = \"sam-work\"\n[gh.repos]\napp = \"acme/app\"\n";
        let mut app = scratch_with("throttle-reach", config);
        let reach = |app: &mut App| app.read(|r, ctx| ops::throttle::reach(r, ctx.cfg, None)).unwrap();
        let none = reach(&mut app);
        assert_eq!((none.logins, none.from, none.covers.len()), (vec!["sam-work".to_string()], "self", 0));
        let logins = |tx: &mut dyn loom::store::Tx, ctx: &Ctx| {
            ops::settings::set(tx, ctx, ops::throttle::OWN_LOGINS, Some("ACME"), None)
        };
        app.write(Source::Ui, logins).unwrap();
        let some = reach(&mut app);
        assert_eq!((some.from, some.covers, some.misses.len()), ("setting", vec!["acme/app".to_string()], 0));
        let settings = dispatch(&mut app, Operation::SettingsGet, json!({})).unwrap().unwrap();
        assert!(settings["grant"].is_null() && settings["yard"]["budget"].as_i64() > Some(0), "{settings}");
    }

    /// While full throttle is on, Today counts the repos it covers by the logins it was turned on for, which are what
    /// merges by, and names newer logins apart until it is turned on again with them for the same end.
    #[test]
    fn full_throttle_on_covers_by_the_logins_it_was_turned_on_for() {
        let config = "[self]\nid = \"sam\"\ngh_login = \"sam-work\"\n[gh.repos]\napp = \"acme/app\"\n";
        let mut app = scratch_with("throttle-owners", config);
        let set_logins = |app: &mut App, to: &'static str| {
            let write = |tx: &mut dyn loom::store::Tx, ctx: &Ctx| {
                ops::settings::set(tx, ctx, ops::throttle::OWN_LOGINS, Some(to), None)
            };
            app.write(Source::Ui, write).unwrap();
        };
        let today = |app: &mut App| {
            crate::views::today(app, crate::views::TodayArgs::default(), false).unwrap()["throttle"].clone()
        };
        let on = dispatch(&mut app, Operation::ThrottleOn, json!({"for": "4h"})).unwrap().unwrap();
        let until = on["throttle"]["until"].clone();

        // Turned on for logins that cover nothing; new logins that would cover the repo change nothing yet.
        set_logins(&mut app, "ACME");
        let state = today(&mut app);
        let counted = (&state["reach"]["covers"], &state["reach"]["logins"]);
        assert_eq!(counted, (&json!([]), &json!(["sam-work"])), "{state}");
        assert_eq!(state["reach"]["pending_logins"], json!(["ACME"]));

        // Turned on again with them, for the same end.
        let both = dispatch(&mut app, Operation::ThrottleOn, json!({"for": "1h", "until": until})).unwrap();
        assert!(both.unwrap_err().message.contains("not both"));
        let again = dispatch(&mut app, Operation::ThrottleOn, json!({"until": until})).unwrap().unwrap();
        assert_eq!((&again["throttle"]["until"], &again["throttle"]["owners"]), (&until, &json!(["ACME"])));
        let state = today(&mut app);
        assert_eq!(state["reach"]["covers"], json!(["acme/app"]));
        assert!(state["reach"].get("pending_logins").is_none(), "{state}");

        // The other way: logins changed away while on still cover the repo until it is turned on again.
        set_logins(&mut app, "sam-work");
        let state = today(&mut app);
        let counted = (&state["reach"]["covers"], &state["reach"]["pending_logins"]);
        assert_eq!(counted, (&json!(["acme/app"]), &json!(["sam-work"])));
    }

    /// An item the owner just wrote is found by the app's search at once, with no `loom serve`: the search brings
    /// loom's rows up to the event log first. The as-you-type pass finds it too, and the palette's log takes the search.
    #[test]
    fn the_app_finds_an_item_right_after_it_is_written() {
        let mut app = scratch("search-fresh");
        let path = app.db.path().to_path_buf();
        let db = loom::store::search::SearchDb::open(&path, false).unwrap();
        loom::search::index::Indexer::new(db, &app.cfg).unwrap().once(app.clock.now()).unwrap();
        let created = app
            .write(Source::Ui, |tx, ctx| {
                let input = loom::domain::input::WorkCreate {
                    title: "Quokka resume after a reboot".into(),
                    kind: Some(loom::domain::model::WorkType::Feature),
                    ..Default::default()
                };
                ops::work::create(tx, ctx, &input)
            })
            .unwrap();
        let key = format!("work:{}", created.work.id);
        // A second holder of the word makes it common enough to be the spelling a typo is searched as.
        app.write(Source::Ui, |tx, ctx| {
            let input = loom::domain::input::WorkCreate {
                title: "Quokka count".into(),
                kind: Some(loom::domain::model::WorkType::Feature),
                ..Default::default()
            };
            ops::work::create(tx, ctx, &input)
        })
        .unwrap();
        let ask = |app: &mut App, args: Value| dispatch(app, Operation::SearchQuery, args).unwrap().unwrap();
        // The as-you-type pass never takes the writer's turn: it reads the index as it stands.
        let early = ask(&mut app, json!({"q": "quokka resume", "quick": true}));
        assert_ne!(early["index"]["behind"], 0, "the quick pass left the catch-up to the full one: {}", early["index"]);
        // The app's runtime keeps the index; a test app starts its keeper here, after the quick pass's look.
        use loom::search::fresh;
        let _keeper = fresh::start_keeper(path.clone(), app.cfg.clone(), false, fresh::embedder(&path)).unwrap();
        let start = std::time::Instant::now();
        while !fresh::keeps(&path) {
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "the keeper never took its lock");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        for quick in [false, true] {
            let found = ask(&mut app, json!({"q": "quokka resume", "quick": quick}));
            assert_eq!(found["top"]["id"], key, "quick {quick}: {found}");
            assert_eq!(found["index"]["behind"], 0, "caught up: {}", found["index"]);
            // The meaning leg is the app's own model: without its files it says so, never that a server is missing.
            assert_ne!(found["index"]["semantic"], "no_serve", "{}", found["index"]);
        }
        let fixed = ask(&mut app, json!({"q": "quokkka resume", "quick": true}));
        assert_eq!((&fixed["corrected_from"], &fixed["top"]["id"]), (&json!("quokkka resume"), &json!(key)), "{fixed}");
        let typed = ask(&mut app, json!({"q": "quokkka resume", "quick": true, "exact": true}));
        assert_eq!((&typed["total"], &typed["suggestion"]), (&json!(0), &json!("quokka resume")), "{typed}");
        let only_prs =
            dispatch(&mut app, Operation::SearchQuery, json!({"q": "quokka", "kinds": ["pr"]})).unwrap().unwrap();
        assert_eq!(only_prs["total"], 0, "a kind filter keeps that kind only: {only_prs}");
        let logged = dispatch(&mut app, Operation::SearchLog, json!({"q": "quokka", "results": 1, "clicked_rank": 1}));
        assert_eq!(logged.unwrap().unwrap()["logged"], true);
    }

    /// The map's first read has desks and spots; a drop pins the desk and the feed carries it after the seq.
    #[test]
    fn room_map_pins_a_dropped_roommate_and_feeds_it() {
        let mut app = scratch("room-map");
        app.write(Source::Ui, |tx, ctx| {
            for (sid, name) in [("s-map-1", "kai"), ("s-map-2", "shiro")] {
                ops::session::start(tx, ctx, sid, Some("/tmp"), "startup", None)?;
                ops::claim::name_session(tx, ctx, Some(sid), name)?;
            }
            Ok(())
        })
        .unwrap();
        let call = |app: &mut App, op: Operation, args: Value| dispatch(app, op, args).unwrap().unwrap();
        let snap = call(&mut app, Operation::RoomSnapshot, json!({}));
        assert_eq!(snap["spots"].as_array().unwrap().len(), 6);
        let kai = snap["members"].as_array().unwrap().iter().find(|m| m["handle"] == "kai").unwrap().clone();
        assert_eq!(kai["desk"]["pinned"], false, "seated by loom: {kai}");
        assert_eq!(kai["near"], json!(["shiro"]));
        let seq = snap["seq"].as_i64().unwrap();
        let pinned = call(&mut app, Operation::RoomDeskPin, json!({"session": "kai", "x": 13.2, "z": 6.6}));
        assert_eq!(pinned["desk"], json!({"x": 13.2, "z": 6.6, "pinned": true}));
        let feed = call(&mut app, Operation::RoomEvents, json!({"since_seq": seq}));
        let ev = &feed["events"][0];
        assert_eq!((ev["kind"].as_str(), ev["who"].as_str()), (Some("room.desk_pinned"), Some("kai")));
        assert!(feed["next_seq"].as_i64().unwrap() > seq);
        assert_eq!(feed["presence"].as_array().unwrap().len(), 2);
        call(&mut app, Operation::RoomDeskHold, json!({"secs": 30}));
        let back = call(&mut app, Operation::RoomDeskUnpin, json!({"session": "kai"}));
        assert_eq!(back["pinned"], false);
    }

    /// The owner posts in an item's channel, reads the message with its receipts, and marks the channel
    /// read; a post to everyone shows in All; every post names its audience.
    #[test]
    fn room_post_reaches_the_stream() {
        let mut app = scratch("room");
        let item = app
            .write(Source::Ui, |tx, ctx| {
                let input = loom::domain::input::WorkCreate {
                    title: "Release notes".into(),
                    kind: Some(loom::domain::model::WorkType::Docs),
                    ..Default::default()
                };
                ops::work::create(tx, ctx, &input)
            })
            .unwrap()
            .work
            .id;
        let call = |app: &mut App, op: Operation, args: Value| dispatch(app, op, args).unwrap().unwrap();
        let sent = call(&mut app, Operation::RoomPost, json!({"to": "all", "text": "standup at ten", "work": item}));
        let id = sent["id"].as_str().expect("a sent message has an id").to_string();
        let shown = call(&mut app, Operation::RoomMessage, json!({"id": id}));
        assert!(shown.to_string().contains("standup at ten"));
        let page = call(&mut app, Operation::RoomStream, json!({"channel": item}));
        assert!(page.to_string().contains("standup at ten"), "{page}");
        call(&mut app, Operation::RoomRead, json!({"channel": item}));
        call(&mut app, Operation::RoomPost, json!({"to": "all", "text": "release at noon"}));
        let all = call(&mut app, Operation::RoomStream, json!({"channel": "all"}));
        assert!(all.to_string().contains("release at noon"), "the owner's post to everyone is in All: {all}");
        let unaddressed = dispatch(&mut app, Operation::RoomPost, json!({"text": "x"})).unwrap();
        assert!(unaddressed.is_err(), "a post names who it is for");
        let refused = dispatch(&mut app, Operation::RoomPost, json!({"to": "all", "text": "x", "kind": "handoff"})).unwrap();
        assert!(refused.unwrap_err().message.contains("handoff names its item"));
    }

    /// A rejected gate turned to Approve from the desktop records the approval the owner confirmed, naming the PR
    /// head he saw; one confirmed against an answer that changed meanwhile records nothing.
    #[test]
    fn a_gate_turned_to_approve_records_what_the_owner_confirmed() {
        use loom::domain::model::*;
        let mut app = scratch("supersede");
        let url = "https://github.com/acme/acme-app/pull/77";
        let pr = |head: &str, work: &str, now| Pr {
            also_work: vec![],
            url: url.into(),
            repo: "acme/acme-app".into(),
            number: 77,
            author_id: None,
            branch: Some("item-1-invoices".into()),
            base: Some("main".into()),
            work_id: Some(work.into()),
            title: Some("Invoices".into()),
            state: PrState::Open,
            review: PrReview::None,
            awaiting: PrAwaiting::None,
            review_rounds: 0,
            ci: CiState::Success,
            checks: json!([]),
            head_sha: Some(head.into()),
            merge_sha: None,
            opened_at: None,
            merged_at: None,
            synced_at: now,
            detail: PrDetail::default(),
        };
        let gate = app
            .write(Source::Ui, |tx, ctx| {
                let input = loom::domain::input::WorkCreate {
                    title: "Invoices".into(),
                    kind: Some(WorkType::Feature),
                    ..Default::default()
                };
                let work = ops::work::create(tx, ctx, &input)?.work.id;
                tx.upsert_pr(&pr("abcdef1234567", &work, ctx.now))?;
                let ask = loom::domain::input::DecisionAsk {
                    kind: DecisionKind::Approval,
                    what: "Release the invoices PR".into(),
                    ask: "Release it?".into(),
                    unblocks: format!("releasing the PR ({url})"),
                    options: vec!["Approve".into(), "Reject".into()],
                    gate_for: Some(GateFor::Release),
                    work_id: Some(work.clone()),
                };
                let d = decide::ask(tx, ctx, &ask)?;
                decide::answer(tx, ctx, &d.id, "Reject")?;
                Ok((d.id, work))
            })
            .unwrap();
        let (id, _work) = gate;
        // An approval confirmed against an answer that changed meanwhile (another window) records nothing.
        let seen = app.read(|r, _| need_decision(r, &id)).unwrap();
        let (words, head) = app.read(|r, _| proven::gate_prompt(r, &seen)).unwrap();
        let proof = proven::Proven::by(words, head, &|_| Ok(())).unwrap();
        app.write(Source::Ui, |tx, ctx| decide::supersede(tx, ctx, &id, "Reject", "still failing", &decide::How::default())).unwrap();
        let stale = app.write(Source::Ui, |tx, ctx| proven::supersede(tx, ctx, &seen, "Approve", "the fix landed", &proof));
        assert!(stale.unwrap_err().message.contains("changed while the owner confirmed"));
        let args = json!({"id": id, "answer": "Approve", "reason": "the fix landed"});
        dispatch(&mut app, Operation::DecisionSupersede, args).unwrap().unwrap();
        let d = app.read(|r, _| need_decision(r, &id)).unwrap();
        assert_eq!(d.answer_from.and_then(|f| f.head).as_deref(), Some("abcdef1234567"), "the approval names its head");
    }

    /// A teammate the hub lists is written to only when this laptop's team has them: never a local session or
    /// mailbox that happens to share the name.
    #[test]
    fn a_teammate_post_needs_the_teammate_on_this_laptops_team() {
        let mut app = scratch("teammate-post");
        let refused = dispatch(&mut app, Operation::RoomPost, json!({"to": "teammate-a", "teammate": true, "text": "hi"}))
            .unwrap()
            .unwrap_err();
        assert!(refused.message.contains("not on this laptop's team"), "{}", refused.message);
        let stream = dispatch(&mut app, Operation::RoomStream, json!({})).unwrap().unwrap();
        assert!(!stream.to_string().contains("\"hi\""), "nothing was sent to a local mailbox: {stream}");

        let mut app = scratch_with("teammate-post-member", "[[team.members]]\nid = \"teammate-a\"\n");
        let sent = dispatch(&mut app, Operation::RoomPost, json!({"to": "teammate-a", "teammate": true, "text": "hi"}))
            .unwrap()
            .unwrap();
        assert_eq!(sent["to"], "teammate-a", "{sent}");
        assert!(sent["recipients"].as_array().is_some_and(Vec::is_empty), "no local session took it: {sent}");

        // A teammate whose name the room also reads as everyone is still that teammate, never a broadcast.
        let mut app = scratch_with("teammate-post-all", "[[team.members]]\nid = \"all\"\n");
        let sent = dispatch(&mut app, Operation::RoomPost, json!({"to": "all", "teammate": true, "text": "hi"}))
            .unwrap()
            .unwrap();
        let queued = app.read(|r, ctx| ops::team::queued_for(r, sent["id"].as_str().unwrap(), ctx.now.minus(Duration::from_secs(60)))).unwrap();
        assert!(queued.is_some(), "it went as a team envelope: {sent}");
    }

    /// Sending a secret needs a teammate on a linked hub; the refusal never repeats the value.
    #[test]
    fn a_secret_never_comes_back_in_a_refusal() {
        let mut app = scratch("secret");
        let error = dispatch(
            &mut app,
            Operation::SecretSend,
            json!({"to": "nobody", "label": "example", "value": "example-secret-value"}),
        )
        .unwrap()
        .unwrap_err();
        assert!(!error.message.contains("example-secret-value"), "{}", error.message);
    }

    /// Team insights come from the hub only; an unlinked laptop is told to link.
    #[test]
    fn team_insights_need_a_linked_hub() {
        let mut app = scratch("insights");
        let error = dispatch(&mut app, Operation::InsightsTeam, json!({})).unwrap().unwrap_err();
        assert!(error.message.contains("loom link join"), "{}", error.message);
    }

    /// Owner-only settings change through the app; a test database never asks for Touch ID.
    #[test]
    fn capacity_is_set_by_the_owner() {
        let mut app = scratch("capacity");
        let view = dispatch(&mut app, Operation::CapacitySet, json!({"builders": 2, "why": "test"})).unwrap().unwrap();
        assert_eq!(view["builders"], 2);
        let error = dispatch(&mut app, Operation::CapacitySet, json!({})).unwrap().unwrap_err();
        assert!(error.message.contains("nothing to change"));
    }

    /// The strip gives disk free against the floor, each account's week and the heavy slots, and says why a heavy
    /// run would wait.
    #[test]
    fn the_health_strip_holds_each_reading_to_its_limit() {
        use loom::domain::health::Facts;
        use loom::domain::model::UsageSample;
        let mut app = scratch("health");
        let now = app.clock.now();
        let sample = |account: &str, pct| UsageSample {
            ts: now,
            window: "seven_day".into(),
            pct,
            resets_at: None,
            account: account.into(),
        };
        app.write(Source::Ui, |tx, _| {
            tx.insert_usage(&sample(".claude-work", 100.0))?;
            tx.insert_usage(&sample(".claude", 40.0))
        })
        .unwrap();
        let gib = 1u64 << 30;
        let facts = Facts {
            free_memory_pct: Some(40.0),
            swap_used_bytes: Some(gib),
            disk_free_bytes: Some(3 * gib),
            disk_path: Some("/Users/x".into()),
            load_1m: Some(4.0),
            cpus: Some(10),
            memory_total_bytes: Some(32 * gib),
        };
        let h = app.read(|r, ctx| ops::machine_health::view(r, ctx, &facts, Some(200 * gib), 2, &[])).unwrap();
        assert_eq!((h.disk.free_bytes, h.disk.floor_bytes), (Some(3 * gib), 10 * gib));
        assert!(!h.ok && h.why.contains("disk"), "under the floor a heavy run waits: {}", h.why);
        let alt = h.accounts.iter().find(|a| a.account == ".claude-work").unwrap();
        assert!(alt.stopped && alt.pct == 100.0, "{alt:?}");
        assert_eq!((h.heavy.held, h.idle), (0, 2));
        assert!(h.heavy.slots >= 1);

        // The strip asks the gate heavy runs use: beside a run that was never measured, nothing starts, though every
        // reading is inside its limit.
        let roomy = Facts { disk_free_bytes: Some(80 * gib), ..facts.clone() };
        let unmeasured = loom::domain::admission::Running {
            cost: loom::domain::build_cost::BuildCost::unknown("app"),
            memory_used: 0,
        };
        let h = app.read(|r, ctx| ops::machine_health::view(r, ctx, &roomy, None, 0, &[unmeasured.clone()])).unwrap();
        assert!(!h.ok, "{}", h.why);
        assert!(h.checks.iter().any(|c| c.name == "unmeasured" && !c.ok), "{:?}", h.checks);
        let h = app.read(|r, ctx| ops::machine_health::view(r, ctx, &roomy, None, 0, &[])).unwrap();
        assert!(h.ok, "alone, the same machine admits it: {}", h.why);
    }

    /// Freeing disk and stopping processes from the app name what they act on; an empty list does nothing.
    #[test]
    fn clean_and_idle_stop_need_something_named() {
        let mut app = scratch("health-acts");
        let error = dispatch(&mut app, Operation::CleanApply, json!({"only": []})).unwrap().unwrap_err();
        assert!(error.message.contains("nothing to remove"), "{}", error.message);
        let error = dispatch(&mut app, Operation::IdleStop, json!({"pids": []})).unwrap().unwrap_err();
        assert!(error.message.contains("no process"), "{}", error.message);
    }

    /// The desktop Settings page's "Follow the machine" sends `clear_builders`; the ceiling goes.
    #[test]
    fn the_builder_ceiling_is_dropped_from_the_desktop() {
        let mut app = scratch("capacity-clear");
        dispatch(&mut app, Operation::CapacitySet, json!({"builders": 2, "why": "test"})).unwrap().unwrap();
        let clear = json!({"clear_builders": true, "why": "follow the machine"});
        let view = dispatch(&mut app, Operation::CapacitySet, clear).unwrap().unwrap();
        assert!(view["builders"].is_null(), "{view}");
        let both = json!({"builders": 3, "clear_builders": true});
        let both = dispatch(&mut app, Operation::CapacitySet, both).unwrap().unwrap_err();
        assert!(both.message.contains("not both"), "{}", both.message);
    }

    /// The docs page shows only allowed files, and reads text kinds as text.
    #[test]
    fn docs_view_reads_allowed_markdown() {
        let docs = scratch_dir("docs-root");
        let _ = std::fs::remove_dir_all(&docs);
        std::fs::create_dir_all(&docs).unwrap();
        let docs = std::fs::canonicalize(&docs).unwrap();
        let file = docs.join("notes.md");
        std::fs::write(&file, "# Example\n\nbody").unwrap();
        let config = format!("[doc]\nroots = [{:?}]\n", docs.display().to_string());
        let mut app = scratch_with("docs", &config);
        let view = dispatch(&mut app, Operation::DocView, json!({"path": file})).unwrap().unwrap();
        assert_eq!((view["kind"].as_str(), view["name"].as_str()), (Some("markdown"), Some("notes.md")));
        assert!(view["text"].as_str().unwrap().contains("# Example"));
        let recent = dispatch(&mut app, Operation::DocsRecent, json!({})).unwrap().unwrap();
        assert!(recent["roots"].to_string().contains("docs-root"), "{recent}");
        let outside = scratch_dir("docs").join("loom.db");
        let error = dispatch(&mut app, Operation::DocView, json!({"path": outside})).unwrap().unwrap_err();
        assert!(!error.message.is_empty(), "a file outside the allowed folders is refused");
        let _ = std::fs::remove_dir_all(docs);
    }

    fn new_item(app: &mut App, title: &str) -> String {
        let input = loom::domain::input::WorkCreate {
            title: title.into(),
            kind: Some(loom::domain::model::WorkType::Feature),
            ..Default::default()
        };
        app.write(Source::Ui, |tx, ctx| ops::work::create(tx, ctx, &input)).unwrap().work.id
    }

    fn open_pr(url: &str, number: i64, work: Option<&str>, now: loom::clock::Ts) -> Pr {
        use loom::domain::model::*;
        Pr {
            also_work: vec![],
            url: url.into(),
            repo: "acme/acme-app".into(),
            number,
            author_id: Some("teammate".into()),
            branch: Some(format!("item-{number}")),
            base: Some("main".into()),
            work_id: work.map(str::to_string),
            title: Some("Invoices".into()),
            state: PrState::Open,
            review: PrReview::None,
            awaiting: PrAwaiting::None,
            review_rounds: 0,
            ci: CiState::Success,
            checks: json!([]),
            head_sha: Some("abcdef1234567".into()),
            merge_sha: None,
            opened_at: None,
            merged_at: None,
            synced_at: now,
            detail: PrDetail::default(),
        }
    }

    fn call(app: &mut App, op: Operation, args: Value) -> Value {
        dispatch(app, op, args).unwrap().unwrap_or_else(|e| panic!("{}: {}", op.name(), e.message))
    }

    /// The owner says he is away for a while, and back: Today's `presence` says each, with until when.
    #[test]
    fn the_owner_goes_away_and_comes_back() {
        let mut app = scratch("presence");
        let presence = |app: &mut App| crate::views::today(app, Default::default(), false).unwrap()["presence"].clone();
        call(&mut app, Operation::PresenceSet, json!({"away_for": "12h"}));
        let away = presence(&mut app);
        assert_eq!(away["away"], true, "{away}");
        assert!(away["away_until"].is_string(), "{away}");
        call(&mut app, Operation::PresenceSet, json!({}));
        assert_eq!(presence(&mut app), json!({"away": false, "away_until": null}));
    }

    /// A comment asked to post on GitHub waits for the item's PR; with nothing to post to it is refused and adds
    /// nothing. `agent.get` names the target the app offers.
    #[test]
    fn a_mirrored_comment_goes_to_the_items_pr() {
        let mut app = scratch("mirror");
        let id = new_item(&mut app, "Invoices");
        let args = json!({"id": id, "body_md": "QA passed", "mirror": true});
        let refused = dispatch(&mut app, Operation::WorkComment, args.clone()).unwrap().unwrap_err();
        assert!(refused.message.contains("no linked issue or PR"), "{}", refused.message);
        let url = "https://github.com/acme/acme-app/pull/77";
        app.write(Source::Ui, |tx, ctx| tx.upsert_pr(&open_pr(url, 77, Some(&id), ctx.now))).unwrap();
        let work = app.read(|r, _| ops::need_work(r, &id)).unwrap();
        let target = app.read(|r, _| ops::comment::mirror_target(r, &work)).unwrap();
        assert_eq!(target.as_deref(), Some(url));
        // The item panel reads the same target from `agent.get`, which the app's own runtime answers.
        let dir = scratch_dir("mirror");
        std::fs::write(dir.join("loom.toml"), "").unwrap();
        let text = |path: std::path::PathBuf| Some(path.display().to_string());
        let paths = crate::runtime::Paths::launch(text(dir.join("loom.toml")), text(dir.join("loom.db"))).unwrap();
        let detail = crate::runtime::Runtime::open(paths).unwrap().dispatch("agent.get", &json!({"id": id}).to_string()).unwrap();
        assert_eq!(detail["mirror_to"], url, "{detail}");
        call(&mut app, Operation::WorkComment, args);
        let view = call(&mut app, Operation::WorkGet, json!({"id": id}));
        let comments = view["comments"].as_array().unwrap();
        assert_eq!(comments.len(), 1, "the refused one added nothing: {view}");
        assert_eq!((&comments[0]["mirror"]["target"], &comments[0]["mirror"]["state"]), (&json!(url), &json!("pending")));
    }

    /// The owner links one PR that names an item and dismisses another: neither is proposed any more, and only the
    /// linked one is the item's.
    #[test]
    fn a_proposed_pr_is_linked_or_dismissed() {
        let mut app = scratch("proposed");
        let id = new_item(&mut app, "Invoices");
        let (kept, dropped) = ("https://github.com/acme/acme-app/pull/7", "https://github.com/acme/acme-app/pull/8");
        app.write(Source::Ui, |tx, ctx| {
            for (number, url) in [(7, kept), (8, dropped)] {
                tx.upsert_pr(&open_pr(url, number, None, ctx.now))?;
                let data = json!({"repo": "acme/acme-app", "number": number, "author": "teammate"});
                let event = ctx.event(loom::domain::event::ty::PR_LINK_PROPOSED).work(Some(&id)).subject(url).data(data);
                ops::emit(tx, ctx, event)?;
            }
            Ok(())
        })
        .unwrap();
        let proposed = |app: &mut App| {
            let view = call(app, Operation::WorkGet, json!({"id": id}));
            view["proposed_prs"].as_array().into_iter().flatten().map(|p| p["url"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(proposed(&mut app), [kept, dropped]);
        call(&mut app, Operation::WorkPrLink, json!({"id": id, "pr": kept}));
        call(&mut app, Operation::WorkPrDismiss, json!({"id": id, "pr": dropped}));
        assert!(proposed(&mut app).is_empty());
        let prs: Vec<String> = app
            .read(|r, _| ops::work::show(r, &id))
            .unwrap()
            .prs
            .into_iter()
            .map(|p| p.url)
            .collect();
        assert_eq!(prs, [kept], "only the linked one delivers it");
    }

    /// The owner renames a session and frees its claim and its area. Coordination lists both with who holds them,
    /// so one a stopped session left can be freed too.
    #[test]
    fn the_owner_renames_a_session_and_frees_what_it_holds() {
        use loom::domain::model::{ClaimHow, ClaimKind};
        let mut app = scratch_with("holds", "[gh]\nowner = \"acme\"\n[gh.repos]\napp = \"acme-app\"\n");
        let sid = "6f1c2d3e-0000-4000-8000-000000000001";
        let pr = "https://github.com/acme/acme-app/pull/7";
        app.write(Source::Cli, |tx, ctx| {
            let ctx = Ctx { session_id: Some(sid.into()), ..ctx.clone() };
            ops::session::start(tx, &ctx, sid, Some("/tmp"), "startup", None)?;
            ops::claim::claim(tx, &ctx, ClaimKind::Pr, pr, ClaimHow::Explicit, Some(sid))?;
            ops::area::claim(tx, &ctx, "app", Some("src/billing/**"), Some(sid))?;
            Ok(())
        })
        .unwrap();
        call(&mut app, Operation::SessionName, json!({"id": sid, "name": "Builder"}));
        let coord = call(&mut app, Operation::CoordGet, json!({}));
        assert_eq!((&coord["claims"][0]["target"], &coord["claims"][0]["session_name"]), (&json!(pr), &json!("Builder")));
        assert_eq!(coord["areas"][0]["glob"], "src/billing/**", "{coord}");
        let held = call(&mut app, Operation::SessionGet, json!({"id": sid}));
        assert_eq!((held["claims"].as_array().unwrap().len(), held["areas"].as_array().unwrap().len()), (1, 1));
        let freed = call(&mut app, Operation::ClaimRelease, json!({"kind": "pr", "target": pr}));
        assert_eq!(freed["released"], true);
        let freed = call(&mut app, Operation::AreaRelease, json!({"repo": "app", "glob": "src/billing/**"}));
        assert_eq!(freed["released"], true);
        let coord = call(&mut app, Operation::CoordGet, json!({}));
        assert_eq!((&coord["claims"], &coord["areas"]), (&json!([]), &json!([])));
        let session = call(&mut app, Operation::SessionGet, json!({"id": sid}));
        assert_eq!(session["session"]["name"], "Builder");
    }

    /// The owner plans one GitHub issue as an item and parks another: neither waits to be triaged any more.
    #[test]
    fn the_owner_plans_one_issue_and_parks_another() {
        use loom::domain::model::{GhIssue, IssueState};
        let mut app = scratch_with("issues", "[gh]\nowner = \"acme\"\n[gh.repos]\napp = \"acme-app\"\n");
        app.write(Source::Ui, |tx, ctx| {
            for (number, title) in [(12, "Footer overlaps"), (13, "Old idea")] {
                tx.upsert_issue(&GhIssue {
                    reference: format!("acme/acme-app#{number}"),
                    url: format!("https://github.com/acme/acme-app/issues/{number}"),
                    repo: "acme/acme-app".into(),
                    number,
                    title: title.into(),
                    state: IssueState::Open,
                    author: Some("someone".into()),
                    assignees: vec![],
                    labels: vec![],
                    work_id: None,
                    updated_at: ctx.now,
                    synced_at: ctx.now,
                })?;
            }
            Ok(())
        })
        .unwrap();
        let untriaged = |app: &mut App| call(app, Operation::PlannedGet, json!({}))["issues"].as_array().unwrap().len();
        assert_eq!(untriaged(&mut app), 2);
        let created = call(&mut app, Operation::PlannedIssue, json!({"issue": "acme/acme-app#12", "horizon": "later"}));
        assert_eq!(created["work"]["horizon"], "later", "{created}");
        let parked = call(&mut app, Operation::PlannedPark, json!({"refs": ["acme/acme-app#13"]}));
        assert_eq!(parked["parked"], json!(["acme/acme-app#13"]));
        assert_eq!(untriaged(&mut app), 0);
    }

    /// The owner marks the plan's changes seen: the cursor moves to what he saw and never back.
    #[test]
    fn the_owner_marks_plan_changes_seen() {
        let mut app = scratch("seen");
        new_item(&mut app, "Billing");
        let seq = call(&mut app, Operation::RoadmapGet, json!({}))["seq"].as_i64().unwrap();
        assert!(seq > 0);
        assert_eq!(call(&mut app, Operation::RoadmapSeen, json!({"seq": seq}))["seen_seq"], seq);
        assert_eq!(call(&mut app, Operation::RoadmapSeen, json!({"seq": 0}))["seen_seq"], seq, "never back");
        assert_eq!(call(&mut app, Operation::RoadmapGet, json!({}))["seen_seq"], seq);
    }

    /// Decision rows, listed or on their item's page, carry loom's words for who answered each.
    #[test]
    fn decisions_say_who_answered_them() {
        use loom::domain::model::DecisionKind;
        let mut app = scratch("answered-words");
        let id = new_item(&mut app, "Expiry reminders");
        let ask = loom::domain::input::DecisionAsk {
            kind: DecisionKind::Decision,
            what: "Remind a week ahead?".into(),
            ask: "Send the reminder a week ahead?".into(),
            unblocks: "The reminder".into(),
            options: vec!["Yes".into(), "No".into()],
            gate_for: None,
            work_id: Some(id.clone()),
        };
        let d = app.write(Source::Cli, |tx, ctx| decide::ask(tx, ctx, &ask)).unwrap().id;
        app.write(Source::Ui, |tx, ctx| decide::answer(tx, ctx, &d, "Yes")).unwrap();
        let listed = call(&mut app, Operation::DecisionList, json!({"state": "answered"}));
        assert_eq!(listed[0]["answered_words"], "You said “Yes”", "{listed}");
        let page = call(&mut app, Operation::WorkGet, json!({"id": id}));
        assert_eq!(page["decisions"][0]["answered_words"], "You said “Yes”", "{}", page["decisions"]);
        assert_eq!(page["decisions"][0]["id"], d.as_str(), "the record itself is kept");
    }

    /// An item with no approved plan reads no live plan and has no report; answered history comes latest first, as
    /// many as asked.
    #[test]
    fn plan_and_history_reads_answer_what_is_asked() {
        use loom::domain::model::DecisionKind;
        let mut app = scratch("plan-history");
        let id = new_item(&mut app, "Expiry reminders");
        assert_eq!(call(&mut app, Operation::WorkPlanLive, json!({"id": id})), Value::Null);
        let none = dispatch(&mut app, Operation::WorkPlanReport, json!({"id": id})).unwrap().unwrap_err();
        assert!(none.message.contains("approved plan"), "{}", none.message);
        let asked = app
            .write(Source::Cli, |tx, ctx| {
                let mut ids = Vec::new();
                for what in ["First", "Second", "Third"] {
                    let ask = loom::domain::input::DecisionAsk {
                        kind: DecisionKind::Decision,
                        what: format!("{what} question about the export"),
                        ask: "Keep hidden columns out?".into(),
                        unblocks: "The export".into(),
                        options: vec!["Yes".into(), "No".into()],
                        gate_for: None,
                        work_id: None,
                    };
                    ids.push(decide::ask(tx, ctx, &ask)?.id);
                }
                Ok(ids)
            })
            .unwrap();
        for id in &asked[..2] {
            call(&mut app, Operation::DecisionDrop, json!({"id": id}));
        }
        let all = call(&mut app, Operation::DecisionList, json!({"state": "dropped"}));
        assert_eq!(all.as_array().unwrap().len(), 2);
        let latest = call(&mut app, Operation::DecisionList, json!({"state": "dropped", "limit": 1}));
        assert_eq!(latest.as_array().unwrap().len(), 1, "{latest}");
    }

    /// A task asked with a script to run (`decide ask --run`), from `cwd`.
    fn run_ask(app: &mut App, script: &std::path::Path, cwd: &std::path::Path) -> String {
        let run = ops::needs_you::script(&script.display().to_string(), Some(&cwd.display().to_string())).unwrap();
        let ask = loom::domain::input::DecisionAsk {
            kind: DecisionKind::Task,
            what: "Switch the docs host".into(),
            ask: "Switch the docs host with the script below".into(),
            unblocks: "the docs site can leave the old host".into(),
            options: vec![],
            gate_for: None,
            work_id: None,
        };
        app.write(Source::Cli, |tx, ctx| decide::ask_with(tx, ctx, &ask, json!({"run": run}))).unwrap().id
    }

    /// The Run button of `id` as Needs you shows it.
    fn run_button(app: &mut App, id: &str) -> Option<Value> {
        let list = call(app, Operation::NeedsYouGet, json!({}));
        let rows = list["rows"].as_array().cloned().unwrap_or_default();
        let row = rows.into_iter().find(|r| r["id"] == id)?;
        row["actions"].as_array()?.iter().find(|a| a["op"] == ops::needs_you::RUN_OP).cloned()
    }

    /// Run pipes exactly the bytes the owner was shown: a script swapped after the row was read never runs; the
    /// confirmed one runs once, in its folder, and its end answers the ask.
    #[cfg(unix)]
    #[test]
    fn run_runs_only_the_bytes_shown_and_answers_once() {
        let mut app = scratch("needs-run");
        let dir = scratch_dir("needs-run");
        let script = dir.join("switch.sh");
        let original = "touch ran-marker\necho switched\n";
        std::fs::write(&script, original).unwrap();
        let id = run_ask(&mut app, &script, &dir);
        let sha = run_button(&mut app, &id).expect("a Run button")["args"]["sha256"].as_str().unwrap().to_string();

        std::fs::write(&script, "touch swapped-marker\n").unwrap();
        let swapped = dispatch(&mut app, Operation::NeedsYouRun, json!({"id": id, "sha256": sha})).unwrap();
        assert!(swapped.unwrap_err().message.contains("changed"), "a swapped script is refused");
        assert!(!dir.join("swapped-marker").exists(), "the swapped bytes never ran");

        std::fs::write(&script, original).unwrap();
        call(&mut app, Operation::NeedsYouRun, json!({"id": id, "sha256": sha}));
        let twice = dispatch(&mut app, Operation::NeedsYouRun, json!({"id": id, "sha256": sha})).unwrap();
        assert!(twice.is_err(), "a script runs once");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !scripts_running().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let list = call(&mut app, Operation::NeedsYouGet, json!({}));
        let d = app.read(|r, _| need_decision(r, &id)).unwrap();
        assert_eq!((d.state, d.answer.as_deref()), (DecisionState::Answered, Some("Ran")), "{list}");
        assert!(dir.join("ran-marker").exists(), "it ran in the folder it was asked from");
        assert_eq!(list["ran"][0]["id"], id, "{list}");
        assert!(run_button(&mut app, &id).is_none(), "Run never comes back");
    }

    /// Two gates approved with one confirmation: the words list both, each answer keeps those words, and a moved
    /// head stops the whole batch.
    #[test]
    fn a_batch_approves_all_or_none() {
        let mut app = scratch("needs-batch");
        let gates: Vec<String> = app
            .write(Source::Ui, |tx, ctx| {
                let mut ids = Vec::new();
                for (service, version) in [("invoices", "v1.4.0"), ("billing", "v2.0.1")] {
                    let ask = loom::domain::input::DecisionAsk {
                        kind: DecisionKind::Approval,
                        what: format!("Release {service} {version} to prod"),
                        ask: format!("May I release {service} {version}?"),
                        unblocks: format!("customers get the {service} fixes"),
                        options: vec!["Approve".into(), "Reject".into()],
                        gate_for: Some(loom::domain::model::GateFor::Prod),
                        work_id: None,
                    };
                    ids.push(decide::ask(tx, ctx, &ask)?.id);
                }
                Ok(ids)
            })
            .unwrap();
        let item = |id: &str| json!({"id": id});
        let mut moved_item = item(&gates[1]);
        moved_item["head"] = "0ther".into();
        let moved = json!({"kind": "approve", "items": [item(&gates[0]), moved_item]});
        assert!(dispatch(&mut app, Operation::NeedsYouBatch, moved).unwrap().is_err(), "a moved head stops it");
        let open = |app: &mut App| {
            gates
                .iter()
                .filter(|id| app.read(|r, _| need_decision(r, id)).unwrap().state == DecisionState::Open)
                .count()
        };
        assert_eq!(open(&mut app), 2, "none was approved");

        let both = json!({"kind": "approve", "items": [item(&gates[0]), item(&gates[1])]});
        call(&mut app, Operation::NeedsYouBatch, both);
        assert_eq!(open(&mut app), 0, "both approved");
        let q = EventQuery { kinds: vec![ops::needs_you::BATCH_EVENT.into()], ..Default::default() };
        let batch = app.read(|r, _| r.events(&q)).unwrap();
        let words = batch[0].data["words"].as_str().unwrap().to_string();
        assert!(gates.iter().all(|id| words.contains(&format!("- {id} "))), "every id on its own line: {words}");
        for id in &gates {
            let d = app.read(|r, _| need_decision(r, id)).unwrap();
            let context = d.answer_from.and_then(|f| f.context).unwrap_or_default();
            assert!(context.contains(&words), "the answer keeps the words confirmed: {context}");
        }
    }

    /// An answer carries the ask as the owner saw it; loom refuses it once the ask reads differently.
    #[test]
    fn an_answer_to_a_reworded_ask_is_refused() {
        let mut app = scratch("needs-seen");
        let ask = loom::domain::input::DecisionAsk {
            kind: DecisionKind::Decision,
            what: "Name the export".into(),
            ask: "Short or long name?".into(),
            unblocks: "the export ships".into(),
            options: vec!["Short".into(), "Long".into()],
            gate_for: None,
            work_id: None,
        };
        let id = app.write(Source::Ui, |tx, ctx| Ok(decide::ask(tx, ctx, &ask)?.id)).unwrap();
        let card = app.read(|r, ctx| loom::domain::ops::cockpit::card_for(r, ctx, &id)).unwrap();
        let shown = || AskSeen {
            what: "Name the export".into(),
            ask: "Short or long name?".into(),
            options: vec!["Short".into(), "Long".into()],
            does: card.descriptions.clone(),
            situation: card.situation.clone(),
            why: card.why_given.then(|| card.why.clone()),
        };
        let answer = |seen: AskSeen| DecisionAnswerArgs { id: id.clone(), answer: "Short".into(), seen: Some(seen) };
        let reworded = [
            AskSeen { ask: "Short name?".into(), ..shown() },
            AskSeen { does: vec!["Ships it short".into(), String::new()], ..shown() },
            AskSeen { situation: Some("The export is late".into()), ..shown() },
            AskSeen { why: Some("nothing waits".into()), ..shown() },
        ];
        for seen in reworded {
            let refused = crate::runtime::answer(&mut app, answer(seen));
            assert!(refused.unwrap_err().message.contains("changed"), "anything he read, reworded, refuses the answer");
        }
        crate::runtime::answer(&mut app, answer(shown())).unwrap();
        let d = app.read(|r, _| need_decision(r, &id)).unwrap();
        assert_eq!(d.answer.as_deref(), Some("Short"));
    }

    /// Apply sets the asked value through the settings path, then answers the ask.
    #[test]
    fn apply_sets_the_value_shown_and_answers() {
        let mut app = scratch("needs-apply");
        let ask = loom::domain::input::DecisionAsk {
            kind: DecisionKind::Task,
            what: "Allow two builders on this laptop".into(),
            ask: "Apply the builder limit".into(),
            unblocks: "builders stop starving the laptop".into(),
            options: vec![],
            gate_for: None,
            work_id: None,
        };
        let apply = json!({"apply": {"key": "capacity.laptop_builders", "value": "2"}});
        let id = app.write(Source::Cli, |tx, ctx| decide::ask_with(tx, ctx, &ask, apply.clone())).unwrap().id;
        let list = call(&mut app, Operation::NeedsYouGet, json!({}));
        let row = list["rows"].as_array().unwrap().iter().find(|r| r["id"] == id).cloned().unwrap();
        assert_eq!(row["actions"][0]["label"], "Apply capacity.laptop_builders = 2", "{row}");
        assert_eq!(row["apply"]["current"], "0", "{row}");
        call(&mut app, Operation::NeedsYouApply, json!({"id": id}));
        let value = app.read(|r, ctx| ops::settings::get(r, ctx.cfg, "capacity.laptop_builders")).unwrap();
        assert_eq!(value, "2");
        let d = app.read(|r, _| need_decision(r, &id)).unwrap();
        assert_eq!(d.answer.as_deref(), Some("Applied"));
        let again = dispatch(&mut app, Operation::NeedsYouApply, json!({"id": id})).unwrap();
        assert!(again.is_err(), "an answered ask applies nothing again");
    }
}
