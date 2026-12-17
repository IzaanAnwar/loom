//! Where an item really is (CER-196), derived from what happened to it: runs and git activity, PRs, QA deploys,
//! QA verification, prod releases and installs. Pure: `project` gathers the facts as of each event and folds
//! them through `step`, so a replay lands where the live projection did.

use super::model::{PrState, Stage, WorkState};

/// One PR the item delivers, as of the event being applied.
#[derive(Clone, Debug, PartialEq)]
pub struct PrFact {
    pub url: String,
    pub state: PrState,
    pub merged_seq: Option<i64>,
    /// Its merge must reach QA before QA can be verified (`[deploy.repos]`, outside `[deploy.no_qa]`).
    pub needs_qa: bool,
    /// A passing qa_deploy credits its merge commit.
    pub deployed: bool,
    /// An install record (`release installed`) names it.
    pub installed: bool,
    /// A prod release naming the item carries it: its git range lists the PR, or, for a release recorded before
    /// ranges listed PRs, the PR merged before the release was recorded.
    pub released: bool,
    /// A release that carries it passed its prod checks: it is past QA, so it never waits on a QA deploy nor holds
    /// the item's QA verification back (CER-742: a prod-only change in a repo that has a QA environment).
    pub prod_checked: bool,
    /// It is a `Revert "…"` PR, or a merged revert names it.
    pub revert: bool,
    pub reverted: bool,
}

/// Everything the stage depends on. Terminal evidence (QA verified, releases, installs, a closed issue) recorded
/// before the owner's latest move back to an open state no longer counts: the owner reopened it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub prs: Vec<PrFact>,
    /// A run (not a session's own) or git activity on the item's branch.
    pub activity: bool,
    /// A run of its own is live on it now (part of `activity`).
    pub live_run: bool,
    /// QA-verified evidence, oldest first: (seq, ok).
    pub qa: Vec<(i64, bool)>,
    /// The newest prod release that names the item.
    pub released: Option<i64>,
    /// That release passed its prod checks (`release verify`).
    pub release_checked: bool,
    /// Its GitHub issue was closed as completed (github-sourced items).
    pub issue_done: bool,
    /// Rolled up over children: an item with children takes their stages into account.
    pub children: Vec<Stage>,
    /// A child in prod still waits on QA verification.
    pub child_unverified: bool,
}

/// The stage the facts alone give, and whether a prod item still lacks QA verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settled {
    pub stage: Stage,
    pub unverified: bool,
    /// D-642: the release that took it to prod passed its prod checks, so it is done even without QA proof.
    pub checked: bool,
}

pub fn settle(f: &Facts) -> Settled {
    let own = own_stage(f);
    if f.children.is_empty() {
        return own;
    }
    // CER-645: a parent's own "building" from a past run or a push, with no PR of its own, is its children being
    // built: it never holds the parent below them (CER-636 read Building while all its children were in PR). A failed
    // QA check or a run live on the parent itself is its own building, and still holds it.
    let qa_failed = f.qa.last().is_some_and(|(_, ok)| !ok);
    let children_only = own.stage == Stage::Building && f.prs.is_empty() && !qa_failed && !f.live_run;
    let own_part = if children_only { Stage::Planned } else { own.stage };
    let stage = match rollup(own_part, &f.children) {
        Stage::Planned if own.stage == Stage::Building => Stage::Building,
        s => s,
    };
    Settled {
        stage,
        unverified: own.unverified || f.child_unverified,
        // A parent's own checked release says nothing about a child still short of Done.
        checked: own.checked && !f.child_unverified,
    }
}

fn own_stage(f: &Facts) -> Settled {
    let plain = |stage| Settled { stage, unverified: false, checked: false };
    if f.prs.iter().any(|p| matches!(p.state, PrState::Open | PrState::Draft)) {
        return plain(Stage::InPr);
    }
    let merged: Vec<&PrFact> =
        f.prs.iter().filter(|p| p.state == PrState::Merged && !p.revert && !p.reverted).collect();
    let latest_qa = f.qa.last().copied();
    let stage = if merged.is_empty() {
        if f.issue_done {
            return plain(Stage::QaVerified);
        }
        match (f.released, latest_qa) {
            (Some(_), _) => Stage::InProd,
            (_, Some((_, true))) => Stage::QaVerified,
            _ if f.activity || !f.prs.is_empty() || latest_qa.is_some() => Stage::Building,
            _ => Stage::Planned,
        }
    } else {
        let last_merge = merged.iter().filter_map(|p| p.merged_seq).max().unwrap_or(0);
        let qa: Vec<&&PrFact> = merged.iter().filter(|p| p.needs_qa).collect();
        let waiting: Vec<&&&PrFact> = qa.iter().filter(|p| !p.prod_checked).collect();
        let last_qa_merge = waiting.iter().filter_map(|p| p.merged_seq).max().unwrap_or(0);
        // Which release carries which PR, not the order loom saw the events in: a merge synced late is still shipped.
        let released = f.released.is_some() && merged.iter().all(|p| p.released || p.installed);
        let verified = latest_qa.is_some_and(|(s, ok)| ok && s > last_qa_merge);
        if latest_qa.is_some_and(|(s, ok)| !ok && s > last_merge) {
            Stage::Building
        } else if !qa.is_empty() {
            if released {
                return Settled { stage: Stage::InProd, unverified: !verified, checked: f.release_checked };
            }
            if verified {
                Stage::QaVerified
            } else if waiting.iter().all(|p| p.deployed) {
                Stage::OnQa
            } else {
                Stage::Merged
            }
        } else if released || merged.iter().all(|p| p.installed) {
            Stage::InProd
        } else if verified {
            Stage::QaVerified
        } else {
            Stage::Merged
        }
    };
    if f.issue_done && stage < Stage::QaVerified {
        return plain(Stage::QaVerified);
    }
    plain(stage)
}

/// An epic's stage over its own work and its children (cancelled ones left out): planned until anything
/// starts, building while some haven't started, otherwise the least advanced holds it. A parent whose own work
/// shipped isn't held back by children nobody started: they are later work, not this one.
pub fn rollup(own: Stage, children: &[Stage]) -> Stage {
    let mut all: Vec<Stage> = children
        .iter()
        .copied()
        .filter(|s| *s != Stage::Cancelled && !(own.is_shipped() && *s == Stage::Planned))
        .collect();
    if all.is_empty() {
        return own;
    }
    if !matches!(own, Stage::Planned | Stage::Cancelled) {
        all.push(own);
    }
    let least = all.iter().copied().min().unwrap_or(Stage::Planned);
    if all.iter().all(|s| *s == Stage::Planned) {
        Stage::Planned
    } else if all.contains(&Stage::Planned) {
        Stage::Building
    } else {
        least
    }
}

/// What kind of fact an event is, for the fold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// An owner's (or a granted agent's) move; an import's is `imported`.
    Moved {
        to: WorkState,
        imported: bool,
    },
    Cancelled,
    /// A github-sourced item's issue reopened: it leaves done or cancelled for whatever the facts say.
    Reopened,
    /// A run started or git activity: planned work is being built.
    Activity,
    /// CER-493: the truth check found the stored stage behind what the facts say now (a missed edge, a re-parent).
    Check,
    Fact,
}

/// The stage after an event, from the current stage and what the facts gave before and after it. An owner's
/// move holds until a later fact changes what the facts say; cancelled stays until a move or a reopen.
pub fn step(cur: Stage, before: Settled, after: Settled, s: Step) -> Stage {
    match s {
        Step::Moved { to, imported: false } => moved_to(to, after.stage),
        Step::Moved { to, imported: true } if matches!(to, WorkState::Done | WorkState::Cancelled) => {
            moved_to(to, after.stage)
        }
        Step::Cancelled => Stage::Cancelled,
        Step::Reopened => after.stage,
        _ if cur == Stage::Cancelled => cur,
        Step::Check => after.stage,
        _ if after.stage != before.stage => after.stage,
        Step::Activity if cur == Stage::Planned => Stage::Building,
        _ => cur,
    }
}

/// The stage an owner's move to `to` sets, given what the facts say now: the facts' own stage when the move
/// agrees with it.
pub fn moved_to(to: WorkState, facts: Stage) -> Stage {
    match to {
        WorkState::Backlog | WorkState::Todo => Stage::Planned,
        WorkState::InProgress => Stage::Building,
        WorkState::InReview if matches!(facts, Stage::InPr | Stage::Merged | Stage::OnQa) => facts,
        WorkState::InReview => Stage::InPr,
        WorkState::Done if matches!(facts, Stage::QaVerified | Stage::InProd) => facts,
        WorkState::Done => Stage::QaVerified,
        WorkState::Cancelled => Stage::Cancelled,
    }
}

/// The older state axis a stage reads as. In prod without QA verification stays in review until its release passes
/// its prod checks (D-642): then it is done, marked as having no QA proof. Planned keeps backlog or todo.
pub fn state_of(stage: Stage, unverified: bool, cur: WorkState) -> WorkState {
    match stage {
        Stage::Planned if matches!(cur, WorkState::Backlog | WorkState::Todo) => cur,
        Stage::Planned => WorkState::Todo,
        Stage::Building => WorkState::InProgress,
        Stage::InPr | Stage::Merged | Stage::OnQa => WorkState::InReview,
        Stage::InProd if unverified => WorkState::InReview,
        Stage::QaVerified | Stage::InProd => WorkState::Done,
        Stage::Cancelled => WorkState::Cancelled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Stage::*;

    /// CER-645 (CER-636): a parent built only through its children reads as far as they are, not "Building".
    #[test]
    fn a_parents_own_run_never_holds_it_below_its_children() {
        let f = Facts { activity: true, children: vec![InPr, InPr, InPr], ..Default::default() };
        assert_eq!(settle(&f).stage, InPr);
        let f = Facts { activity: true, children: vec![InPr, Planned], ..Default::default() };
        assert_eq!(settle(&f).stage, Building, "a child nobody started still reads as building");
        let f = Facts { activity: true, children: vec![Planned], ..Default::default() };
        assert_eq!(settle(&f).stage, Building, "its own run is still activity");
        let own_pr = Facts { prs: vec![pr(PrState::Open, None)], children: vec![OnQa], ..Default::default() };
        assert_eq!(settle(&own_pr).stage, InPr, "a PR of its own still counts");
    }

    /// Review S4: the parent's own building holds it when a run is live on the parent itself or its QA failed.
    #[test]
    fn a_parents_live_run_or_failed_qa_still_holds_it_at_building() {
        let live = Facts { activity: true, live_run: true, children: vec![InPr, InPr], ..Default::default() };
        assert_eq!(settle(&live).stage, Building, "a run live on the parent is its own work");
        let failed = Facts { qa: vec![(3, false)], children: vec![OnQa, OnQa], ..Default::default() };
        assert_eq!(settle(&failed).stage, Building, "its own QA failed: it is being fixed");
        let pushed = Facts { activity: true, children: vec![InPr, InPr], ..Default::default() };
        assert_eq!(settle(&pushed).stage, InPr, "a past push with no run live: its children's building");
    }

    fn pr(state: PrState, merged_seq: Option<i64>) -> PrFact {
        PrFact {
            url: format!("https://github.com/o/r/pull/{}", merged_seq.unwrap_or(1)),
            state,
            merged_seq,
            needs_qa: true,
            deployed: false,
            installed: false,
            released: false,
            prod_checked: false,
            revert: false,
            reverted: false,
        }
    }
    fn merged(seq: i64) -> PrFact {
        pr(PrState::Merged, Some(seq))
    }
    fn stage(f: &Facts) -> Stage {
        settle(f).stage
    }

    #[test]
    fn nothing_happened_is_planned_and_a_run_is_building() {
        assert_eq!(stage(&Facts::default()), Planned);
        assert_eq!(stage(&Facts { activity: true, ..Default::default() }), Building);
    }

    #[test]
    fn an_open_pr_is_in_pr_whatever_else_happened() {
        let f = Facts { prs: vec![merged(5), pr(PrState::Open, None)], released: Some(9), ..Default::default() };
        assert_eq!(stage(&f), InPr);
        let draft = Facts { prs: vec![pr(PrState::Draft, None)], ..Default::default() };
        assert_eq!(stage(&draft), InPr);
    }

    #[test]
    fn a_qa_repo_goes_merged_on_qa_verified_in_prod() {
        let mut f = Facts { prs: vec![merged(5)], ..Default::default() };
        assert_eq!(stage(&f), Merged);
        f.prs[0].deployed = true;
        assert_eq!(stage(&f), OnQa);
        f.qa.push((7, true));
        assert_eq!(stage(&f), QaVerified);
        f.released = Some(9);
        f.prs[0].released = true;
        assert_eq!(settle(&f), Settled { stage: InProd, unverified: false, checked: false });
    }

    #[test]
    fn every_merge_needing_qa_must_be_deployed() {
        let mut f = Facts { prs: vec![merged(5), merged(6)], ..Default::default() };
        f.prs[0].deployed = true;
        assert_eq!(stage(&f), Merged);
        f.prs[1].needs_qa = false;
        assert_eq!(stage(&f), OnQa);
    }

    #[test]
    fn in_prod_without_verification_is_flagged() {
        let f = Facts { prs: vec![PrFact { released: true, ..merged(5) }], released: Some(9), ..Default::default() };
        assert_eq!(settle(&f), Settled { stage: InProd, unverified: true, checked: false });
        assert_eq!(state_of(InProd, true, WorkState::InReview), WorkState::InReview);
        assert_eq!(state_of(InProd, false, WorkState::InReview), WorkState::Done);
    }

    #[test]
    fn a_release_before_the_last_merge_does_not_ship_it() {
        let f = Facts {
            prs: vec![PrFact { released: true, ..merged(5) }, merged(12)],
            released: Some(9),
            ..Default::default()
        };
        assert_eq!(stage(&f), Merged);
    }

    /// CER-506: the release that carries a PR ships it, whichever order loom saw the merge and the release in; a
    /// merge no release carries waits.
    #[test]
    fn a_release_ships_the_prs_it_carries_whatever_order_loom_saw_them() {
        let synced_late =
            Facts { prs: vec![PrFact { released: true, ..merged(20) }], released: Some(9), ..Default::default() };
        assert_eq!(stage(&synced_late), InProd);
        let merged_after = Facts {
            prs: vec![PrFact { released: true, ..merged(5) }, merged(20)],
            released: Some(9),
            ..Default::default()
        };
        assert_eq!(stage(&merged_after), Merged);
    }

    #[test]
    fn verification_before_the_last_qa_merge_does_not_count() {
        let mut f = Facts { prs: vec![merged(5)], qa: vec![(7, true)], ..Default::default() };
        f.prs[0].deployed = true;
        assert_eq!(stage(&f), QaVerified);
        f.prs.push(PrFact { deployed: true, ..merged(9) });
        assert_eq!(stage(&f), OnQa);
        // A later merge that needs no QA (docs, a prod-only path) leaves the verification standing.
        f.prs[1].needs_qa = false;
        assert_eq!(stage(&f), QaVerified);
    }

    /// CER-742: one PR of a multi-repo item is a prod-only change in a repo that has QA, so it never reaches QA; once
    /// its release passed its prod checks it no longer holds the item: the other PR's QA deploy and verification do.
    #[test]
    fn a_prod_checked_merge_does_not_hold_qa_back() {
        let app = PrFact { deployed: true, ..merged(5) };
        let infra = PrFact { released: true, ..merged(6) };
        let mut f = Facts { prs: vec![app.clone(), infra.clone()], released: Some(8), ..Default::default() };
        assert_eq!(stage(&f), Merged, "its release is not checked yet");
        f.prs[1].prod_checked = true;
        assert_eq!(stage(&f), OnQa, "the app merge on QA is all that waits");
        f.qa = vec![(9, true)];
        assert_eq!(stage(&f), QaVerified);
        let alone = Facts {
            prs: vec![PrFact { prod_checked: true, ..infra }],
            released: Some(8),
            release_checked: true,
            ..Default::default()
        };
        let settled = settle(&alone);
        assert_eq!((settled.stage, settled.unverified), (InProd, true), "in prod, still without QA proof");
    }

    #[test]
    fn failing_qa_after_the_last_merge_is_back_to_building() {
        let mut f =
            Facts { prs: vec![PrFact { deployed: true, ..merged(5) }], qa: vec![(7, false)], ..Default::default() };
        assert_eq!(stage(&f), Building);
        // A fix merged after the failure waits on QA again.
        f.prs.push(merged(9));
        assert_eq!(stage(&f), Merged);
        // A pass after a failure verifies.
        let pass = Facts {
            prs: vec![PrFact { deployed: true, ..merged(5) }],
            qa: vec![(7, false), (8, true)],
            ..Default::default()
        };
        assert_eq!(stage(&pass), QaVerified);
    }

    #[test]
    fn a_closed_pr_with_no_merge_is_building_again() {
        let f = Facts { prs: vec![pr(PrState::Closed, None)], ..Default::default() };
        assert_eq!(stage(&f), Building);
        let with_merge = Facts { prs: vec![pr(PrState::Closed, None), merged(5)], ..Default::default() };
        assert_eq!(stage(&with_merge), Merged);
    }

    #[test]
    fn a_revert_undoes_the_merge_it_reverts() {
        let f = Facts {
            prs: vec![PrFact { reverted: true, ..merged(5) }, PrFact { revert: true, ..merged(8) }],
            ..Default::default()
        };
        assert_eq!(stage(&f), Building);
        let other = Facts {
            prs: vec![PrFact { reverted: true, ..merged(5) }, PrFact { revert: true, ..merged(8) }, merged(9)],
            ..Default::default()
        };
        assert_eq!(stage(&other), Merged);
    }

    #[test]
    fn a_repo_without_qa_ships_on_install_or_release() {
        let mut f = Facts { prs: vec![PrFact { needs_qa: false, ..merged(5) }], ..Default::default() };
        assert_eq!(stage(&f), Merged);
        f.prs[0].installed = true;
        assert_eq!(settle(&f), Settled { stage: InProd, unverified: false, checked: false });
        let released = Facts {
            prs: vec![PrFact { needs_qa: false, released: true, ..merged(5) }],
            released: Some(6),
            ..Default::default()
        };
        assert_eq!(stage(&released), InProd);
        assert_eq!(state_of(InProd, false, WorkState::InReview), WorkState::Done);
    }

    #[test]
    fn work_without_prs_can_still_be_verified_or_released() {
        assert_eq!(stage(&Facts { qa: vec![(3, true)], ..Default::default() }), QaVerified);
        assert_eq!(stage(&Facts { qa: vec![(3, false)], ..Default::default() }), Building);
        assert_eq!(stage(&Facts { released: Some(3), ..Default::default() }), InProd);
        assert_eq!(stage(&Facts { issue_done: true, ..Default::default() }), QaVerified);
        assert_eq!(stage(&Facts { issue_done: true, prs: vec![merged(4)], ..Default::default() }), QaVerified);
    }

    #[test]
    fn rollup_over_children() {
        assert_eq!(rollup(Planned, &[Planned, Planned]), Planned);
        assert_eq!(rollup(Planned, &[InProd, Planned]), Building);
        assert_eq!(rollup(Planned, &[InProd, OnQa, Merged]), Merged);
        assert_eq!(rollup(Planned, &[InProd, QaVerified]), QaVerified);
        assert_eq!(rollup(Planned, &[InProd, InProd, Cancelled]), InProd);
        assert_eq!(rollup(Building, &[InProd, InProd]), Building);
        assert_eq!(rollup(Planned, &[Cancelled]), Planned);
        assert_eq!(rollup(InPr, &[]), InPr);
        assert_eq!(rollup(InProd, &[InProd, Planned]), InProd, "a shipped parent with a child nobody started");
        assert_eq!(rollup(InProd, &[Building, Planned]), Building);
        assert_eq!(rollup(Merged, &[InProd, Planned]), Building);
        let f = Facts { children: vec![InProd, OnQa], ..Default::default() };
        assert_eq!(stage(&f), OnQa);
        let unverified = Facts { children: vec![InProd], child_unverified: true, ..Default::default() };
        assert_eq!(settle(&unverified), Settled { stage: InProd, unverified: true, checked: false });
    }

    fn s(stage: Stage) -> Settled {
        Settled { stage, unverified: false, checked: false }
    }

    #[test]
    fn the_fold_follows_the_facts() {
        assert_eq!(step(Planned, s(Planned), s(Building), Step::Activity), Building);
        assert_eq!(step(Building, s(Building), s(InPr), Step::Fact), InPr);
        // New fix PR after a merge, then its merge.
        assert_eq!(step(InProd, s(InProd), s(InPr), Step::Fact), InPr);
        assert_eq!(step(InPr, s(InPr), s(Merged), Step::Fact), Merged);
        assert_eq!(step(Merged, s(Merged), s(Building), Step::Fact), Building);
    }

    #[test]
    fn an_owner_move_holds_until_the_facts_move() {
        let held = step(Planned, s(Planned), s(Planned), Step::Moved { to: WorkState::InProgress, imported: false });
        assert_eq!(held, Building);
        assert_eq!(step(held, s(Planned), s(Planned), Step::Fact), Building);
        assert_eq!(step(held, s(Planned), s(InPr), Step::Fact), InPr);
        // Reopening verified work: a new run builds it, though the old evidence still says verified.
        let reopened =
            step(QaVerified, s(QaVerified), s(QaVerified), Step::Moved { to: WorkState::Todo, imported: false });
        assert_eq!(reopened, Planned);
        assert_eq!(step(reopened, s(QaVerified), s(QaVerified), Step::Activity), Building);
        // Moving to done keeps the facts' terminal stage when there is one.
        assert_eq!(step(InProd, s(InProd), s(InProd), Step::Moved { to: WorkState::Done, imported: false }), InProd);
        assert_eq!(
            step(Merged, s(Merged), s(Merged), Step::Moved { to: WorkState::Done, imported: false }),
            QaVerified
        );
        assert_eq!(moved_to(WorkState::InReview, OnQa), OnQa);
        assert_eq!(moved_to(WorkState::InReview, Building), InPr);
    }

    #[test]
    fn imported_open_states_are_not_facts() {
        let imported = Step::Moved { to: WorkState::InProgress, imported: true };
        assert_eq!(step(Planned, s(Planned), s(Planned), imported), Planned);
        let done = Step::Moved { to: WorkState::Done, imported: true };
        assert_eq!(step(Planned, s(Planned), s(Planned), done), QaVerified);
    }

    #[test]
    fn cancelled_stays_until_moved_or_reopened() {
        assert_eq!(step(InPr, s(InPr), s(InPr), Step::Cancelled), Cancelled);
        assert_eq!(step(Cancelled, s(InPr), s(Merged), Step::Fact), Cancelled);
        assert_eq!(step(Cancelled, s(InPr), s(InPr), Step::Activity), Cancelled);
        assert_eq!(step(Cancelled, s(Planned), s(Planned), Step::Reopened), Planned);
        assert_eq!(
            step(Cancelled, s(Merged), s(Merged), Step::Moved { to: WorkState::Todo, imported: false }),
            Planned
        );
    }

    #[test]
    fn states_read_from_stages() {
        assert_eq!(state_of(Planned, false, WorkState::Backlog), WorkState::Backlog);
        assert_eq!(state_of(Planned, false, WorkState::InProgress), WorkState::Todo);
        assert_eq!(state_of(Building, false, WorkState::Done), WorkState::InProgress);
        for st in [InPr, Merged, OnQa] {
            assert_eq!(state_of(st, false, WorkState::Todo), WorkState::InReview);
        }
        assert_eq!(state_of(QaVerified, false, WorkState::InReview), WorkState::Done);
        assert_eq!(state_of(Cancelled, false, WorkState::Todo), WorkState::Cancelled);
    }
}
