//! Pure derivations: execution state, blocked and the card summary (the work stage is `stage`).

use super::model::*;

/// In progress or further along: the item is on now whatever was planned.
pub fn always_now(state: WorkState) -> bool {
    matches!(state, WorkState::InProgress | WorkState::InReview | WorkState::Done)
}

/// Agents only prioritise (backlog and todo); every other state is derived from evidence.
pub fn agent_may_move(from: WorkState, to: WorkState) -> bool {
    use WorkState::*;
    matches!(from, Backlog | Todo) && matches!(to, Backlog | Todo)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecSignal {
    Started,
    Queued,
    AskedOwner,
    OwnerAnswered,
    CheckStarted,
    CheckFinished,
    Error,
    Ended(RunOutcome),
    SessionEnded,
    Lost,
    Revived,
    Reopened,
}

pub fn exec_state(cur: ExecState, sig: ExecSignal) -> Option<ExecState> {
    use ExecState::*;
    let next = match sig {
        ExecSignal::Started => Running,
        ExecSignal::Queued => Queued,
        ExecSignal::AskedOwner if matches!(cur, Running | Validating) => AwaitingOwner,
        ExecSignal::OwnerAnswered if cur == AwaitingOwner => Running,
        ExecSignal::CheckStarted if cur == Running => Validating,
        ExecSignal::CheckFinished if cur == Validating => Running,
        ExecSignal::Error if cur.is_live() => Stalled,
        // A late end still records how a lost or interrupted run really finished.
        ExecSignal::Ended(o) if !matches!(cur, Completed | Failed | Killed) => match o {
            RunOutcome::Completed => Completed,
            RunOutcome::Failed => Failed,
            RunOutcome::Killed => Killed,
        },
        ExecSignal::SessionEnded if cur.is_live() => Interrupted,
        ExecSignal::Lost if cur.is_live() => Lost,
        ExecSignal::Revived if matches!(cur, Lost | Stalled) => Running,
        ExecSignal::Reopened if cur == Completed => Running,
        _ => return None,
    };
    (next != cur).then_some(next)
}

/// Unfinished blockers first, then open gates, then the note. The dependency `after` names (`work order`) waits only
/// until it merges.
pub fn blocked_reasons(
    deps: &[WorkRef],
    after: Option<&str>,
    open_gates: &[Decision],
    note: Option<&str>,
) -> Vec<BlockReason> {
    let mut out: Vec<BlockReason> = deps
        .iter()
        .filter_map(|d| match after == Some(d.id.as_str()) {
            true => (d.stage < Stage::Merged).then(|| BlockReason::After { work_id: d.id.clone(), stage: d.stage }),
            false => (!d.stage.is_terminal()).then(|| BlockReason::Dep {
                work_id: d.id.clone(),
                state: d.state,
                stage: d.stage,
            }),
        })
        .collect();
    out.extend(
        open_gates
            .iter()
            .filter_map(|g| g.gate_for.map(|gate_for| BlockReason::Gate { decision_id: g.id.clone(), gate_for })),
    );
    if let Some(text) = note {
        out.push(BlockReason::Note { text: text.to_string() });
    }
    out
}

/// Runs another run resumed are left out: the resume carries their story on.
pub fn exec_summary<'a>(runs: impl IntoIterator<Item = &'a Run>) -> ExecSummary {
    let mut s = ExecSummary::default();
    for r in runs.into_iter().filter(|r| r.resumed_by.is_none()) {
        *s.counts.entry(r.exec_state).or_insert(0) += 1;
    }
    s.worst = s.counts.keys().next().copied();
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use ExecSignal as E;
    use WorkState::*;

    #[test]
    fn agents_only_prioritise() {
        assert!(agent_may_move(Backlog, Todo));
        assert!(agent_may_move(Todo, Backlog));
        assert!(!agent_may_move(InReview, Done));
        assert!(!agent_may_move(Todo, Done));
        assert!(!agent_may_move(Todo, InProgress));
    }

    fn exec_walk(sigs: &[ExecSignal]) -> ExecState {
        sigs.iter().fold(ExecState::Running, |s, &sig| exec_state(s, sig).unwrap_or(s))
    }

    #[test]
    fn exec_state_golden_paths() {
        use ExecState as X;
        assert_eq!(exec_walk(&[E::AskedOwner]), X::AwaitingOwner);
        assert_eq!(exec_walk(&[E::AskedOwner, E::OwnerAnswered]), X::Running);
        assert_eq!(exec_walk(&[E::CheckStarted]), X::Validating);
        assert_eq!(exec_walk(&[E::CheckStarted, E::CheckFinished]), X::Running);
        assert_eq!(exec_walk(&[E::Error]), X::Stalled);
        assert_eq!(exec_walk(&[E::Error, E::Revived]), X::Running);
        assert_eq!(exec_walk(&[E::SessionEnded]), X::Interrupted);
        assert_eq!(exec_walk(&[E::Lost]), X::Lost);
        assert_eq!(exec_walk(&[E::Lost, E::Revived]), X::Running);
        assert_eq!(exec_walk(&[E::Lost, E::Ended(RunOutcome::Completed)]), X::Completed);
        assert_eq!(exec_walk(&[E::Ended(RunOutcome::Failed), E::Lost, E::Revived]), X::Failed);
        assert_eq!(exec_walk(&[E::Queued]), X::Queued);
        assert_eq!(exec_walk(&[E::Queued, E::SessionEnded, E::Started]), X::Running);
        assert_eq!(exec_walk(&[E::Ended(RunOutcome::Completed), E::SessionEnded]), X::Completed);
    }

    #[test]
    fn summary_takes_the_worst_live_story() {
        let run = |state, resumed: bool| Run {
            id: "r".into(),
            work_id: None,
            parent_run_id: None,
            resumes_run_id: None,
            session_id: None,
            agent_id: None,
            actor_id: "agent:builder".into(),
            kind: RunKind::Builder,
            model: None,
            cc_version: None,
            cwd: None,
            branch: None,
            transcript_path: None,
            started_at: crate::clock::Ts::from_unix_ms(0),
            last_seen_at: crate::clock::Ts::from_unix_ms(0),
            exec_state: state,
            ended_at: None,
            end_reason: None,
            summary: None,
            resumed_by: resumed.then(|| "child".to_string()),
            tokens_in: 0,
            tokens_out: 0,
            cache_read: 0,
            cache_write: 0,
            tokens_exact: false,
            domains: vec![],
        };
        let runs = [run(ExecState::Running, false), run(ExecState::Lost, true), run(ExecState::Completed, false)];
        let s = exec_summary(&runs);
        assert_eq!(s.worst, Some(ExecState::Running));
        assert_eq!(s.counts.len(), 2);
        assert_eq!(exec_summary(&[]).worst, None);
    }
}
