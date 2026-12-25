//! The town's operations: the core keeps one `Town` and answers each read from it on the core's one thread, so a
//! page has at most one pull in flight and the ops it missed come merged in one answer.

use std::time::{Duration, Instant};

use loom::cli::app::App;
use loom::contract::{
    DecisionAnswerArgs, DeskHoldArgs, Operation, TownAnswerArgs, TownLawArgs, TownLawMakeArgs, TownLetterArgs,
    TownNextArgs, TownPinArgs, TownResidentArgs, TownRouteArgs, TownSayArgs,
};
use loom::domain::health::Facts;
use loom::domain::model::Source;
use loom::domain::ops::{self, law};
use loom::domain::town::{self, Town, letters, plaque};
use loom::error::Result;
use serde_json::{Value, json};

use crate::runtime::{arguments, empty, require_owner, value};

/// Host facts (a `df` and the memory reads) are taken at most this often.
const FACTS_EVERY: Duration = Duration::from_secs(10);

/// The town and the host facts it last read.
#[derive(Default)]
pub(crate) struct Place {
    town: Option<Town>,
    facts: Option<(Instant, Facts)>,
}

pub(crate) fn handles(operation: Operation) -> bool {
    operation.name().starts_with("town.")
}

impl Place {
    fn facts(&mut self, app: &App) -> Option<Facts> {
        let fresh = self.facts.as_ref().is_some_and(|(at, _)| at.elapsed() < FACTS_EVERY);
        if !fresh {
            let f = loom::host::facts(&loom::server::machine::work_dir(&app.cfg));
            self.facts = Some((Instant::now(), f));
        }
        self.facts.as_ref().map(|(_, f)| f.clone())
    }

    fn town(&mut self, app: &mut App) -> Result<&mut Town> {
        if self.town.is_none() {
            let now = app.clock.now();
            self.town = Some(app.read(|r, _| Town::new(r, now))?);
        }
        Ok(self.town.as_mut().expect("the town was just opened"))
    }

    pub(crate) fn dispatch(&mut self, app: &mut App, operation: Operation, args: Value) -> Result<Value> {
        use Operation::*;
        match operation {
            TownSnapshot => {
                empty(args)?;
                let facts = self.facts(app);
                let town = self.town(app)?;
                value(app.read(|r, ctx| town.snapshot(r, ctx, facts.as_ref()))?)
            }
            TownNext => {
                let a: TownNextArgs = arguments(args)?;
                let facts = self.facts(app);
                let town = self.town(app)?;
                value(app.read(|r, ctx| town.next(r, ctx, &a.cursor, facts.as_ref()))?)
            }
            TownPin => {
                let a: TownPinArgs = arguments(args)?;
                let (handle, x, z) = self.town(app)?.desk_for(&a.resident, &a.district, a.x, a.z)?;
                app.write(Source::Ui, |tx, ctx| {
                    require_owner(ctx)?;
                    value(ops::near::pin(tx, ctx, &handle, x, z)?)
                })
            }
            TownUnpin => {
                let a: TownResidentArgs = arguments(args)?;
                let handle = self.town(app)?.handle_of(&a.resident)?;
                app.write(Source::Ui, |tx, ctx| {
                    require_owner(ctx)?;
                    value(ops::near::unpin(tx, ctx, &handle)?)
                })
            }
            TownHold => {
                let a: DeskHoldArgs = arguments(args)?;
                app.write(Source::Ui, |tx, ctx| {
                    require_owner(ctx)?;
                    value(ops::near::hold(tx, ctx, Duration::from_secs(a.secs))?)
                })
            }
            TownRoute => {
                let a: TownRouteArgs = arguments(args)?;
                value(app.read(|r, ctx| letters::route(r, ctx, &a.to))?)
            }
            TownSay => {
                let a: TownSayArgs = arguments(args)?;
                let (plan, to) =
                    app.read(|r, ctx| Ok((letters::route(r, ctx, &a.to)?, letters::address(r, &a.to)?)))?;
                let sent = app.write(Source::Ui, |tx, ctx| {
                    require_owner(ctx)?;
                    let kind = if a.reply_to.is_some() { ops::msg::Kind::Reply } else { ops::msg::Kind::Fyi };
                    let post =
                        ops::msg::Post { kind, to: Some(to), text: a.text, reply_to: a.reply_to, ..Default::default() };
                    ops::msg::post(tx, ctx, &post)
                })?;
                Ok(json!({"sent": sent, "plan": plan}))
            }
            TownReceipts => {
                let a: TownLetterArgs = arguments(args)?;
                let mut probe = letters::Transcripts::default();
                value(app.read(|r, _| letters::receipts(r, &a.letter, &mut probe))?)
            }
            TownPlaque => {
                let a: TownResidentArgs = arguments(args)?;
                value(app.read(|r, ctx| plaque::detail(r, ctx, &a.resident))?)
            }
            TownLaws => {
                empty(args)?;
                let laws = app.read(|r, ctx| town::law_views(r, ctx))?;
                let mut out = Vec::new();
                for l in laws {
                    let receipts = app.read(|r, _| town::receipts(r, &l.id))?;
                    let receipts: Vec<Value> =
                        receipts.into_iter().map(|(at, what)| json!({"at": at, "what": what})).collect();
                    let mut v = value(l)?;
                    v["receipts"] = Value::Array(receipts);
                    out.push(v);
                }
                Ok(Value::Array(out))
            }
            TownLawMake => {
                let a: TownLawMakeArgs = arguments(args)?;
                // Refused before the dialog when it can't be a law now; else the owner's proof every time.
                let (_, words) = app.read(|r, ctx| law::offer(r, ctx.cfg, &a.kind))?;
                crate::pages::confirm(app, loom::owner::Act::Grant, &words)?;
                let made = app.write(Source::Ui, |tx, ctx| {
                    require_owner(ctx)?;
                    law::make(tx, ctx, &a.kind, &a.from)
                })?;
                law_view(app, &made.id)
            }
            TownLawRevoke => {
                let a: TownLawArgs = arguments(args)?;
                let revoked = app.write(Source::Ui, |tx, ctx| {
                    require_owner(ctx)?;
                    law::revoke(tx, ctx, &a.law)
                })?;
                law_view(app, &revoked.id)
            }
            TownYard => {
                empty(args)?;
                let plots = app.read(|r, ctx| town::yard::plots(r, ctx))?;
                value(plots.into_values().collect::<Vec<_>>())
            }
            TownAnswer => {
                let a: TownAnswerArgs = arguments(args)?;
                // the core, not the page, decides what the door may answer; anything else opens on Today
                app.read(|r, ctx| {
                    require_owner(ctx)?;
                    let list = ops::needs_you::list(r, ctx.cfg, ctx.now)?;
                    ops::needs_you::answerable_in_place(&list, &a.id, &a.answer)
                })?;
                value(crate::runtime::answer(app, DecisionAnswerArgs { id: a.id, answer: a.answer, seen: None })?)
            }
            _ => Err(loom::error::Error::internal("not a town operation")),
        }
    }
}

fn law_view(app: &mut App, id: &str) -> Result<Value> {
    let laws = app.read(|r, ctx| town::law_views(r, ctx))?;
    value(laws.into_iter().find(|l| l.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom::cli::app::Caller;
    use loom::clock::SystemClock;
    use loom::config::Config;

    fn dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("loom-ffi-town-{name}-{:?}", std::thread::current().id()))
    }

    fn app(name: &str, caller: Caller) -> App {
        let _ = std::fs::remove_dir_all(dir(name));
        std::fs::create_dir_all(dir(name)).unwrap();
        reopen(name, caller)
    }

    /// The same database as another caller.
    fn reopen(name: &str, caller: Caller) -> App {
        let cfg = Config::layered("", "test config").unwrap();
        App::open_embedded(cfg, &dir(name).join("loom.db"), caller, Box::new(SystemClock)).unwrap()
    }

    fn laws(app: &mut App) -> usize {
        app.read(|r, _| law::all(r)).unwrap().len()
    }

    /// A law is refused before any dialog when it can never be one, and only the owner reaches the dialog and the
    /// write after it.
    #[test]
    fn a_law_is_made_only_through_the_owners_confirm() {
        let mut place = Place::default();
        let mut owner = app("law-owner", Caller::default());
        let refused = place.dispatch(&mut owner, Operation::TownLawMake, json!({"kind": "config:team.share"}));
        assert!(refused.unwrap_err().message.contains("can't be a law"));
        assert_eq!(laws(&mut owner), 0);
        let made = place.dispatch(&mut owner, Operation::TownLawMake, json!({"kind": "config:guard.min_disk_gb"}));
        assert_eq!(made.unwrap()["kind"], "config:guard.min_disk_gb");
        assert_eq!(laws(&mut owner), 1);
        let again = place.dispatch(&mut owner, Operation::TownLawMake, json!({"kind": "config:guard.min_disk_gb"}));
        assert!(again.unwrap_err().message.contains("a law already"), "refused before any dialog");
        let mut agent_here = reopen("law-owner", Caller { session_id: Some("s1".into()), ..Default::default() });
        let again =
            place.dispatch(&mut agent_here, Operation::TownLawMake, json!({"kind": "config:guard.min_disk_gb"}));
        assert!(again.unwrap_err().message.contains("a law already"), "checked before the confirm, whoever asks");

        let mut agent = app("law-agent", Caller { session_id: Some("s1".into()), ..Default::default() });
        let refused = place.dispatch(&mut agent, Operation::TownLawMake, json!({"kind": "config:guard.min_disk_gb"}));
        assert!(refused.unwrap_err().message.contains("desktop owner"), "refused at the confirm, before the write");
        assert_eq!(laws(&mut agent), 0);
    }

    /// The owner's letter is sent as his; nobody else sends one from the town.
    #[test]
    fn only_the_owner_sends_a_letter_from_the_town() {
        let mut place = Place::default();
        let mut agent = app("say-agent", Caller { session_id: Some("s1".into()), ..Default::default() });
        let refused = place.dispatch(&mut agent, Operation::TownSay, json!({"to": "all", "text": "hello"}));
        assert!(refused.unwrap_err().message.contains("desktop owner"));
        let sent = agent.read(|r, _| r.last_seq()).unwrap();
        assert_eq!(sent, 0, "nothing was written");
    }
}
