// Checks src/lib/types.ts against loom's JSON fixtures: each fixture becomes a typed object literal,
// so tsc reports wrong enum values, missing fields and fields types.ts doesn't know.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const web = fileURLToPath(new URL('..', import.meta.url));
const fixtures = fileURLToPath(new URL('../../loom/fixtures/', import.meta.url));
const out = `${web}.contract-check/`;

const checks = {
  'api/board.json': 'Board',
  'api/events.json': 'Event[]',
  'api/work-create-request.json': 'WorkCreate',
  'api/work-edit-request.json': 'WorkEdit',
  'api/work-edit-clear-request.json': 'WorkEdit',
  'api/move-request.json': '{ to: WorkState }',
  'api/comment-request.json': '{ body_md: string }',
  'api/answer-request.json': '{ answer: string }',
  'api/preview.json': '{ html: string }',
  'api/render.json': 'RenderedText[]',
  'api/error.json': 'ApiErrorBody',
  'cli/work-show.json': "Omit<WorkView, 'html'>",
  'cli/work-list.json': 'WorkCard[]',
  'cli/work-new.json': 'WorkCreated',
  'cli/work.json': 'Work',
  'cli/run.json': 'Run',
  'cli/decision.json': 'Decision',
  'cli/decision-task.json': 'Decision',
  'api/decision-task.json': 'TaskView',
  'cli/comment.json': 'Comment',
  'cli/capacity.json': 'Capacity',
  'cli/kpi.json': 'KpiReport',
  'api/thread.json': 'ThreadEntry[]',
  'api/directory.json': 'Directory',
  'api/views.json': 'SavedView[]',
  'api/insights.json': 'Insights',
  'api/comment-mirror-request.json': 'CommentPost',
  'api/comment-edit-request.json': '{ body_md: string }',
  'cli/work-show-brief.json': 'Brief',
  'cli/comment-mirror.json': 'LoomComment',
  'cli/grant.json': 'Grant',
  'api/planned.json': 'Planned',
  'cli/roadmap.json': 'Roadmap',
  'api/roadmap.json': 'Roadmap',
  'api/overview.json': 'Overview',
  'cli/mistake.json': 'Mistake',
  'cli/mistake-stats.json': 'MistakeStats',
  'cli/work-handoff.json': 'Handoff',
  'cli/msg-list.json': 'Message[]',
  'cli/room-who.json': 'Room',
  'cli/room-search.json': 'RoomFound',
  'cli/room-digest.json': 'RoomDigest',
  'cli/session-claims-areas.json': 'AreaOwner[]',
  'api/feed.json': 'Feed',
  'api/progress.json': 'FlowProgress',
  'api/team.json': 'Team',
  'cli/train.json': 'Train',
  'cli/council.json': 'CouncilVerdict[]',
  'cli/decide-conflicts.json': 'Conflict[]',
  'cli/evidence-list.json': 'Evidence[]',
};

const lines = [
  "import type { Train, CouncilVerdict, Conflict, Evidence, ApiErrorBody, AreaOwner, Board, Brief, Feed, FlowProgress, Team, Handoff, Message, Mistake, MistakeStats, Overview, Planned, RenderedText, Roadmap, Room, RoomDigest, RoomFound, Capacity, Comment, CommentPost, Decision, Directory, Event, Grant, Insights, LoomComment, Run, SavedView, TaskView, ThreadEntry, Work, WorkCard, WorkCreate, WorkCreated, WorkEdit, WorkState, WorkView } from '../src/lib/types';",
  "import type { KpiReport } from '../src/routes/kpi/types';",
];
let i = 0;
for (const [file, type] of Object.entries(checks)) {
  if (!existsSync(fixtures + file)) continue;
  lines.push(`// ${file}`, `export const f${i++}: ${type} = ${readFileSync(fixtures + file, 'utf8').trim()};`);
}
// LOOM-638: the hub's team API fixture against hub-types.ts, one endpoint per key.
const hubFixture = `${web}src/lib/hub-fixture.json`;
lines.push(
  "import type * as Hub from '../src/lib/hub-types';",
  `export const hub: { board: Hub.HubBoard; overview: Hub.Overview; people: Hub.PersonView[]; charts: Hub.HubInsights; story: Hub.CardStory } = ${readFileSync(hubFixture, 'utf8').trim()};`,
);
i++;
mkdirSync(out, { recursive: true });
writeFileSync(`${out}fixtures.ts`, lines.join('\n') + '\n');
writeFileSync(
  `${out}tsconfig.json`,
  JSON.stringify({
    compilerOptions: { strict: true, noEmit: true, skipLibCheck: true, module: 'ESNext', moduleResolution: 'bundler', target: 'ES2022', verbatimModuleSyntax: true },
    files: ['fixtures.ts'],
  }),
);
try {
  execFileSync(`${web}node_modules/.bin/tsc`, ['-p', `${out}tsconfig.json`], { stdio: 'inherit' });
  console.log(`types.ts matches ${i} fixtures`);
} catch {
  console.error('types.ts disagrees with the fixtures (see above)');
  process.exit(1);
}
