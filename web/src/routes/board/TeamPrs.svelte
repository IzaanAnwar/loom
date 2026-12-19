<script lang="ts">
  import type { Pr } from '../../lib/types';
  import { clock } from '../../lib/clock.svelte';
  import { ago, human, lower, prName, safeUrl } from '../../lib/format';
  import SyncedAt from '../shared/SyncedAt.svelte';

  let { prs: all, synced }: { prs: Pr[]; synced: string | null } = $props();
  /** LOOM-493: teammates' PRs idle past 30 days fold away by default. */
  const IDLE_MS = 30 * 86_400_000;
  let showOld = $state(false);
  const fresh = (p: Pr) => clock.now - Date.parse(p.detail?.updated_at ?? p.opened_at ?? '') < IDLE_MS;
  const old = $derived(all.filter((p) => !fresh(p)).length);
  const prs = $derived(showOld ? all : all.filter(fresh));
</script>

<section class="team" class:none={!prs.length} aria-labelledby="team-h">
  <h2 id="team-h">
    Team PRs <span class="muted">{prs.length ? `read-only · ${prs.length}` : '· none open by other authors'}</span>
    <span class="spacer"></span>
    <SyncedAt at={synced} />
    {#if old}<button class="btn ghost small" onclick={() => (showOld = !showOld)}>{showOld ? 'Hide' : 'Show'} {old} idle 30+ days</button>{/if}
  </h2>
  {#if prs.length}
    <table>
      <thead>
        <tr><th>PR</th><th>Title</th><th>Author</th><th>Review</th><th>CI</th><th>Opened</th></tr>
      </thead>
      <tbody>
        {#each prs as pr (pr.url)}
          <tr>
            <td class="mono"><a href={safeUrl(pr.url)} target="_blank" rel="noopener noreferrer">{prName(pr.url)}</a></td>
            <td class="title">{pr.title ?? pr.branch ?? ''}</td>
            <td>{pr.author_id ?? ''}</td>
            <td>
              <span class="chip {pr.review === 'approved' ? 'ok' : pr.review === 'changes_requested' ? 'warning' : ''}"
                >{human(pr.review)}</span
              >
              {#if pr.awaiting !== 'none'}<span class="muted">waiting on {pr.awaiting}</span>{/if}
            </td>
            <td>
              <span class="chip {pr.ci === 'failure' ? 'critical' : pr.ci === 'success' ? 'ok' : ''}">{lower(pr.ci)}</span>
            </td>
            <td class="muted">{ago(pr.opened_at, clock.now)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
</section>

<style>
  .team {
    flex: none;
    max-height: 30%;
    margin-top: 12px;
    padding: 12px 12px;
    border: 1px solid var(--divider);
    border-radius: var(--radius);
    background: var(--card);
    overflow-x: auto;
  }
  .team.none {
    padding: 8px 12px;
  }
  .none h2 {
    margin: 0;
  }
  h2 {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0 0 8px;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .spacer {
    flex: 1;
  }
  h2 .muted {
    font-weight: 500;
    font-size: var(--text-sm);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th {
    text-align: left;
    font-weight: 600;
    color: var(--muted);
    padding: 4px 8px 4px 0;
    border-bottom: 1px solid var(--divider);
  }
  td {
    padding: 4px 8px 4px 0;
    border-bottom: 1px solid var(--divider);
    vertical-align: middle;
  }
  tr:last-child td {
    border-bottom: 0;
  }
  .title {
    min-width: 200px;
  }
</style>
