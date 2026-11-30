//! CER-632: the link pass's team exchange (`domain::team::shared`), after the room: this laptop's claims, the
//! receipts it owes, the receipts and teammates' items it waits on go out; teammates' claims and owners, those
//! receipts and merge/ship times come back and are applied here. No transaction is open across the call.

use serde::{Deserialize, Serialize};

use super::{HttpTransport, holds, lost};
use crate::cli::app::App;
use crate::domain::model::Source;
use crate::domain::ops::{self, team_deps, team_reach, team_receipts};
use crate::domain::team::shared::{TeamState, TeamSync, check_session};
use crate::error::Result;

impl HttpTransport {
    pub fn team(&self, req: &TeamSync) -> Result<TeamState> {
        Ok(serde_json::from_value(self.call("POST", "/hub/v1/team", Some(&serde_json::to_value(req)?))?)?)
    }
}

/// What one exchange did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TeamStep {
    /// Teammates' claims known now.
    pub claims: usize,
    /// Receipts this laptop reported, and receipts it got for its own messages.
    pub reported: usize,
    pub receipts: usize,
    /// Waits on teammates' items met in this pass.
    pub met: usize,
}

pub fn step(app: &mut App, hub: &dyn super::HubLink, holder: &str) -> Result<Option<TeamStep>> {
    let req = app.read(|r, ctx| {
        let claims = match ops::settings::flag(r, ctx.cfg, team_reach::CLAIMS)? {
            true => team_reach::local_claims(r, ctx.cfg, ctx.now)?,
            // Off: what the hub has of this laptop's is cleared.
            false => vec![],
        };
        Ok(TeamSync {
            claims: Some(claims),
            receipts: team_receipts::owed(r, ctx)?,
            sent: team_receipts::wanted(r, ctx)?,
            deps: team_deps::watched(r, ctx)?,
        })
    })?;
    let Some(state) = hub.team(&req) else { return Ok(None) };
    let mut state = state?;
    // What comes back is a teammate's word: only claims, owners and receipts of the right shape are kept.
    state.claims.retain(|c| c.check().is_ok() && crate::domain::team::Address::parse(&c.person).is_some());
    state.owners.retain(|o| o.check());
    state.receipts.retain(|r| req.sent.contains(&r.id) && check_session(r.session.as_deref()).is_ok());
    let out = app.write(Source::Sync, |tx, ctx| {
        if !holds(&*tx, holder)? {
            return Err(lost());
        }
        let share = ops::settings::flag(&*tx, ctx.cfg, team_reach::CLAIMS)?;
        let known = team_reach::Known {
            at: Some(ctx.now),
            claims: if share { state.claims.clone() } else { vec![] },
            owners: state.owners.clone(),
        };
        team_reach::remember(tx, &known)?;
        team_receipts::mark_reported(tx, ctx.now, &req.receipts)?;
        Ok(TeamStep {
            claims: known.claims.len(),
            reported: req.receipts.len(),
            receipts: team_receipts::record(tx, ctx, &state.receipts)?,
            met: team_deps::apply(tx, ctx, &state.deps)?,
        })
    })?;
    Ok(Some(out))
}
