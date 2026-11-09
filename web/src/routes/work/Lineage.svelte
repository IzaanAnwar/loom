<script lang="ts">
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago, human, lower, prName, safeUrl } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import type { Check, Lineage, Pr, WorkView } from '../../lib/types';
  import SyncedAt from '../shared/SyncedAt.svelte';
  import { repoName } from '../home/words';

  /** The item's chain: issues, every PR with checks, reviews and mergeability, deploys, tags and prod. */
  let { view }: { view: WorkView } = $props();

  const lin = $derived<Lineage | null>(view.lineage ?? null);
  let issue = $state('');
  let busy = $state(false);

  function checks(pr: Pr): Check[] {
    return Array.isArray(pr.checks) ? (pr.checks as Check[]) : [];
  }
  function checkState(c: Check): { word: string; tone: string } {
    if (c.status !== 'completed') return { word: 'pending', tone: 'warning' };
    if (c.conclusion === 'success' || c.conclusion === 'neutral' || c.conclusion === 'skipped') return { word: c.conclusion, tone: 'ok' };
    return { word: c.conclusion ?? 'failed', tone: 'critical' };
  }
  function mergeWord(pr: Pr): { word: string; tone: string } | null {
    const d = pr.detail;
    if (pr.state === 'merged' || pr.state === 'closed' || !d) return null;
    if (d.mergeable === 'conflicting' || d.merge_state === 'dirty') return { word: 'conflicts', tone: 'critical' };
    if (d.merge_state === 'behind') return { word: 'behind base', tone: 'warning' };
    if (d.merge_state === 'blocked') return { word: 'blocked by rules', tone: 'warning' };
    if (d.merge_state === 'clean' || d.merge_state === 'has_hooks' || d.merge_state === 'unstable') return { word: 'mergeable', tone: 'ok' };
    return null;
  }
  const stage = (ok: boolean) => (ok ? 'ok' : 'todo');
  /** The open gates the sync opened for this PR (their `unblocks` ends in its URL), by stage. */
  function gates(pr: Pr): { waiting: string[]; ready: string[] } {
    const mine = view.decisions.filter((d) => d.state === 'open' && d.stage && d.unblocks.endsWith(`(${pr.url})`));
    return { waiting: mine.filter((d) => d.stage === 'awaiting_review').map((d) => d.id), ready: mine.filter((d) => d.stage === 'ready').map((d) => d.id) };
  }

  async function link(e: SubmitEvent) {
    e.preventDefault();
    const v = issue.trim();
    if (!v) return;
    busy = true;
    if (await live.act(() => api.linkIssue(view.work.id, v), view.work.id)) issue = '';
    busy = false;
  }
</script>

{#if lin}
  <section class="lineage" data-lineage={view.work.id} aria-label="Lineage">
    <h4 class="lh">
      Lineage
      <SyncedAt at={lin.synced_at} />
      {#if lin.sync_failing}<span class="chip critical">sync failing</span>{/if}
      {#if lin.owner}<span class="muted owner">owned by {lin.owner.session_name ?? `session ${lin.owner.session_id.slice(0, 8)}`}</span>{/if}
    </h4>

    <ol class="stages" aria-label="Path to done">
      <li class={stage(lin.stages.prs_total > 0 && lin.stages.prs_merged >= lin.stages.prs_total)}>
        <span class="mark" aria-hidden="true"></span>Merged {lin.stages.prs_merged}/{lin.stages.prs_total}
      </li>
      <li class={stage(lin.stages.qa_deployed)}><span class="mark" aria-hidden="true"></span>QA deploy {lin.stages.qa_deployed ? 'passed' : 'not yet'}</li>
      <li class={stage(lin.stages.qa_verified)}><span class="mark" aria-hidden="true"></span>QA verified {lin.stages.qa_verified ? 'yes' : 'not yet'}</li>
      <li class={stage(lin.stages.done)}><span class="mark" aria-hidden="true"></span>{lin.stages.done ? 'Done' : 'Not done'}</li>
      <li class={stage(!!lin.stages.released_in || view.work.stage === 'in_prod')}>
        <span class="mark" aria-hidden="true"></span>{lin.stages.released_in
          ? `Released in ${lin.stages.released_in}`
          : view.work.stage === 'in_prod'
            ? 'Installed'
            : 'Not in prod'}
      </li>
    </ol>

    <div class="issues">
      {#each lin.issues as i (i.ref)}
        <div class="issue" data-issue={i.ref}>
          <a href={safeUrl(i.url)} target="_blank" rel="noopener noreferrer" class="ref">{i.ref}</a>
          {#if i.issue}
            <span>{i.issue.title}</span>
            <span class="chip {i.issue.state === 'open' ? '' : 'ok'}">{i.issue.state}</span>
          {:else}
            <span class="muted">not synced yet</span>
          {/if}
          {#if i.link}
            <span class="muted" title="loom comments when done and closes it when released"
              >linked by {i.link.linked_by}{i.link.written ? ` · wrote ${i.link.written}` : ' · loom writes back'}</span
            >
          {/if}
        </div>
      {/each}
      <form class="link" onsubmit={link}>
        <label class="sr-only" for="issue-{view.work.id}">Link a GitHub issue</label>
        <input id="issue-{view.work.id}" class="input" placeholder="Link a GitHub issue: owner/repo#12 or its URL" bind:value={issue} />
        <button class="btn small" disabled={busy || !issue.trim()}>Link</button>
      </form>
    </div>

    {#each lin.prs as l (l.pr.url)}
      {@const pr = l.pr}
      {@const m = mergeWord(pr)}
      {@const g = gates(pr)}
      <article class="pr" data-pr={pr.url}>
        <header>
          <a href={safeUrl(pr.url)} target="_blank" rel="noopener noreferrer" class="ref">{prName(pr.url)}</a>
          <span class="title">{pr.title ?? ''}</span>
        </header>
        <p class="facts">
          <span class="fact">{human(pr.state)}{pr.base ? ` into ${pr.base}` : ''}</span>
          {#if pr.author_id}<span class="fact muted">by {pr.author_id}</span>{/if}
          {#if l.owner}<span class="fact muted">session {l.owner.session_name ?? l.owner.session_id.slice(0, 8)}</span>{/if}
          <span class="fact {pr.ci === 'failure' ? 'critical' : pr.ci === 'success' ? 'ok' : pr.ci === 'pending' ? 'warning' : ''}">CI {lower(pr.ci)}</span>
          {#if m}<span class="fact {m.tone}">{m.word}</span>{/if}
          {#if pr.awaiting !== 'none'}<span class="fact muted">waiting on {pr.awaiting}</span>{/if}
          {#if g.waiting.length}<span class="fact warning" data-gate-waiting>gate {g.waiting.join(', ')} waiting on review</span>{/if}
          {#if g.ready.length}<span class="fact">gate {g.ready.join(', ')} ready for you</span>{/if}
        </p>
        {#if pr.detail?.reviews.length || pr.detail?.requested.length}
          <p class="facts reviews">
            {#each pr.detail?.reviews ?? [] as r (r.login)}
              <span class="fact {r.state === 'approved' ? 'ok' : r.state === 'changes_requested' ? 'warning' : ''}">{r.login}: {lower(r.state)}</span>
            {/each}
            {#each pr.detail?.requested ?? [] as who (who)}<span class="fact muted">{who}: asked</span>{/each}
          </p>
        {/if}
        {#if checks(pr).length}
          <ul class="checks" aria-label="Checks on {prName(pr.url)}">
            {#each checks(pr) as c, i (`${i}:${c.name}`)}
              {@const st = checkState(c)}
              <li class={st.tone}>
                <span class="mark" aria-hidden="true"></span>
                {#if c.url}<a href={safeUrl(c.url)} target="_blank" rel="noopener noreferrer">{c.name}</a>{:else}{c.name}{/if}
                <span class="muted">{st.word}</span>
              </li>
            {/each}
          </ul>
        {/if}
        {#if pr.state === 'merged'}
          <div class="after">
            {#if l.deploys.length}
              <ul class="checks" aria-label="Runs on the merge commit">
                {#each l.deploys as d (d.id)}
                  {@const ok = d.status === 'completed' && d.conclusion === 'success'}
                  <li class={d.status !== 'completed' ? 'warning' : ok ? 'ok' : 'critical'}>
                    <span class="mark" aria-hidden="true"></span>
                    {#if d.url}<a href={safeUrl(d.url)} target="_blank" rel="noopener noreferrer">{d.workflow}</a>{:else}{d.workflow}{/if}
                    <span class="muted"
                      >{d.branch ? `on ${d.branch}` : 'on a tag'} · {d.status === 'completed' ? (d.conclusion ?? 'done') : human(d.status).toLowerCase()} · {ago(
                        d.updated_at ?? d.created_at,
                        clock.now,
                      )}</span
                    >
                  </li>
                {/each}
              </ul>
            {:else}
              <p class="muted small">No workflow runs seen on the merge commit yet.</p>
            {/if}
            <p class="facts">
              {#if l.tags?.tags.length}
                <span class="fact">Tags: {l.tags.tags.slice(0, 4).join(', ')}{l.tags.tags.length > 4 ? ` +${l.tags.tags.length - 4}` : ''}</span>
              {:else if l.tags}
                <span class="fact muted">No tag contains it yet</span>
              {/if}
              {#if l.prod}
                <span class="fact {l.prod.in_prod ? 'ok' : 'muted'}"
                  >{repoName(l.prod.service)} prod: {l.prod.tag ?? 'none recorded'} · {l.prod.in_prod ? 'in prod' : 'not in prod'}</span
                >
              {/if}
            </p>
          </div>
        {/if}
      </article>
    {:else}
      <p class="muted small">No pull requests linked. A <code>cer-n-…</code> branch or a <code>Work: CER-n</code> line links one.</p>
    {/each}
  </section>
{/if}

<style>
  .lineage {
    display: grid;
    gap: 8px;
  }
  h4 {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-2);
  }
  .ref {
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }
  .owner {
    font-size: var(--text-xs);
    font-weight: 500;
  }
  .stages {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-sm);
  }
  .stages li,
  .checks li {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .mark {
    width: 9px;
    height: 9px;
    border: 1.5px solid currentColor;
    border-radius: 50%;
    flex: none;
  }
  .stages .ok,
  .checks .ok {
    color: var(--success-ink);
  }
  .stages .ok .mark,
  .checks .ok .mark {
    background: currentColor;
  }
  .stages .todo {
    color: var(--muted);
  }
  .checks .warning {
    color: var(--warning-ink);
  }
  .checks .warning .mark {
    border-style: dashed;
  }
  .checks .critical {
    color: var(--critical-ink);
  }
  .checks .critical .mark {
    border-radius: 2px;
    background: currentColor;
  }
  .checks a {
    color: inherit;
  }
  .issues {
    display: grid;
    gap: 4px;
    font-size: var(--text-sm);
  }
  .issue {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .link {
    display: flex;
    gap: 6px;
  }
  .link .input {
    flex: 1;
    min-width: 0;
    min-height: 28px;
    font-size: var(--text-sm);
  }
  .pr {
    display: grid;
    gap: 4px;
    padding: 8px 10px;
    border: 1px solid var(--divider);
    border-radius: var(--radius);
    background: var(--card);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .pr header {
    display: flex;
    gap: 6px;
    min-width: 0;
  }
  .title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 10px;
    margin: 0;
  }
  .fact.ok {
    color: var(--success-ink);
  }
  .fact.warning {
    color: var(--warning-ink);
  }
  .fact.critical {
    color: var(--critical-ink);
  }
  .checks {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 12px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .after {
    display: grid;
    gap: 4px;
    padding-top: 4px;
    border-top: 1px dashed var(--divider);
  }
  .small {
    margin: 0;
    font-size: var(--text-sm);
  }
</style>
