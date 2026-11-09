<script lang="ts">
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { ui } from '../../lib/ui.svelte';
  import type { WorkCard } from '../../lib/types';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import PriorityIcon from '../../lib/icons/PriorityIcon.svelte';
  import Icon from '../../lib/icons/Icon.svelte';

  let { limit = 5 }: { limit?: number } = $props();
  const STALE_MS = 3 * 86_400_000;

  /** The first reason it is blocked that isn't a gate waiting on review. */
  function blockedBy(c: WorkCard): string {
    for (const b of c.blocked_reasons) {
      if (b.kind === 'dep') return `waits on ${b.work_id}`;
      if (b.kind === 'after') return `after ${b.work_id} merges`;
      if (b.kind === 'note') return b.text.length > 48 ? `${b.text.slice(0, 47)}…` : b.text;
    }
    return 'gate open';
  }

  /** Why an open item is at risk, worst first; none when it is fine. */
  function risks(c: WorkCard, now: number): { word: string; tone: 'critical' | 'warning' }[] {
    const out: { word: string; tone: 'critical' | 'warning' }[] = [];
    const lost = (c.exec_summary.counts.lost ?? 0) + (c.exec_summary.counts.interrupted ?? 0);
    if (lost) out.push({ word: `${lost} stopped ${lost === 1 ? 'agent' : 'agents'}`, tone: 'critical' });
    if (c.prs.some((p) => p.ci === 'failure' && (p.state === 'open' || p.state === 'draft'))) out.push({ word: 'CI failing', tone: 'critical' });
    if (c.blocked_reasons.length > c.gates_waiting) out.push({ word: `blocked: ${blockedBy(c)}`, tone: 'critical' });
    if (c.decisions_open > c.gates_waiting) out.push({ word: 'waiting on you', tone: 'warning' });
    if (c.gates_waiting) out.push({ word: 'Waiting on review', tone: 'warning' });
    if (c.prs.some((p) => p.review === 'changes_requested' && p.state === 'open')) out.push({ word: 'changes requested', tone: 'warning' });
    const acted = c.acted_at ?? c.stage_since ?? c.state_since;
    if (!['planned', 'qa_verified', 'in_prod', 'cancelled'].includes(c.stage) && acted && now - Date.parse(acted) > STALE_MS)
      out.push({ word: `stale ${ago(acted, now)}`, tone: 'warning' });
    if (c.frozen) out.push({ word: 'imported, nothing since', tone: 'warning' });
    if (c.unverified) out.push({ word: 'in prod, not QA verified', tone: 'warning' });
    if (c.risk === 'high' || c.risk === 'critical') out.push({ word: `${c.risk} risk`, tone: 'warning' });
    return out;
  }

  const rows = $derived(
    live
      .cards()
      .filter((c) => c.state !== 'done' && c.state !== 'cancelled')
      .map((c) => ({ c, r: risks(c, clock.now) }))
      .filter((x) => x.r.length)
      .sort((a, b) => Number(b.r[0].tone === 'critical') - Number(a.r[0].tone === 'critical') || b.r.length - a.r.length),
  );
</script>

<section class="block at-risk" aria-labelledby="risk-h">
  <header>
    <h2 id="risk-h" title="Blocked, failing CI, waiting on you or on review, untouched for 3 days, in prod unverified, stopped agents, high risk">Needs attention</h2>
    {#if rows.length}<span class="count">{rows.length}</span>{/if}
  </header>
  {#if rows.length}
    <ul>
      {#each rows.slice(0, limit) as { c, r } (c.id)}
        <li>
          <button class="row" onclick={() => ui.openPeek(c.id)}>
            <PriorityIcon priority={c.priority} />
            <span class="id">{c.id}</span>
            <StatusIcon state={c.state} />
            <span class="title">{c.title}</span>
            <span class="why">
              {#each r as x (x.word)}<span class="chip {x.tone}">{#if x.tone === 'critical'}<Icon name="block" size={11} />{/if}{x.word}</span>{/each}
            </span>
          </button>
        </li>
      {/each}
    </ul>
    {#if rows.length > limit}
      <p class="more muted">
        {#each Object.entries(rows.slice(limit).reduce((m, x) => ({ ...m, [x.r[0].word.replace(/ \d+[a-z]* ago$/, '')]: (m[x.r[0].word.replace(/ \d+[a-z]* ago$/, '')] ?? 0) + 1 }), {} as Record<string, number>)) as [word, n] (word)}
          <span class="fold">{n} more: {word}</span>
        {/each}
      </p>
    {/if}
  {:else}
    <p class="empty">Nothing at risk. Blocked items, failing checks and lost agents show up here.</p>
  {/if}
</section>

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .row {
    all: unset;
    box-sizing: border-box;
    display: flex;
    align-items: center;
    gap: var(--s2);
    width: 100%;
    min-height: var(--row);
    padding: 0 var(--s2);
    border-radius: var(--radius);
    cursor: pointer;
    transition: background var(--fast) var(--ease);
  }
  .row:hover {
    background: var(--surface-hover);
  }
  .row:focus-visible {
    outline: 2px solid var(--accent);
  }
  .id {
    width: 52px;
    flex: none;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: 500;
  }
  .why {
    display: flex;
    flex: 0 1 auto;
    min-width: 0;
    gap: 4px;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  ul {
    min-width: 0;
  }
  @media (max-width: 720px) {
    .row {
      flex-wrap: wrap;
      padding: var(--s1) var(--s2);
    }
    .why {
      justify-content: flex-start;
      width: 100%;
    }
  }
  .empty {
    margin: 0;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .more {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 16px;
    margin: 0;
    font-size: var(--text-sm);
  }
</style>
