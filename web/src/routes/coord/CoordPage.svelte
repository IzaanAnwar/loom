<script lang="ts">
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

  /** What sessions share (CER-200): the machine, the builder queue, file overlaps across open branches, topics,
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

  const sub = $derived(
    data
      ? `builders ${data.builders}/${data.builders_limit} · ${data.queue.length} queued · ${data.overlaps.length} overlaps · ${data.topics.length} topics`
      : undefined,
  );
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

<main>
  <PageHeader title="Coordination" icon="group" {sub}></PageHeader>
  {#if live.board}<CapacityStrip capacity={live.board.capacity} />{/if}
  <div class="page">
    {#if error}
      <p class="error" role="alert">Couldn't load coordination: {error}</p>
    {:else if !data}
      <p class="muted">Loading…</p>
    {:else}
      <section aria-labelledby="machine">
        <h2 id="machine">Machine</h2>
        <p class="lead" data-health={data.health.ok ? 'ok' : 'wait'}>
          <span class="mark {data.health.ok ? 'ok' : 'critical'}" aria-hidden="true"></span>
          {data.health.ok ? 'Heavy runs can start.' : `Heavy runs wait: ${data.health.why}.`}
          <span class="muted">`loom lock run heavy` waits up to {data.guard.wait} for room.</span>
        </p>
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
          <p class="lead" data-qa="free"><span class="mark ok" aria-hidden="true"></span> Free. <span class="muted">`loom qa borrow &lt;pr&gt; --for 45m` takes it to run a PR's E2E before merge.</span></p>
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
        <h2 id="queue">Builder queue <span class="count">{data.builders}/{data.builders_limit} running</span></h2>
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
          <p class="muted empty">No one has claimed a topic. `loom claim topic "CER-88 audit"` warns the next session starting the same work.</p>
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
          <p class="muted empty">No numbers or ports held. `loom reserve migration &lt;repo&gt;` takes the next migration number for your branch.</p>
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
          <p class="muted empty">No dev servers or OrbStack running. `loom run register-process --name "app dev" --port 5173` puts yours here.</p>
        {:else}
          <ul class="rows">
            {#each data.processes as p (p.pid)}
              <li class:idle={!!p.stop_hint}>
                <span class="text">{p.name}</span>
                <span class="mono muted">pid {p.pid}{p.ports.length ? ` · ${p.ports.map((x) => `:${x}`).join(' ')}` : ''}{p.rss_bytes ? ` · ${bytes(p.rss_bytes)}` : ''}</span>
                <span>{p.holder ?? 'no session'}</span>
                {#if p.stop_hint}<span class="hint">{p.stop_hint}</span>{/if}
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    {/if}
  </div>
</main>

<style>
  .page {
    max-width: 880px;
    padding: 16px 24px 48px;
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
