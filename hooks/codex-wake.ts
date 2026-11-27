// Wakes a Codex session for its loom mail and owner actions. Claude Code runs loom-session.ts inside the session;
// Codex has no such module, so this runs beside it instead, with that module's own wake rule and prompt. The
// SessionStart hook starts one per session (`node codex-wake.ts`, the hook's JSON on stdin); it submits through
// `codex queue`, which runs the prompt as the session's next turn, and ends with the session's Codex process.
import { spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { inboxPrompt, isMessage, isOwnSubagentAsk, parseInbox, safeId, wakeFor } from './loom-session.ts'

const POLL_MS = 1_500
const LOOM_TIMEOUT_MS = 10_000
const QUEUE_TIMEOUT_MS = 30_000
const MAX_HOPS = 8
const NO_LOOM = 127
const here = dirname(fileURLToPath(import.meta.url))

const ps = (pid: number): { ppid: number; comm: string } | undefined => {
  const out = spawnSync('ps', ['-o', 'ppid=,comm=', '-p', String(pid)], { encoding: 'utf8' })
  const m = /^\s*(\d+)\s+(.+?)\s*$/.exec(out.stdout ?? '')
  return m ? { ppid: Number(m[1]), comm: m[2] } : undefined
}

// The Codex process running the session: the nearest ancestor named `codex`, with its path as `ps` shows it.
function codexProcess(): { pid: number; bin: string } | undefined {
  let pid = process.ppid
  for (let hop = 0; hop < MAX_HOPS && pid > 1; hop++) {
    const p = ps(pid)
    if (!p) return undefined
    if (p.comm.split('/').pop() === 'codex') return { pid, bin: p.comm.includes('/') ? p.comm : 'codex' }
    pid = p.ppid
  }
  return undefined
}

const isAlive = (pid: number): boolean => {
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === 'EPERM'
  }
}

// One waker per session: its pid is kept in the plugin's data folder.
function start(): void {
  let input: Record<string, unknown> = {}
  try {
    input = JSON.parse(readFileSync(0, 'utf8')) as Record<string, unknown>
  } catch {
    return
  }
  const sessionId = safeId(typeof input.session_id === 'string' ? input.session_id : '')
  const codex = codexProcess()
  if (sessionId === null || codex === undefined) return
  const dir = process.env.PLUGIN_DATA || join(tmpdir(), 'loom-codex-wake')
  mkdirSync(dir, { recursive: true })
  const pidFile = join(dir, `wake-${sessionId}.pid`)
  if (existsSync(pidFile) && isAlive(Number(readFileSync(pidFile, 'utf8')))) return
  const args = [fileURLToPath(import.meta.url), 'watch', sessionId, String(codex.pid), codex.bin]
  const child = spawn(process.execPath, args, { detached: true, stdio: 'ignore' })
  writeFileSync(pidFile, String(child.pid))
  child.unref()
}

function watch(sessionId: string, codexPid: number, codexBin: string): void {
  const env = { ...process.env, LOOM_AGENT: '', LOOM_RUN: '', LOOM_ACTOR: '', LOOM_SESSION: sessionId }
  const loom = (args: string[]) =>
    spawnSync(join(here, 'loom.sh'), args, { env, encoding: 'utf8', timeout: LOOM_TIMEOUT_MS })
  const sent = new Set<number>()
  let askWokeAt: number | undefined
  const tick = () => {
    if (!isAlive(codexPid)) process.exit(0)
    const listed = loom(['--json', 'inbox', '--session', sessionId])
    if (listed.status === NO_LOOM) process.exit(0)
    if (listed.status !== 0) return
    const items = parseInbox(listed.stdout)
    for (const seq of sent) if (!items.some(item => item.seq === seq)) sent.delete(seq)
    const now = Date.now()
    // Idle as far as the rule goes: Codex holds a queued prompt until the running turn ends, and loom's prompt hook
    // drops one whose mail a tool call already showed.
    const waiting = wakeFor(items, { sessionId, isBusy: false, firstSeen: new Map(), now, askWokeAt })
    const fresh = waiting.filter(item => !sent.has(item.seq))
    if (fresh.length > 0) {
      const queued = spawnSync(codexBin, ['queue', '--thread', sessionId, '--message', inboxPrompt(fresh)], {
        stdio: 'ignore',
        timeout: QUEUE_TIMEOUT_MS,
      })
      if (queued.status !== 0) return
      for (const item of fresh) sent.add(item.seq)
      if (fresh.some(item => isOwnSubagentAsk(item, sessionId))) askWokeAt = now
    }
    const owner = waiting.filter(item => !isMessage(item))
    if (owner.length > 0) loom(['inbox', 'ack', ...owner.map(item => String(item.seq)), '--session', sessionId])
  }
  setInterval(tick, POLL_MS)
}

const [mode, sessionId, codexPid, codexBin] = process.argv.slice(2)
if (mode === 'watch' && sessionId && codexPid && codexBin) watch(sessionId, Number(codexPid), codexBin)
else start()
