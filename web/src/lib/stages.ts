import type { Stage, StageCause, WorkCard, WorkState } from './types';

export const STAGE_LABEL: Record<Stage, string> = {
  planned: 'Planned',
  building: 'Building',
  in_pr: 'In PR',
  merged: 'Merged',
  on_qa: 'On QA',
  qa_verified: 'QA verified',
  in_prod: 'In prod',
  cancelled: 'Cancelled',
};

/** The work state a stage reads as, for its icon. */
export const STAGE_STATE: Record<Stage, WorkState> = {
  planned: 'todo',
  building: 'in_progress',
  in_pr: 'in_review',
  merged: 'in_review',
  on_qa: 'in_review',
  qa_verified: 'done',
  in_prod: 'done',
  cancelled: 'cancelled',
};

/** "In PR · round 2", "In prod · not QA verified". */
export function stageLine(c: Pick<WorkCard, 'stage' | 'round' | 'unverified' | 'paused'>): string {
  let s = STAGE_LABEL[c.stage];
  if (c.paused) s += ' · paused';
  if (c.stage === 'in_pr' && c.round) s += ` · round ${c.round}`;
  if (c.unverified) s += ' · not QA verified';
  return s;
}

/** Who set the stage and why, when a person or an agent moved it by hand. */
export function provenance(cause: StageCause | undefined): string | null {
  if (!cause || cause.kind !== 'work.moved') return null;
  const where = cause.source === 'ui' ? 'board' : cause.source === 'import' ? 'import' : cause.session ? `session ${cause.session.slice(0, 8)}` : cause.source;
  const how = cause.accepted ? 'accepted as done' : 'moved';
  return `${how} by ${cause.actor} (${where})${cause.reason ? `: ${cause.reason}` : ''}`;
}
