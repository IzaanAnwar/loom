<script lang="ts">
  import Meter from '../../lib/charts/Meter.svelte';
  import DataTable from '../../lib/table/DataTable.svelte';
  import type { Column } from '../../lib/table/column';
  import IdRef from '../../lib/IdRef.svelte';
  import { compact } from '../../lib/charts/scale';
  import type { AgentRow } from '../../lib/types';
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago, safeUrl } from '../../lib/format';
  import { link } from '../../lib/router.svelte';
  import { live } from '../../lib/live.svelte';
  import { throttle } from '../../lib/throttle';
  import CapacityStrip from '../board/CapacityStrip.svelte';
  import type { Coord, HoldView, Overlap, OverlapSide } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import { bytes, repoName } from '../home/words';

  /** What sessions share (LOOM-200): the machine, the builder queue, file overlaps across open branches, topics,
   *  reservations and long-lived processes. Everything here retires on its own. */
  let data = $state<Coord | null>(null);
  let error = $state<string | null>(null);

  async function load() {
    try {
      data = await api.coord();
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  onMount(() => {
    void live.start();
    void load();
    const every = setInterval(() => void load(), 30_000);
    return () => clearInterval(every);
  });
  const later = throttle(() => void load(), 2000);
  const WATCHED = ['hold.', 'overlap.', 'run.', 'capacity.', 'lock.'];
  $effect(() => {
    const e = live.lastEvent;
    if (e && WATCHED.some((w) => e.type.startsWith(w))) later();
  });

  function eta(s: number | null): string {
    if (s === null) return 'no ETA yet';
    if (s < 60) return 'under a minute';
    if (s < 3600) return `about ${Math.ceil(s / 60)} min`;
    return `about ${Math.floor(s / 3600)}h${String(Math.floor((s % 3600) / 60)).padStart(2, '0')}`;
  }

  function side(s: OverlapSide): string {
    return [s.pr_label ?? s.branch, s.holder].filter(Boolean).join(' · ');
  }

  function reservation(h: HoldView): string {
    if (h.kind === 'migration') return `${h.label ?? h.value} in ${h.repo ? repoName(h.repo) : '?'}`;
    return `:${h.value}${h.label ? ` ${h.label}` : ''}`;
  }

  function conflictText(o: Overlap): string {
    switch (o.conflict) {
      case 'merge':
        return 'conflicts';
      case 'migration':
        return `migration ${(o.migrations ?? []).join(', ')} taken twice`;
      case 'clean':
        return 'merges cleanly';
      default:
        return 'not checked';
    }
  }
  const sessions = $derived(data ? data.overlaps.filter((o) => o.a.session_id || o.b.session_id) : []);
  const people = $derived(data ? data.overlaps.filter((o) => !o.a.session_id && !o.b.session_id) : []);

  /** Builders against their limit, or alone while nothing limits them. */
  const limited = (n: number, limit: number | null) => (limit === null ? `${n}` : `${n}/${limit}`);
  const sub = $derived(
    data
      ? `builders ${limited(data.builders, data.builders_limit)} · ${data.queue.length} queued · ${data.overlaps.length} overlaps · ${data.topics.length} topics`
      : undefined,
  );
  /** LOOM-582: live runs for the table, and processes grouped by the session that holds them. */
  const runs = $derived(live.agents.filter((r) => ['running', 'awaiting_owner', 'queued', 'validating', 'stalled'].includes(r.exec_state)));
  const groups = $derived.by(() => {
    const by: Record<string, NonNullable<typeof data>['processes']> = {};
    for (const p of data?.processes ?? []) {
      const k = p.holder ?? 'No session';
      by[k] = [...(by[k] ?? []), p];
    }
    return Object.entries(by);
  });
</script>

{#snippet list(rows: Overlap[])}
  <ul class="rows">
    {#each rows as o (`${o.repo}:${o.a.branch}:${o.b.branch}`)}
      <li class="overlap">
        <span class="repo mono">{repoName(o.repo)}</span>
        <span class="pair">{side(o.a)} <span class="muted">and</span> {side(o.b)}</span>
        <span class="files mono" title={o.files.join('\n')}>{o.files.slice(0, 2).join(', ')}{o.files.length > 2 ? ` +${o.files.length - 2}` : ''}</span>
        <span class="muted" data-conflict={o.conflict ?? 'unchecked'}>{conflictText(o)}</span>
      </li>
    {/each}
  </ul>
{/snippet}

{#snippet whoCell(r: AgentRow)}<span class="one" title={r.name ?? r.session_name ?? ''}>{r.name ?? r.session_name ?? r.session_id ?? r.id}</span>{/snippet}
{#snippet stateCell(r: AgentRow)}<span class="st {r.exec_state}">{r.exec_state.replace(/_/g, ' ')}</span>{/snippet}
{#snippet itemCell(r: AgentRow)}{#if r.work}<IdRef id={r.work.id} title={r.work.title} />{:else}<span class="muted">none</span>{/if}{/snippet}

<main>
  <PageHeader title="Coordination" icon="group" {sub}></PageHeader>
  {#if live.board}<CapacityStrip capacity={live.board.capacity} />{/if}
  <div class="page">
    {#if error}
      <p class="error" role="alert">Couldn't load coordination: {error}</p>
    {:else if !data}
      <p class="muted">Loading…</p>
    {:else}
      <div class="col">
      <section aria-labelledby="machine">
        <h2 id="machine">Machine</h2>
        <p class="lead" data-health={data.health.ok ? 'ok' : 'wait'}>
          <span class="mark {data.health.ok ? 'ok' : 'critical'}" aria-hidden="true"></span>
          {data.health.ok ? 'Heavy runs can start.' : `Heavy runs wait: ${data.health.why}.`}
          <span class="muted"><code>loom lock run heavy</code> waits up to {data.guard.wait} for room.</span>
        </p>
        <div class="gauges" data-gauges>
          {#if data.builders_limit !== null}
            <Meter label="Builders" used={data.builders} limit={data.builders_limit} full={data.builders_full} />
          {:else}
            <p class="muted" data-builders="unlimited">{data.builders} builders · no ceiling set and no build measured yet, so the machine's room decides once one is.</p>
          {/if}
        </div>
        {#if data.machine_waits?.length}
          <ul class="checks" data-machine-waits>
            {#each data.machine_waits as w (w.pid + '@' + w.host)}
              <li class="bad">
                <span class="name">waits</span>
                <span class="mono">{w.command}: {w.why}</span>
                <span class="state">{ago(w.since, clock.now)}</span>
              </li>
            {/each}
          </ul>
        {/if}
        <ul class="checks">
          {#each data.health.checks as c (c.name)}
            <li class:bad={!c.ok}>
              <span class="name">{c.name}</span>
              <span class="mono">{c.text}</span>
              <span class="state">{c.ok ? 'ok' : 'over'}</span>
            </li>
          {/each}
        </ul>
      </section>

      <section aria-labelledby="qa-slot">
        <h2 id="qa-slot">QA slot</h2>
        {#if !data.qa}
          <p class="lead" data-qa="free"><span class="mark ok" aria-hidden="true"></span> Free. <span class="muted"><code>loom qa borrow &lt;pr&gt; --for 45m</code> takes it to run a PR's E2E before merge.</span></p>
        {:else}
          <p class="lead" data-qa={data.qa.pr ? 'lent' : 'held'}>
            <span class="mark critical" aria-hidden="true"></span>
            {#if data.qa.pr_label}
              Lent to <a class="mono" href={safeUrl(data.qa.pr)} target="_blank" rel="noopener noreferrer">{data.qa.pr_label}</a>
            {:else}
              Held for <span class="mono">{data.qa.command ?? 'a QA deploy'}</span>
            {/if}
            by {#if data.qa.session_id}<a href="/sessions/{data.qa.session_id}" onclick={link}>{data.qa.session_name ?? data.qa.session_id.slice(0, 8)}</a>{:else}the owner{/if}
            <span class="muted">· since {ago(data.qa.acquired_at, clock.now)} · frees by {new Date(data.qa.lease_until).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</span>
          </p>
        {/if}
      </section>

      <section aria-labelledby="queue">
        <h2 id="queue">Builder queue <span class="count">{limited(data.builders, data.builders_limit)} running</span></h2>
        {#if data.queue.length === 0}
          <p class="muted empty">Nothing waits. A builder over the limit is queued here with its place and ETA; reviewers, research and QA never count.</p>
        {:else}
          <ol class="rows">
            {#each data.queue as q (q.run_id)}
              <li>
                <span class="pos mono">{q.position}</span>
                {#if q.work_id}<a href="/work/{q.work_id}" onclick={link} class="mono">{q.work_id}</a>{/if}
                <span>{q.session ?? 'unknown session'}</span>
                <span class="muted">queued {ago(q.since, clock.now)} · slot {eta(q.eta_secs)}</span>
              </li>
            {/each}
          </ol>
        {/if}
        {#if data.typical_builder_secs}
          <p class="muted note">A builder run takes {eta(data.typical_builder_secs).replace('about ', '')} typically (median of the last 30 days).</p>
        {/if}
      </section>

      </div>
      <div class="col">
      <section aria-labelledby="runs-h" class="wide" data-live-runs>
        <h2 id="runs-h">Live sessions and runs <span class="count">{runs.length}</span></h2>
        <DataTable
          label="Live sessions and runs"
          noun="runs"
          rows={runs}
          rowKey={(r) => r.id}
          filter={runs.length > 8}
          sort={{ key: 'seen', desc: true }}
          columns={[
            { key: 'who', label: 'Session', value: (r) => r.name ?? r.session_name ?? r.session_id ?? r.id, cell: whoCell },
            { key: 'item', label: 'Item', value: (r) => r.work?.id ?? '', text: (r) => (r.work ? `${r.work.id} ${r.work.title}` : ''), cell: itemCell },
            { key: 'state', label: 'State', value: (r) => r.exec_state, text: (r) => r.exec_state.replace(/_/g, ' '), cell: stateCell, fit: true },
            { key: 'last', label: 'Last action', value: (r) => r.last?.subject ?? r.last?.type ?? '', text: (r) => (r.last ? `${r.last.type} ${r.last.subject ?? ''}` : '') },
            { key: 'seen', label: 'Seen', value: (r) => r.last_seen_at, text: (r) => ago(r.last_seen_at, clock.now), align: 'right', fit: true },
            ...(runs.some((r) => r.tokens_in + r.tokens_out > 0)
              ? [{ key: 'tokens', label: 'Tokens', value: (r: AgentRow) => r.tokens_in + r.tokens_out, text: (r: AgentRow) => compact(r.tokens_in + r.tokens_out), align: 'right' as const, fit: true }]
              : []),
          ] satisfies Column<AgentRow>[]}
          empty="No session or run is live."
        />
      </section>

      <section aria-labelledby="overlaps">
        <h2 id="overlaps">File overlaps <span class="count">{data.overlaps.length}</span></h2>
        {#if data.overlaps.length === 0}
          <p class="muted empty">No two open branches change the same file. When they do, both sessions hear it in the room.</p>
        {:else}
          {#if sessions.length === 0}
            <p class="muted empty">None touch a session's branch.</p>
          {:else}
            {@render list(sessions)}
          {/if}
          {#if people.length}
            <details>
              <summary>{people.length} between teammates' and the owner's PRs</summary>
              {@render list(people)}
            </details>
          {/if}
        {/if}
      </section>

      {#if data.external?.length}
        <section aria-labelledby="external">
          <h2 id="external">Teammates' Jira work here <span class="count">{data.external.length}</span></h2>
          <ul class="rows">
            {#each data.external as x (x.issue.key)}
              <li>
                <a class="mono id" href={safeUrl(x.issue.url)} target="_blank" rel="noopener noreferrer">{x.issue.key}</a>
                <span class="text">{x.issue.summary}</span>
                <span class="muted">{x.issue.assignee ?? 'unassigned'} · {x.issue.status} · shares {x.shared.join(', ')} with {x.items.join(', ')}</span>
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      <section aria-labelledby="topics">
        <h2 id="topics">Topics <span class="count">{data.topics.length}</span></h2>
        {#if data.topics.length === 0}
          <p class="muted empty">No one has claimed a topic. <code>loom claim topic "ITEM-88 audit"</code> warns the next session starting the same work.</p>
        {:else}
          <ul class="rows">
            {#each data.topics as t (t.id)}
              <li>
                <span class="mono id">{t.id}</span>
                <span class="text">{t.value}</span>
                <span class="muted">{t.holder ?? 'the owner'} · {ago(t.held_at, clock.now)}{t.run_id ? ' · its run' : ''}</span>
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section aria-labelledby="reservations">
        <h2 id="reservations">Reservations <span class="count">{data.reservations.length}</span></h2>
        {#if data.reservations.length === 0}
          <p class="muted empty">No numbers or ports held. <code>loom reserve migration &lt;repo&gt;</code> takes the next migration number for your branch.</p>
        {:else}
          <ul class="rows">
            {#each data.reservations as r (r.id)}
              <li>
                <span class="mono id">{r.id}</span>
                <span class="chip">{r.kind}</span>
                <span class="mono">{reservation(r)}</span>
                <span class="muted">{r.holder ?? 'the owner'}{r.branch ? ` · until ${r.branch} merges` : ''}</span>
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section aria-labelledby="processes">
        <h2 id="processes">Processes <span class="count">{data.processes.length}</span></h2>
        {#if data.processes.length === 0}
          <p class="muted empty">No dev servers or OrbStack running. <code>loom run register-process --name "app dev" --port 5173</code> puts yours here.</p>
        {:else}
          {#each groups as [who, procs] (who)}
            <h3 class="group">{who} <span class="count">{procs.length}</span></h3>
            <ul class="rows">
              {#each procs as p (p.pid)}
                <li class:idle={!!p.stop_hint}>
                  <span class="text">{p.name}</span>
                  <span class="mono muted">pid {p.pid}{p.ports.length ? ` · ${p.ports.map((x) => `:${x}`).join(' ')}` : ''}{p.rss_bytes ? ` · ${bytes(p.rss_bytes)}` : ''}</span>
                  <span>{p.holder ?? 'no session'}</span>
                  {#if p.stop_hint}<span class="hint">{p.stop_hint}</span>{/if}
                </li>
              {/each}
            </ul>
          {/each}
        {/if}
      </section>
      </div>
    {/if}
  </div>
</main>

<style>
  /* LOOM-582: two columns: the machine and its limits on the left, what runs and who holds what on the right. */
  .page {
    max-width: 1320px;
    padding: 16px 24px 48px;
    display: grid;
    grid-template-columns: minmax(300px, 380px) minmax(0, 1fr);
    column-gap: 32px;
    align-items: start;
  }
  .col {
    min-width: 0;
  }
  .page > :global(p) {
    grid-column: 1 / -1;
  }
  .gauges {
    display: grid;
    gap: 10px;
    margin: 8px 0 12px;
  }
  .one {
    display: inline-block;
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    vertical-align: bottom;
  }
  .st.stalled,
  .st.failed,
  .st.lost {
    color: var(--critical-ink);
  }
  .st.awaiting_owner {
    color: var(--warning-ink);
  }
  code {
    font-family: var(--mono);
    font-size: 0.92em;
    padding: 0 3px;
    border-radius: 3px;
    background: var(--surface-sunken);
  }
  h3.group {
    margin: 10px 0 4px;
    font-size: var(--text-sm);
    font-weight: 600;
  }
  @media (max-width: 900px) {
    .page {
      grid-template-columns: minmax(0, 1fr);
      padding: 16px;
    }
  }
  section {
    margin-bottom: 28px;
  }
  h2 {
    font-size: var(--text-md);
    font-weight: 600;
    margin: 0 0 8px;
    display: flex;
    gap: 8px;
    align-items: baseline;
  }
  .count {
    font-weight: 400;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .lead {
    margin: 0 0 8px;
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .mark {
    width: 8px;
    height: 8px;
    border-radius: 2px;
    border: 1.5px solid currentColor;
  }
  .mark.ok {
    color: var(--success-ink);
    background: currentColor;
  }
  .mark.critical {
    color: var(--critical-ink);
  }
  .checks,
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    border-top: 1px solid var(--divider);
  }
  .checks li,
  .rows li {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    align-items: baseline;
    padding: 8px 0;
    border-bottom: 1px solid var(--divider);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .checks .name {
    width: 64px;
    color: var(--muted);
    text-transform: capitalize;
  }
  .checks .state {
    margin-left: auto;
    color: var(--muted);
  }
  .checks li.bad,
  .checks li.bad .state {
    color: var(--critical-ink);
  }
  .pos {
    width: 20px;
    color: var(--muted);
  }
  .id {
    color: var(--muted);
    width: 40px;
  }
  .text,
  .pair {
    color: var(--fg);
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .repo {
    color: var(--muted);
  }
  .files {
    flex-basis: 100%;
    color: var(--warning-ink);
    overflow-wrap: anywhere;
  }
  .hint {
    flex-basis: 100%;
    color: var(--warning-ink);
  }
  .empty,
  .note {
    margin: 0;
    font-size: var(--text-sm);
  }
  .note {
    margin-top: 6px;
  }
  .error {
    color: var(--critical-ink);
  }
  details {
    margin-top: 10px;
    font-size: var(--text-sm);
  }
  summary {
    cursor: pointer;
    color: var(--muted);
    padding: 4px 0;
  }
  @media (max-width: 600px) {
    .page {
      padding: 12px 16px 40px;
    }
  }
</style>
