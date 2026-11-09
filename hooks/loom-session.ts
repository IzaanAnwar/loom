import type { ProcessRunResult, Register, SessionRateLimit, Timer, TurnUsage } from 'claude-code'

// What the shell hooks can't do: wake an idle session with the owner's loom actions and room messages, bind a
// subagent to the item its prompt names, and count tokens and the weekly usage window. No UI. The live token
// counts are per turn; loom recounts an ended run from its transcript.

const INBOX_POLL_MS = 1_500
// A busy session reads its messages after its next tool call (PostToolUse); one still unread this long gets a
// prompt anyway, which runs once the turn ends.
const BUSY_GRACE_MS = 60_000
// A subagent asking its parent wakes it no more often than this; asks inside the gap go with the next wake.
export const ASK_WAKE_GAP_MS = 5_000
const USAGE_POLL_MS = 300_000
const KEPT_SENT = 500
const KEPT_SESSIONS = 20
const NO_LOOM = 127
const LOOM_ENV = { LOOM_AGENT: '', LOOM_RUN: '', LOOM_ACTOR: '' }
const WORK_LINE = /^[ \t]*Work:[ \t]*([A-Z][A-Z0-9]*-\d+)\b/m
const ENDED = new Set(['completed', 'failed', 'killed', 'interrupted', 'lost', 'queued'])

export type InboxItem = {
  seq: number
  type: string
  text: string
  decisionId: string | null
  forSubagent: boolean
  kind: string
  fromSession: string | null
  fromAgent: string | null
}
export type RunRow = { id: string; kind: string; state: string; agentId: string | null }

const str = (v: unknown): string => (typeof v === 'string' ? v : '')
const rows = (json: string): Record<string, unknown>[] => {
  const data: unknown = JSON.parse(json)
  return Array.isArray(data) ? (data as Record<string, unknown>[]) : []
}

// `loom inbox --json`: the owner's actions waiting for this session, oldest first.
export function parseInbox(json: string): InboxItem[] {
  return rows(json)
    .filter(row => typeof row.seq === 'number' && str(row.text) !== '')
    .map(row => {
      const data = (row.data ?? {}) as Record<string, unknown>
      return {
        seq: row.seq as number,
        type: str(row.type),
        text: str(row.text),
        decisionId: str(row.decision_id) || null,
        forSubagent: str(data.to_agent) !== '',
        kind: str(data.kind) || 'fyi',
        fromSession: str(data.from_session) || null,
        fromAgent: str(data.from_agent) || null,
      }
    })
}

// Messages are read by the UserPromptSubmit hook (it adds them to the turn and marks them read), so the
// prompt only wakes the session for them.
export const isMessage = (item: InboxItem): boolean => item.type === 'msg.received'

export const isOwnSubagentAsk = (item: InboxItem, sessionId: string): boolean =>
  isMessage(item) && item.kind === 'request' && item.fromAgent !== null && item.fromSession === sessionId

export type WakeState = { sessionId: string; isBusy: boolean; firstSeen: Map<number, number>; now: number; askWokeAt: number | undefined }

// What wakes the main agent now: owner actions always; its own messages (not those for a subagent, which reach
// that subagent after its tool calls) when it is idle, or once one has waited past the grace while it is busy.
// From its own subagents only a request wakes it, at most once per ASK_WAKE_GAP_MS; their other mail waits for
// the parent's next tool call or prompt.
export function wakeFor(items: InboxItem[], w: WakeState): InboxItem[] {
  const isAskGap = w.askWokeAt !== undefined && w.now - w.askWokeAt < ASK_WAKE_GAP_MS
  return items.filter(item => {
    if (!isMessage(item)) return true
    if (item.forSubagent) return false
    if (item.fromAgent !== null && item.fromSession === w.sessionId) return item.kind === 'request' && !w.isBusy && !isAskGap
    if (!w.isBusy) return true
    return w.now - (w.firstSeen.get(item.seq) ?? w.now) >= BUSY_GRACE_MS
  })
}

// loom's own notes (a builder slot freed for this session's queued start), not the owner's actions.
const isLoomNote = (item: InboxItem): boolean => item.type === 'capacity.freed'

export function inboxPrompt(items: InboxItem[]): string {
  const owner = items.filter(item => !isMessage(item) && !isLoomNote(item))
  const notes = items.filter(isLoomNote)
  const messages = items.length - owner.length - notes.length
  const lines: string[] = notes.map(item => `loom: ${item.text}`)
  if (owner.length > 0) {
    const answered = owner.some(item => item.decisionId !== null)
    lines.push(
      'The owner acted in loom:',
      ...owner.map(item => `- ${item.text}`),
      answered ? 'Act on each; once an answered decision is dealt with, run `loom decide done <id>`.' : 'Act on each.',
    )
  }
  if (messages > 0) {
    lines.push(`${messages} loom message(s) arrived for this session; the prompt hook put them in this turn's context (\`loom room read\` shows them again).`)
  }
  return lines.join('\n')
}

// `loom run list --json`.
export function parseRuns(json: string): RunRow[] {
  return rows(json)
    .filter(row => str(row.id) !== '')
    .map(row => ({ id: str(row.id), kind: str(row.kind), state: str(row.exec_state), agentId: str(row.agent_id) || null }))
}

// The run a turn belongs to: the subagent's, else the session's live main run.
export function runFor(runs: RunRow[], agentId: string | undefined): string | undefined {
  if (agentId !== undefined) return runs.find(run => run.agentId === agentId)?.id
  return runs.find(run => run.kind === 'session' && !ENDED.has(run.state))?.id
}

// The work item an Agent prompt names on its `Work: CER-n` line.
export const workRef = (prompt: string): string | undefined => WORK_LINE.exec(prompt)?.[1]

// `loom usage add` for a turn: the four counts as the API reported them, kept apart, and the model.
export const usageArgs = (runId: string, u: TurnUsage): string[] => [
  'usage', 'add', '--run', runId,
  '--in', String(u.input_tokens),
  '--out', String(u.output_tokens),
  '--cache-read', String(u.cache_read_input_tokens),
  '--cache-write', String(u.cache_creation_input_tokens),
  ...(u.model ? ['--model', u.model] : []),
]

const sevenDay = (limits: readonly SessionRateLimit[]): SessionRateLimit | undefined =>
  limits.find(limit => limit.kind === 'seven_day')

type Loom = (args: readonly string[]) => Promise<ProcessRunResult>
type Engine = {
  bindRun: (agentId: string, workId: string, parentAgentId: string | undefined) => Promise<void>
  addUsage: (agentId: string | undefined, usage: TurnUsage) => Promise<void>
  after: (fn: () => Promise<unknown>) => void
}

export const register: Register = on => {
  let engine: Engine | undefined
  let timers: Timer[] = []
  let isInboxBusy = false
  let isTurnRunning = false
  let askWokeAt: number | undefined
  const firstSeen = new Map<number, number>()

  on('session.start', async ($, e, next) => {
    const soft = async <T,>(work: () => Promise<T>): Promise<T | undefined> => {
      try {
        return await work()
      } catch (error) {
        $.ui.log(`loom: ${error instanceof Error ? error.message : String(error)}`, { to: 'debug' })
        return undefined
      }
    }
    const root = (await soft(() => $.session.root())) ?? e.cwd
    let sessionId = (await soft(() => $.session.id())) ?? 'unknown'
    // A /resume or /clear inside the process moves it to another session id, and no session.start follows (a
    // reload keeps an unchanged module as loaded): each tick reads the id again, or it polls the old one forever.
    const followSession = async () => {
      const id = await soft(() => $.session.id())
      if (id === undefined || id === sessionId) return
      sessionId = id
      firstSeen.clear()
      askWokeAt = undefined
    }
    let hasLoom = true
    // LOOM_SESSION attributes the session's own calls to its main agent.
    const loom: Loom = async args => {
      const env = { ...LOOM_ENV, LOOM_SESSION: sessionId }
      const ran = await $.process.run([`${$.plugin.root}/hooks/loom.sh`, ...args], { cwd: root, env, timeoutMs: 10_000 })
      if (ran.exitCode === NO_LOOM) hasLoom = false
      return ran
    }

    const sessionRuns = async (): Promise<RunRow[]> => {
      const listed = await loom(['--json', 'run', 'list', '--session', sessionId, '--limit', '200'])
      return listed.exitCode === 0 ? parseRuns(listed.stdout) : []
    }

    const sentFor = async (change: (seqs: number[]) => number[]) => {
      const sent = ((await $.store.get('loomSent')) ?? {}) as Record<string, number[]>
      const kept = Object.entries({ ...sent, [sessionId]: change(sent[sessionId] ?? []).slice(-KEPT_SENT) }).slice(-KEPT_SESSIONS)
      await $.store.set('loomSent', Object.fromEntries(kept))
    }

    // Owner actions from loom, sent once as one prompt and acked once it entered; the seqs sent are kept so a
    // reload doesn't resend, and taken back if the prompt didn't enter.
    const deliverInbox = async () => {
      const listed = await loom(['--json', 'inbox', '--session', sessionId])
      if (listed.exitCode !== 0) return
      const now = await $.clock.now()
      const listedItems = parseInbox(listed.stdout)
      const listedSeqs = new Set(listedItems.map(item => item.seq))
      for (const seq of firstSeen.keys()) if (!listedSeqs.has(seq)) firstSeen.delete(seq)
      for (const item of listedItems) if (!firstSeen.has(item.seq)) firstSeen.set(item.seq, now)
      const waiting = wakeFor(listedItems, { sessionId, isBusy: isTurnRunning, firstSeen, now, askWokeAt })
      if (waiting.length === 0) return
      const sent = ((await $.store.get('loomSent')) ?? {}) as Record<string, number[]>
      const mine = new Set(sent[sessionId] ?? [])
      const fresh = waiting.filter(item => !mine.has(item.seq)).map(item => item.seq)
      if (fresh.length > 0) {
        await sentFor(seqs => [...seqs, ...fresh])
        const entered = await soft(() => $.prompt.submit({ text: inboxPrompt(waiting.filter(item => fresh.includes(item.seq))) }))
        if (entered === undefined || entered.drop !== undefined) {
          await sentFor(seqs => seqs.filter(seq => !fresh.includes(seq)))
          return
        }
        if (waiting.some(item => fresh.includes(item.seq) && isOwnSubagentAsk(item, sessionId))) askWokeAt = now
      }
      const owner = waiting.filter(item => !isMessage(item))
      if (owner.length > 0) await loom(['inbox', 'ack', ...owner.map(item => String(item.seq)), '--session', sessionId])
    }

    const syncInbox = async () => {
      if (!hasLoom || isInboxBusy) return
      isInboxBusy = true
      try {
        await followSession()
        await deliverInbox()
      } finally {
        isInboxBusy = false
      }
    }

    const sampleUsage = async () => {
      if (!hasLoom) return
      const week = sevenDay((await $.session.usage()).rateLimits)
      if (week === undefined) return
      await loom(['usage', 'sample', '--window', 'seven_day', '--pct', String(week.percentUsed), ...(week.resetsAt ? ['--resets-at', week.resetsAt] : [])])
    }

    engine = {
      bindRun: async (agentId, workId, parentAgentId) => {
        if (!hasLoom) return
        const parent = parentAgentId === undefined ? undefined : runFor(await sessionRuns(), parentAgentId)
        await loom(['run', 'bind', agentId, '--work', workId, ...(parent ? ['--parent', parent] : [])])
      },
      addUsage: async (agentId, usage) => {
        if (!hasLoom) return
        const runId = runFor(await sessionRuns(), agentId)
        if (runId) await loom(usageArgs(runId, usage))
      },
      after: fn => void $.clock.after(0, () => void soft(fn)),
    }

    for (const timer of timers) timer.cancel()
    timers = [
      $.clock.every(INBOX_POLL_MS, () => void soft(syncInbox)),
      $.clock.every(USAGE_POLL_MS, () => void soft(sampleUsage)),
    ]
    $.clock.after(0, () => void soft(sampleUsage))
    return next(e)
  })

  on('agent.spawn', async ($, e, next) => {
    const started = await next(e)
    const workId = workRef(e.prompt)
    const agentId = started.agentId
    const eng = engine
    if (workId && agentId && eng) eng.after(() => eng.bindRun(agentId, workId, e.parentAgentId))
    return started
  }).catch(($, e, next) => next(e))

  on('turn.start', async ($, e, next) => {
    if (e.agentId === undefined) isTurnRunning = true
    return next(e)
  }).catch(($, e, next) => next(e))

  on('turn.complete', async ($, e, next) => {
    if (e.agentId === undefined) isTurnRunning = false
    const done = await next(e)
    const eng = engine
    const usage = e.usage
    if (usage && eng) eng.after(() => eng.addUsage(e.agentId, usage))
    return done
  }).catch(($, e, next) => next(e))
}
