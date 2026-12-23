<script lang="ts">
  import type { ItemStatus, ProofMark } from '../../lib/types';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { link, workPath } from '../../lib/router.svelte';
  import { STAGE_LABEL } from '../../lib/stages';
  import { channelPath } from './room';

  /** One item in ten seconds (LOOM-316): its stage, PRs with CI, the proofs, prod, who works on it, and what changed
   *  since the owner looked. All of it is read from loom's facts; no session posts it. */
  let { status, onseen, inChannel = false }: { status: ItemStatus; onseen?: (id: string) => void; inChannel?: boolean } = $props();

  const MARK: Record<ProofMark, string> = { yes: '✓', no: '✗', na: 'n/a' };
  const MARK_WORD: Record<ProofMark, string> = { yes: 'done', no: 'missing', na: 'not needed' };
  const SHORT: Record<string, string> = { review: 'Review', ci: 'CI', qa_deploy: 'QA deploy', qa_verified: 'QA verified', deploy_audit: 'Audit', rollout: 'Order' };
  const cells = $derived(status.cells.filter((c) => c.mark !== 'na' || c.key === 'review' || c.key === 'ci'));
  const CI: Record<string, string> = { success: 'CI green', failure: 'CI red', pending: 'CI running', none: 'no CI' };
</script>

<article class="status" data-status={status.id} aria-label="{status.id} status">
  <header>
    {#if inChannel}
      <a class="id" href={workPath(status.id)} onclick={link}>{status.id}</a>
    {:else}
      <a class="id" href={channelPath(status.id)} onclick={link}>{status.id}</a>
    {/if}
    <strong class="title" title={status.title}>{status.title}</strong>
    <span class="stage stage-{status.stage}">{STAGE_LABEL[status.stage]}</span>
    {#if status.blocked}<span class="blocked">Blocked</span>{/if}
  </header>
  <div class="facts">
    {#each status.prs as p (p.url)}
      <a class="pr {p.state}" href={p.url} target="_blank" rel="noopener" title="{p.label} {p.state} · {CI[p.ci]}">
        <span class="pl">{p.label}</span><span class="ps">{p.state}</span><span class="ci {p.ci}" aria-label={CI[p.ci]}>{p.ci === 'success' ? '✓' : p.ci === 'failure' ? '✗' : p.ci === 'pending' ? '…' : ''}</span>
      </a>
    {:else}
      <span class="none">No PR yet</span>
    {/each}
    {#if status.prod}<span class="prod">In prod · {status.prod}</span>{/if}
  </div>
  <ul class="proofs" aria-label="Proofs">
    {#each cells as c (c.key)}
      <li class="cell {c.mark}" title="{c.label}: {c.text}">{#if c.mark !== 'na'}<span class="m" aria-hidden="true">{MARK[c.mark]}</span>{/if}{SHORT[c.key] ?? c.label}{#if c.mark === 'na'}<span class="m" aria-hidden="true">{MARK.na}</span>{/if}<span class="sr"> {MARK_WORD[c.mark]}</span></li>
    {/each}
  </ul>
  {#if status.working.length}<p class="working"><span class="live" aria-hidden="true"></span>{status.working.join(', ')} working on it</p>{/if}
  {#if status.changed}
    <div class="changes">
      <p class="ch-h"><strong>{status.changed === 1 ? '1 change' : `${status.changed} changes`} since you looked</strong>
        {#if onseen}<button class="btn ghost small" onclick={() => onseen?.(status.id)}>Mark seen</button>{/if}
      </p>
      <ul>
        {#each status.changes as l (l.id)}
          <li><span class="what">{l.text}</span> <time datetime={l.at}>{ago(l.at, clock.now)}</time></li>
        {/each}
      </ul>
    </div>
  {:else}
    <p class="quiet">Nothing new since you looked.</p>
  {/if}
</article>

<style>
  .status {
    display: grid;
    gap: 6px;
    padding: 10px 12px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    min-width: 0;
  }
  header {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    min-width: 0;
  }
  .id {
    flex: none;
    font-family: var(--mono);
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .title {
    flex: 1;
    min-width: 0;
    font-size: var(--text-sm);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .stage,
  .blocked,
  .prod {
    flex: none;
    padding: 0 7px;
    border-radius: var(--radius-pill);
    background: var(--surface-sunken);
    color: var(--text-2);
    font-size: var(--text-xs);
    line-height: 18px;
  }
  .stage-qa_verified,
  .stage-in_prod,
  .prod {
    background: var(--green-soft);
    color: var(--green-ink);
  }
  .stage-in_pr,
  .stage-merged,
  .stage-on_qa {
    background: var(--accent-soft);
    color: var(--accent-ink);
  }
  .blocked {
    background: var(--red-soft);
    color: var(--red-ink);
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 4px var(--s2);
    align-items: center;
    min-width: 0;
  }
  .pr {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
    padding: 0 6px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--text-xs);
    line-height: 20px;
    text-decoration: none;
  }
  .pr:hover {
    background: var(--surface-hover);
  }
  .pl {
    font-family: var(--mono);
  }
  .ps {
    color: var(--text-3);
  }
  .pr.merged .ps {
    color: var(--violet);
  }
  .ci.success {
    color: var(--green-ink);
  }
  .ci.failure {
    color: var(--red-ink);
  }
  .ci.pending {
    color: var(--amber-ink);
  }
  .none,
  .quiet {
    color: var(--text-3);
    font-size: var(--text-xs);
    margin: 0;
  }
  .proofs {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .cell {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 0 6px;
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    color: var(--text-2);
    font-size: var(--text-xs);
    line-height: 20px;
  }
  .cell.yes .m {
    color: var(--green-ink);
  }
  .cell.no .m {
    color: var(--red-ink);
  }
  .cell.na {
    color: var(--text-3);
  }
  .working {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0;
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  .live {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--green);
  }
  .changes {
    display: grid;
    gap: 2px;
    padding-top: 4px;
    border-top: 1px solid var(--line);
  }
  .ch-h {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s2);
    margin: 0;
    font-size: var(--text-xs);
  }
  .changes ul {
    display: grid;
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .changes li {
    font-size: var(--text-xs);
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .changes time {
    color: var(--text-3);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
</style>
