// loom's real town core behind the page's `room` handler, in place of the fake: loom-ffi's `town_core` example on a
// stand-in loom home with 200 residents, driven over JSON lines. Each page call goes to the core as the Mac app
// sends it and the answer comes back through `window.loomRoom.reply`. `wake()` follows the app: it reads loom's
// change poll and runs the page's wake only when a page should read again.
import type { Page } from '@playwright/test';
import { spawn, type ChildProcess } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import type { TownDelta } from '../src/town/types';
import type { BridgeReply } from '../src/transport';

/** The built example: `cargo build -p loom-ffi --example town_core` (`OFFICE_TOWN_CORE` names another build). */
export const DRIVER =
  process.env.OFFICE_TOWN_CORE ?? join(process.env.CARGO_TARGET_DIR ?? new URL('../../../loom/target', import.meta.url).pathname, 'debug/examples/town_core');

export type PokeKind = 'status' | 'helper_end' | 'repo_leave' | 'ship';

export interface Poked {
  resident?: string;
  district?: string;
  status?: string;
  work?: string;
}

interface Answer {
  id?: number;
  ok?: unknown;
  error?: { message?: string } | string;
  ready?: boolean;
}

interface ChangePage {
  next_seq: number;
  changed: boolean;
  has_more: boolean;
  has_facts: boolean;
}

interface PageCall {
  id: number;
  op: string;
  args: Record<string, unknown>;
}

/** One page call as the core saw it. */
export interface Logged {
  op: string;
  at: number;
  answeredAt?: number;
  /** For `town.next`: the kinds of op in its answer (`opKinds`), `resync` for a whole snapshot. */
  ops?: string[];
  /** For `town.next`: the free disk figure its summary moved to, when it moved. */
  disk?: number | null;
}

const READY_MS = 120_000;

function message(e: Answer['error']): string {
  if (typeof e === 'string') return e;
  return e?.message ?? JSON.stringify(e);
}

/** A delta's ops by kind; a summary op names the fields it moved (`sum:need_you,disk_free_gb`). */
function opKinds(d: TownDelta): string[] {
  if (d.resync) return ['resync'];
  return d.ops.map((o) => (o.op === 'sum' ? `sum:${Object.keys(o.s).join(',')}` : o.op));
}

/** The example process and its JSON lines. */
class Driver {
  private next = 1;
  private readonly waiting = new Map<number, (a: Answer) => void>();
  private readonly stderr: string[] = [];
  readonly ready: Promise<void>;

  constructor(private readonly proc: ChildProcess) {
    let started: () => void = () => {};
    let failed: (e: Error) => void = () => {};
    this.ready = new Promise<void>((resolve, reject) => ((started = resolve), (failed = reject)));
    const timer = setTimeout(() => failed(new Error(`town_core was not ready in ${READY_MS} ms: ${this.stderr.join('')}`)), READY_MS);
    proc.stderr!.on('data', (d) => this.stderr.push(String(d)));
    proc.on('exit', (code) => {
      clearTimeout(timer);
      failed(new Error(`town_core exited (${code}): ${this.stderr.join('')}`));
      for (const w of this.waiting.values()) w({ error: `town_core exited (${code})` });
      this.waiting.clear();
    });
    createInterface({ input: proc.stdout! }).on('line', (line) => {
      const a = JSON.parse(line) as Answer;
      if (a.ready) {
        clearTimeout(timer);
        return started();
      }
      const w = this.waiting.get(a.id!);
      this.waiting.delete(a.id!);
      w?.(a);
    });
  }

  ask(req: Record<string, unknown>): Promise<Answer> {
    const id = this.next++;
    return new Promise((resolve) => {
      this.waiting.set(id, resolve);
      this.proc.stdin!.write(`${JSON.stringify({ id, ...req })}\n`);
    });
  }

  async value<T>(req: Record<string, unknown>): Promise<T> {
    const a = await this.ask(req);
    if (a.error !== undefined) throw new Error(message(a.error));
    return a.ok as T;
  }

  /** Ends its input and waits for it to exit. */
  stop(): Promise<void> {
    if (this.proc.exitCode !== null) return Promise.resolve();
    const gone = new Promise<void>((r) => this.proc.once('exit', () => r()));
    this.proc.stdin!.end();
    return Promise.race([gone, new Promise<void>((r) => setTimeout(r, 10_000))]);
  }
}

/** The app's environment, not an agent's: loom reads no session or agent from it. */
function appEnv(): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const [k, v] of Object.entries(process.env)) if (!/^(LOOM_|CLAUDE|CODEX)/.test(k)) env[k] = v;
  return env;
}

export class RealCore {
  /** Page calls by op. */
  readonly calls: Record<string, number> = {};
  /** Every page call in order, with when it came and when it was answered. */
  readonly log: Logged[] = [];
  /** The most page calls waiting on the core at once, by op. */
  readonly maxInFlight: Record<string, number> = {};
  private readonly inFlight: Record<string, number> = {};
  private cursor = -1;
  private page: Page | null = null;
  /** Holds each `town.next` answer this long, to see whether the page waits for one before the next. */
  holdNextMs = 0;

  private constructor(
    private readonly driver: Driver,
    private readonly dir: string,
  ) {}

  /** Seeds a stand-in loom home and opens the core on it. A `quiet` town has no asks and no blocks, so only its
   *  clock changes with the minute. */
  static async start(opts: { quiet?: boolean } = {}): Promise<RealCore> {
    if (!existsSync(DRIVER)) throw new Error(`build the town core first: cargo build -p loom-ffi --example town_core (looked for ${DRIVER})`);
    const dir = mkdtempSync(join(tmpdir(), 'loom-town-core-'));
    const args = [join(dir, 'home'), ...(opts.quiet ? ['--quiet'] : [])];
    const proc = spawn(DRIVER, args, { stdio: ['pipe', 'pipe', 'pipe'], env: appEnv() });
    const core = new RealCore(new Driver(proc), dir);
    await core.driver.ready;
    core.cursor = (await core.changes(-1)).next_seq;
    return core;
  }

  /** Puts the core behind the page's `room` handler; call before the page loads. */
  async attach(page: Page) {
    this.page = page;
    await page.exposeBinding('townCorePost', (_source, call: PageCall) => void this.fromPage(call));
    await page.addInitScript(() => {
      const w = window as unknown as { webkit: unknown; townCorePost(m: unknown): Promise<void> };
      w.webkit = { messageHandlers: { room: { postMessage: (m: unknown) => void w.townCorePost(m) } } };
    });
  }

  private async fromPage(call: PageCall) {
    this.calls[call.op] = (this.calls[call.op] ?? 0) + 1;
    // the app shows the conversation and answers nothing
    if (call.op === 'room.open') return;
    const entry: Logged = { op: call.op, at: Date.now() };
    this.log.push(entry);
    this.inFlight[call.op] = (this.inFlight[call.op] ?? 0) + 1;
    this.maxInFlight[call.op] = Math.max(this.maxInFlight[call.op] ?? 0, this.inFlight[call.op]);
    let reply: BridgeReply;
    // the app keeps the town's settings itself; loom's core never sees them
    if (call.op === 'town.prefs.set') reply = { id: call.id, ok: true, value: { kept: true } };
    else {
      const a = await this.driver.ask({ call: call.op, args: call.args ?? {} });
      reply = a.error !== undefined ? { id: call.id, ok: false, error: message(a.error) } : { id: call.id, ok: true, value: a.ok };
    }
    if (call.op === 'town.next' && reply.ok) {
      const d = reply.value as TownDelta;
      entry.ops = opKinds(d);
      const sum = d.ops?.find((o) => o.op === 'sum');
      if (sum && sum.op === 'sum' && 'disk_free_gb' in sum.s) entry.disk = sum.s.disk_free_gb ?? null;
    }
    if (call.op === 'town.next' && this.holdNextMs) await new Promise((r) => setTimeout(r, this.holdNextMs));
    this.inFlight[call.op]--;
    entry.answeredAt = Date.now();
    await this.page?.evaluate((r) => (window as unknown as { loomRoom?: { reply(r: unknown): void } }).loomRoom?.reply(r), reply).catch(() => {});
  }

  /** A call to the core from the test, not counted as the page's. */
  call<T>(op: string, args: Record<string, unknown> = {}): Promise<T> {
    return this.driver.value<T>({ call: op, args });
  }

  /** One real change, written through loom's ops. */
  poke(kind: PokeKind): Promise<Poked> {
    return this.driver.value<Poked>({ poke: kind });
  }

  private changes(after: number): Promise<ChangePage> {
    return this.driver.value<ChangePage>({ changes: after });
  }

  /** What the app does on its poll: reads every page of changes and wakes the page only when one of them changes
   *  what a page shows (the app's `refreshCount` moves only then). Says whether it woke the page. */
  async wake(): Promise<boolean> {
    let facts = false;
    for (;;) {
      const p = await this.changes(this.cursor);
      this.cursor = p.next_seq;
      facts ||= p.has_facts;
      if (!p.has_more) break;
    }
    if (facts) await this.wakePage();
    return facts;
  }

  /** The app's `window.loomRoom.wake()`, whatever loom's poll says. */
  wakePage() {
    return this.page!.evaluate(() => (window as unknown as { loomRoom?: { wake(): void } }).loomRoom?.wake());
  }

  /** Times of the page's calls of `op` since `from`. */
  times(op: string, from = 0): number[] {
    return this.log.filter((l) => l.op === op && l.at >= from).map((l) => l.at);
  }

  async close() {
    this.page = null;
    await this.driver.stop();
    rmSync(this.dir, { recursive: true, force: true });
  }
}
