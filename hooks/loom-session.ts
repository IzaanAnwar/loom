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
// After a turn ends on an API error, a resume prompt goes out this long later, doubling per failed try up to the cap;
// after a usage limit, once the limit's reset time has passed (plus the margin).
export const RESUME_FIRST_MS = 60_000
export const RESUME_MAX_MS = 30 * 60_000
const RESET_MARGIN_MS = 60_000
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
  // A message or answer for one of this session's subagents that isn't running: only the parent can resume it.
  stoppedAgent: string | null
  // The message (`M-n`) a room item is about.
  msgId: string | null
  // The work item (`ITEM-n`) it is about.
  workId: string | null
  // The wait (`W-n`) that fired or timed out.
  waitId: string | null
  // A message that needs no reply: it starts no turn.
  quiet: boolean
  // A room message the owner wrote on the board (LOOM-316): its id goes in the prompt, its text through the hook.
  fromOwner: boolean
}
export type RunRow = { id: string; kind: string; state: string; agentId: string | null }

const str = (v: unknown): string => (typeof v === 'string' ? v : '')
// A submitted prompt is fixed text and validated ids only: no title, question, comment, message body, name or
// subagent description from any source, however flattened. What the ids stand for reaches the turn through the
// prompt hook's context (loom's data, labelled as not instructions) or the `loom … show` command the prompt names.
export const safeId = (v: string): string | null => (/^[A-Za-z0-9_-]{1,80}$/.test(v) ? v : null)
const WORK_ID = /^[A-Z][A-Z0-9]*-\d+$/
const DECISION_ID = /^D-\d+$/
const MSG_ID = /^M-\d+$/
const WAIT_ID = /^W-\d+$/
const only = (v: string, shape: RegExp): string | null => (shape.test(v) ? v : null)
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
        forSubagent: str(data.to_agent) !== '',
        kind: str(data.kind) || 'fyi',
        fromSession: str(data.from_session) || null,
        fromAgent: str(data.from_agent) || null,
        decisionId: only(str(row.decision_id), DECISION_ID),
        stoppedAgent: safeId(str(row.stopped_agent)),
        msgId: only(str(data.msg), MSG_ID),
        workId: only(str(row.work_id), WORK_ID),
        waitId: only(str(data.wait), WAIT_ID),
        quiet: row.quiet === true,
        fromOwner: str(row.type) === 'msg.received' && str(data.via) === 'board' && !str(data.from_actor).includes(':'),
      }
    })
}

// Messages are read by the UserPromptSubmit hook (it adds them to the turn and marks them read), so the
// prompt only wakes the session for them.
export const isMessage = (item: InboxItem): boolean => item.type === 'msg.received'

export const isOwnSubagentAsk = (item: InboxItem, sessionId: string): boolean =>
  isMessage(item) && item.kind === 'request' && item.fromAgent !== null && item.fromSession === sessionId

export type WakeState = { sessionId: string; isBusy: boolean; firstSeen: Map<number, number>; now: number; askWokeAt: number | undefined }

// What wakes the main agent now: owner actions always; never a message that needs no reply (`quiet`), which its next
// turn reads; its own messages (not those for a subagent, which reach
// that subagent after its tool calls) when it is idle, or once one has waited past the grace while it is busy.
// From its own subagents only a request wakes it, at most once per ASK_WAKE_GAP_MS; their other mail waits for
// the parent's next tool call or prompt.
export function wakeFor(items: InboxItem[], w: WakeState): InboxItem[] {
  const isAskGap = w.askWokeAt !== undefined && w.now - w.askWokeAt < ASK_WAKE_GAP_MS
  return items.filter(item => {
    if (!isMessage(item)) return true
    if (item.quiet) return false
    if (item.forSubagent) return item.stoppedAgent !== null && !w.isBusy
    if (item.fromAgent !== null && item.fromSession === w.sessionId) return item.kind === 'request' && !w.isBusy && !isAskGap
    if (!w.isBusy) return true
    return w.now - (w.firstSeen.get(item.seq) ?? w.now) >= BUSY_GRACE_MS
  })
}

// loom's own notes (a builder slot freed for this session's queued start, a request still waiting for this
// session's reply, a wait the session armed that ended), not the owner's actions.
// A question reworded by another session is loom's note too: it is still open, so nothing is the owner's to act on.
const LOOM_NOTES = new Set(['capacity.freed', 'msg.chased', 'decision.reworded', 'wait.fire', 'wait.timeout'])
const isLoomNote = (item: InboxItem): boolean => LOOM_NOTES.has(item.type)

const resumeLine = (agentId: string, what: string): string =>
  `- ${what} (agent ${agentId}): SendMessage to "${agentId}" with "continue where you stopped"`

const noteLine = (item: InboxItem): string => {
  if (item.type === 'decision.reworded') {
    const d = item.decisionId ?? 'a question you asked'
    return `loom: ${d} was reworded by another session; it is still open: \`loom decide show ${d}\``
  }
  if (item.type === 'wait.fire' || item.type === 'wait.timeout') {
    const how = item.type === 'wait.fire' ? 'fired' : 'reached its deadline first'
    if (item.waitId === null) return `loom: a wait you armed ${how}. \`loom wait list\` shows the ones still armed.`
    return `loom: ${item.waitId} ${how}. \`loom wait show ${item.waitId}\` says what it found and what you said you would do next.`
  }
  if (item.type === 'capacity.freed') {
    return `loom: a builder slot is free and your queued start${item.workId ? ` for ${item.workId}` : ''} is next. Spawn that builder again now.`
  }
  const id = item.msgId ?? 'a request'
  return `loom: ${id} is still waiting for your reply. \`loom room show ${id}\` shows it; answer with \`loom room reply --to ${id} "..."\`, or say you can't.`
}

// One owner action as fixed words around its ids.
const DECISION_WORDS: Record<string, string> = {
  'decision.answered': 'is answered',
  'decision.shared': 'is answered (you asked it too)',
  'decision.done': 'was marked done',
  'decision.dropped': 'was dropped',
}
const WORK_WORDS: Record<string, string> = {
  'work.created': 'was created',
  'work.commented': 'has a new comment',
  'work.moved': 'was moved',
  'work.edited': 'was edited',
  'work.blocked': 'was blocked',
  'work.cancelled': 'was cancelled',
  'work.planned': 'was planned',
  'work.handoff': 'has a new handoff note',
  'run.ended': 'left the queue: spawn its builder again if it is still wanted',
}
export function ownerLine(item: InboxItem): string {
  const d = item.decisionId
  if (d && DECISION_WORDS[item.type]) return `- ${d} ${DECISION_WORDS[item.type]}: \`loom decide show ${d}\``
  const w = item.workId
  if (w) return `- ${w} ${WORK_WORDS[item.type] ?? 'changed'}: \`loom work show ${w}\``
  if (d) return `- ${d} changed: \`loom decide show ${d}\``
  return `- something changed in loom (#${item.seq}): \`loom inbox\``
}

export function inboxPrompt(items: InboxItem[]): string {
  const forStopped = items.filter(item => item.stoppedAgent !== null && item.stoppedAgent !== undefined)
  const rest = items.filter(item => !forStopped.includes(item))
  const owner = rest.filter(item => !isMessage(item) && !isLoomNote(item))
  const notes = rest.filter(isLoomNote)
  const mail = rest.filter(item => isMessage(item) && !item.forSubagent)
  const messages = mail.length
  const fromOwner = mail.filter(item => item.fromOwner && item.msgId !== null).map(item => item.msgId!)
  const lines: string[] = notes.map(noteLine)
  if (owner.length > 0) {
    const answered = owner.some(item => item.decisionId !== null && (item.type === 'decision.answered' || item.type === 'decision.shared'))
    lines.push(
      'The owner acted in loom:',
      ...owner.map(ownerLine),
      answered ? 'Act on each; once an answered decision is dealt with, run `loom decide done <id>`.' : 'Act on each.',
    )
  }
  if (fromOwner.length > 0) {
    lines.push(`loom: the owner wrote to you on the board: ${fromOwner.join(', ')}. Their words are in this turn's context; answer on their desk with \`loom desk say "..."\`.`)
  }
  if (messages > 0) {
    lines.push(`${messages} loom message(s) arrived for this session; the prompt hook put them in this turn's context (\`loom room read\` shows them again). Answer each request with \`loom room reply --to M-n "..."\`, or say there why you can't.`)
  }
  if (forStopped.length > 0) {
    const byAgent = new Map<string, string[]>()
    for (const item of forStopped) {
      const ref = item.msgId ?? item.decisionId ?? `#${item.seq}`
      byAgent.set(item.stoppedAgent!, [...(byAgent.get(item.stoppedAgent!) ?? []), ref])
    }
    lines.push(
      'loom: there is mail for your subagents that aren\'t running; only you can resume them (each reads it after its first tool call):',
      ...[...byAgent].map(([agent, refs]) => resumeLine(agent, refs.join(', '))),
    )
  }
  return lines.join('\n')
}

export type StoppedAgent = { agentId: string }
export type Resume = { cause: 'usage' | 'api'; agents: StoppedAgent[] }

// The prompt that restarts a session whose turn (or subagents) ended on an API or usage error.
export function resumePrompt(r: Resume): string {
  const lines = [
    r.cause === 'usage'
      ? 'loom: usage is back, continue where you stopped.'
      : 'loom: your last turn ended on an API error; it may have passed, so continue where you stopped.',
  ]
  if (r.agents.length > 0) {
    lines.push('These subagents stopped on an error; resume each with SendMessage:', ...r.agents.map(a => resumeLine(a.agentId, 'subagent')))
  }
  return lines.join('\n')
}

export const resumeDelay = (tries: number): number => Math.min(RESUME_FIRST_MS * 2 ** tries, RESUME_MAX_MS)

// The latest reset among windows used up now: a resume prompt before it would hit the same limit.
export function limitedUntil(limits: readonly SessionRateLimit[], now: number): number | undefined {
  const resets = limits
    .filter(limit => limit.percentUsed >= 100 && limit.resetsAt !== undefined)
    .map(limit => Date.parse(limit.resetsAt!))
    .filter(t => Number.isFinite(t) && t > now)
  return resets.length > 0 ? Math.max(...resets) : undefined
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

// The work item an Agent prompt names on its `Work: ITEM-n` line.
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

const SAMPLED = new Set(['five_hour', 'seven_day'])

type Loom = (args: readonly string[]) => Promise<ProcessRunResult>
type Engine = {
  bindRun: (agentId: string, workId: string, parentAgentId: string | undefined) => Promise<void>
  turnEnded: (agentId: string | undefined, reason: 'answer' | 'aborted' | 'refusal' | 'error') => Promise<void>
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
  // The main loop's last turn ended on an error: when the next resume prompt may go, and how many went already.
  let stopped: { tries: number; nextAt: number } | undefined
  // Subagents whose last turn ended on an error, until one of their turns ends well: each keeps its own tries and
  // deadline across failed resumes; `told` once a prompt named it since its last failure.
  const stoppedAgents = new Map<string, { tries: number; nextAt: number; running: boolean; told: boolean }>()
  // A used-up window was seen since the last resume prompt: the next one says usage is back.
  let sawLimit = false
  let isResumeBusy = false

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
      stopped = undefined
      stoppedAgents.clear()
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
      for (const limit of (await $.session.usage()).rateLimits.filter(l => SAMPLED.has(l.kind))) {
        await loom(['usage', 'sample', '--window', limit.kind, '--pct', String(limit.percentUsed), ...(limit.resetsAt ? ['--resets-at', limit.resetsAt] : [])])
      }
    }

    // A turn that ended on an API or usage error leaves the session idle with nobody to prompt it: once the limit
    // has reset, or after the backoff, a resume prompt goes in, naming the subagents that stopped the same way.
    // Attempts never overlap, and whether one is still due is checked again right before it submits.
    // Each subagent is named only once its own deadline passed, also in a prompt that resumes the session.
    const dueAgents = (now: number) => [...stoppedAgents.entries()].filter(([, a]) => !a.running && !a.told && now >= a.nextAt)
    const isDue = (now: number) => !isTurnRunning && (stopped !== undefined ? now >= stopped.nextAt : dueAgents(now).length > 0)
    const defer = (until: number) => {
      if (stopped !== undefined) stopped.nextAt = Math.max(stopped.nextAt, until)
      for (const [, a] of stoppedAgents) if (!a.running && !a.told) a.nextAt = Math.max(a.nextAt, until)
    }
    // A session the process moved to since (a /resume) gets no resume prompt: its error was another session's,
    // and loom holds a resumed session until its person prompts it.
    const tryResume = async () => {
      await followSession()
      const sid = sessionId
      if (!isDue(await $.clock.now())) return
      const usage = await soft(() => $.session.usage())
      const now = await $.clock.now()
      // Unknown availability, or a used-up window (with or without its reset time): not yet.
      if (usage === undefined) return defer(now + RESUME_FIRST_MS)
      if (usage.rateLimits.some(limit => limit.percentUsed >= 100)) {
        sawLimit = true
        const until = limitedUntil(usage.rateLimits, now)
        return defer(until !== undefined ? until + RESET_MARGIN_MS : now + RESUME_FIRST_MS)
      }
      if (sessionId !== sid || !isDue(now)) return
      const agents = dueAgents(now)
      const text = resumePrompt({ cause: sawLimit ? 'usage' : 'api', agents: agents.map(([agentId]) => ({ agentId })) })
      const entered = await soft(() => $.prompt.submit({ text }))
      if (entered === undefined || entered.drop !== undefined) return
      sawLimit = false
      for (const [, a] of agents) Object.assign(a, { told: true, tries: a.tries + 1 })
      if (stopped !== undefined) {
        stopped.tries += 1
        stopped.nextAt = now + resumeDelay(stopped.tries)
      }
    }
    const resume = async () => {
      if (isResumeBusy) return
      isResumeBusy = true
      try {
        await tryResume()
      } finally {
        isResumeBusy = false
      }
    }

    engine = {
      bindRun: async (agentId, workId, parentAgentId) => {
        if (!hasLoom) return
        const parent = parentAgentId === undefined ? undefined : runFor(await sessionRuns(), parentAgentId)
        await loom(['run', 'bind', agentId, '--work', workId, ...(parent ? ['--parent', parent] : [])])
      },
      // An interrupted turn is the owner's: it cancels any automatic recovery, of the session or of that subagent.
      turnEnded: async (agentId, reason) => {
        const now = await $.clock.now()
        if (agentId === undefined) {
          const tries = stopped?.tries ?? 0
          stopped = reason === 'error' ? { tries, nextAt: now + resumeDelay(tries) } : undefined
          if (reason === 'aborted') stoppedAgents.clear()
          return
        }
        if (reason !== 'error' || safeId(agentId) === null) {
          stoppedAgents.delete(agentId)
          return
        }
        const was = stoppedAgents.get(agentId)
        const tries = was?.tries ?? 0
        stoppedAgents.set(agentId, { tries, nextAt: now + resumeDelay(tries), running: false, told: false })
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
      $.clock.every(INBOX_POLL_MS, () => void soft(resume)),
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
    else {
      const a = stoppedAgents.get(e.agentId)
      if (a) a.running = true
    }
    return next(e)
  }).catch(($, e, next) => next(e))

  on('turn.complete', async ($, e, next) => {
    if (e.agentId === undefined) isTurnRunning = false
    const done = await next(e)
    const eng = engine
    const usage = e.usage
    if (eng) await eng.turnEnded(e.agentId, e.reason)
    if (usage && eng) eng.after(() => eng.addUsage(e.agentId, usage))
    return done
  }).catch(($, e, next) => next(e))
}
