<script lang="ts">
  import { safeUrl, agoText } from '../../lib/format';
  import { clock } from '../../lib/clock.svelte';
  import { link, workPath } from '../../lib/router.svelte';
  import type { ItemFacts } from '../../lib/types';

  /** LOOM-493: everything behind an item's stage, each part folded behind a one-line summary: what set the stage and
   * how fresh it is, what it waits on, CI per head, QA deploys and releases with rollback, commits with who made
   * them, files, overlaps, mistakes, its room thread and its Jira card. */
  let { facts, waits = [] }: { facts: ItemFacts; waits?: string[] } = $props();
  const ago = (t: string | null | undefined) => (t ? agoText(t, clock.now) : '');
  /** Dependencies the waits line doesn't already name, so none is listed twice. */
  const others = $derived(facts.prereqs.filter((p) => !waits.some((w) => w.includes(`(${p.work.id})`))));
  const latestCi = $derived(facts.ci[0]);
  const ciSummary = $derived(
    latestCi ? `CI ${latestCi.state} at ${latestCi.head.slice(0, 7)}${latestCi.failed.length ? `, failed: ${latestCi.failed.join(', ')}` : ''}` + ` · ${facts.ci.length} run${facts.ci.length === 1 ? "" : "s"}` : 'no CI run seen',
  );
  const shipSummary = $derived(
    facts.releases.length
      ? `in ${facts.releases.map((r) => r.id).join(', ')}${facts.releases.some((r) => r.checked) ? ', prod checks passed' : ', prod checks not recorded'}`
      : facts.deploys.length
        ? `${facts.deploys.length} QA deploy${facts.deploys.length === 1 ? '' : 's'}, not released`
        : 'not deployed yet',
  );
</script>

<section class="sec facts" aria-labelledby="facts-h">
  <h2 id="facts-h" class="section-title">Facts</h2>
  <p class="head">
    {#if facts.stage_set_by}<span>Stage set by {facts.stage_set_by.kind} {ago(facts.stage_set_by.at)}</span>{/if}
    {#if facts.stale_hours != null}
      <span class="warn">no news for {Math.round(facts.stale_hours / 24)} days: past its stage's normal time</span>
    {:else if facts.last_fact_at}
      <span class="muted">last news {ago(facts.last_fact_at)}</span>
    {/if}
    {#if facts.no_qa_proof}<span class="warn">no QA proof: shipped through its release's prod checks</span>{/if}
    {#if facts.jira}<span>Jira <a href={safeUrl(facts.jira.url)} target="_blank" rel="noopener noreferrer">{facts.jira.key}</a></span>{/if}
    {#each facts.jira?.differs ?? [] as d (d)}<span class="warn">{d}</span>{/each}
  </p>
  <details open={waits.length > 0 || facts.prereqs.some((p) => p.stage !== 'in_prod')}>
    <summary>{waits.length ? `Waits: ${waits[0]}${waits.length > 1 ? ` and ${waits.length - 1} more` : ''}` : facts.prereqs.length ? `Waits on ${facts.prereqs.length}` : 'Waits on nothing'}</summary>
    <ul>
      {#each waits as wt (wt)}<li>{wt}</li>{/each}
      {#each others as p (p.work.id)}<li><a href={workPath(p.work.id)} onclick={link}>{p.work.title}</a> <span class="muted">{p.owner ?? 'no owner'} · {p.stage.replace('_', ' ')}</span></li>{/each}
    </ul>
  </details>
  <details>
    <summary>{ciSummary}</summary>
    <ul>{#each facts.ci as c (c.head + c.at + c.state)}<li><span class="mono">{c.head.slice(0, 8)}</span> {c.state}{#if c.total != null} · {c.passed}/{c.total}{/if}{#if c.failed.length} · failed: {c.failed.join(', ')}{/if} <span class="muted">{ago(c.at)}</span></li>{/each}</ul>
  </details>
  <details>
    <summary>Shipping: {shipSummary}</summary>
    <ul>
      {#each facts.deploys as d (d.at)}<li>QA deploy {d.revision?.slice(0, 8) ?? ''} {d.ok ? 'ok' : 'failed'} <span class="muted">{ago(d.at)}</span></li>{/each}
      {#each facts.releases as r (r.id)}<li>{r.id} {Object.entries(r.tags ?? {}).map(([k, v]) => `${k} ${v}`).join(', ')} · {r.checked ? 'prod checks passed' : 'prod checks not recorded'} <span class="muted">{ago(r.at)}</span></li>{/each}
      {#if facts.rollback.length}<li>To roll back: {facts.rollback.join(' → ')}</li>{/if}
    </ul>
  </details>
  <details>
    <summary>{facts.commits.length} commits</summary>
    <ul>{#each facts.commits as c (c.repo + c.sha)}<li><span class="mono">{c.repo} {c.sha.slice(0, 8)}</span> {c.message} <span class="muted">{c.by ?? ''}</span></li>{/each}</ul>
  </details>
  <details>
    <summary>{facts.files.length} files · areas: {facts.areas.join(', ') || 'none'}</summary>
    <ul>{#each facts.files as f (f)}<li class="mono">{f}</li>{/each}</ul>
  </details>
  <details>
    <summary>{facts.overlaps.length} overlaps</summary>
    <ul>{#each facts.overlaps as o (o.a.branch + o.b.branch)}<li>{o.repo}: {o.a.branch} × {o.b.branch}: {o.files.join(', ')}</li>{/each}</ul>
  </details>
  <details>
    <summary>{facts.mistakes.length} mistakes</summary>
    <ul>{#each facts.mistakes as m (m.id)}<li><span class="mono">{m.id}</span> {m.kind} · {m.outcome}</li>{/each}</ul>
  </details>
  <details>
    <summary>{facts.room.length} room messages</summary>
    <ul>{#each facts.room as m (m.id)}<li><span class="mono">{m.id}</span> {m.from_name ?? ''}: {m.text}</li>{/each}</ul>
  </details>
</section>

<style>
  .head {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 14px;
    margin: 0 0 6px;
    font-size: var(--text-sm);
  }
  .warn {
    color: var(--warning-ink);
  }
  .facts ul {
    list-style: none;
    padding: 0;
    margin: 6px 0;
    overflow-wrap: anywhere;
  }
</style>
