<script lang="ts">
  import { onMount } from 'svelte';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { ago, prName, safeUrl } from '../../lib/format';
  import { link, sessionPath } from '../../lib/router.svelte';
  import { ui } from '../../lib/ui.svelte';
  import { api } from '../../lib/api';
  import { throttle } from '../../lib/throttle';
  import type { Team, WorkCard } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import Avatar from '../../lib/icons/Avatar.svelte';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import AgentState from '../../lib/icons/AgentState.svelte';
  import PrChip from '../../lib/icons/PrChip.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import { repoName } from '../home/words';
  import TeamPrs from '../board/TeamPrs.svelte';
  import FromTeammates from './FromTeammates.svelte';

  /** Sessions first, then people: what each is on now, what they merged lately, and their PRs awaiting review. A
   *  merge a session claimed is that session's, not the person its agents write as. A status view, not a score. */
  let team = $state<Team | null>(null);
  async function loadTeam() {
    try {
      team = await api.team();
    } catch {
      team = null;
    }
  }
  onMount(() => {
    void live.start();
    void loadTeam();
  });
  const later = throttle(() => void loadTeam(), 2000);
  $effect(() => {
    const e = live.lastEvent;
    if (e && /^pr\.(merged|opened|closed)$/.test(e.type)) later();
  });

  const cards = $derived(live.cards());
  const now = (c: WorkCard) => c.state === 'in_progress' || c.state === 'in_review';

  const people = $derived.by(() => {
    const ids = [
      ...(live.directory?.self ? [live.directory.self] : []),
      ...cards.flatMap((c) => (c.accountable_id ? [c.accountable_id] : [])),
      ...(live.home?.live.teammates ?? []).map((t) => t.id),
      ...(team?.people ?? []).map((p) => p.id),
    ];
    return [...new Set(ids)].sort().map((id) => {
      const mate = live.home?.live.teammates.find((t) => t.id === id);
      const person = team?.people.find((p) => p.id === id);
      const theirs = cards.filter((c) => c.accountable_id === id);
      return {
        id,
        name: person?.name ?? mate?.name ?? id,
        now: theirs.filter(now),
        merged: person?.merged ?? [],
        mergedCount: person?.merged_count ?? 0,
        prs: mate?.prs.filter((p) => p.state === 'open' || p.state === 'draft') ?? [],
        issues: mate?.issues ?? [],
        jira: mate?.jira ?? [],
      };
    });
  });
  const sessions = $derived(live.home?.live.sessions ?? []);
  const workOf = (id: string | null | undefined) => (id ? cards.find((c) => c.id === id) : undefined);
  const creditedOf = (id: string) => team?.sessions?.find((t) => t.id === id);
</script>

<main class="page" data-page="team">
  <PageHeader title="Team" icon="team" sub="{sessions.length} sessions · {people.length} people">
    <a class="btn ghost small" href="/agents" onclick={link}><Icon name="agent" size={13} />All agents</a>
  </PageHeader>

  <div class="body">
    <FromTeammates />
    <h2 class="section-title">Sessions</h2>
    <div class="lanes">
      {#each sessions as s (s.session.id)}
        {@const agents = s.runs.filter((r) => r.kind !== 'session')}
        <section class="lane" aria-label={s.session.name ?? s.session.id}>
          <header>
            <Avatar who={s.session.name ?? s.session.id} kind="session" size={24} />
            <a class="sname" href={sessionPath(s.session.id)} onclick={link}><strong>{s.session.name ?? `session ${s.session.id.slice(0, 8)}`}</strong></a>
            <span class="state {s.status}"><span class="dot"></span>{s.status === 'live' ? 'live' : 'quiet'}</span>
            {#if s.session.is_orchestrator}<span class="chip">orchestrator</span>{/if}
            {#if s.unread}<a class="chip active" href={sessionPath(s.session.id)} onclick={link} title="Messages it has not read yet"><Icon name="comment" size={11} />{s.unread} unread</a>{/if}
          </header>
          {#if s.now}
            <div class="part now" data-now={s.now.work.id}>
              <h3>Now</h3>
              <button class="row" onclick={() => s.now && ui.openPeek(s.now.work.id)}>
                <span class="id">{s.now.work.id}</span><span class="t">{s.now.work.title}</span><span class="chip">{s.now.stage}</span>
              </button>
              {#if s.now.summary}<p class="summary">{s.now.summary}</p>{/if}
            </div>
          {/if}
          <p class="where">{[...s.repos.map(repoName), ...s.branches].join(' · ') || 'no repo yet'}</p>
          <div class="part">
            <h3>Agents now</h3>
            {#each agents as r (r.id)}
              {@const w = workOf(r.work?.id)}
              <a class="row" href="/runs/{r.id}" onclick={link}>
                <StatusIcon state={r.exec_state} />
                <span class="kind">{r.name ?? r.kind}</span>
                <span class="t">{r.work ? `${r.work.id} ${r.work.title}` : 'no item'}</span>
                {#if w}<AgentState summary={w.exec_summary} words={false} />{/if}
                <span class="when">{ago(r.last_seen_at, clock.now)}</span>
              </a>
            {:else}
              <p class="empty">No subagents running</p>
            {/each}
          </div>
          {#if s.areas.length}
            <div class="part">
              <h3>Areas</h3>
              <div class="claims">
                {#each s.areas as a (a.repo + (a.glob ?? ''))}
                  <span class="chip" title="Others pushing or merging here are warned{a.live ? '' : '; its session went quiet, the claim lapses 24 h after'}"
                    ><Icon name="shield" size={11} />{repoName(a.repo)}{a.glob ? ` ${a.glob}` : ''}{a.live ? '' : ' (lapsing)'}</span
                  >
                {/each}
              </div>
            </div>
          {/if}
          {#if creditedOf(s.session.id)}
            {@const credited = creditedOf(s.session.id)!}
            <div class="part">
              <h3>Merged lately<span class="count">{credited.merged_count} in {team?.days ?? 14} days</span></h3>
              {#each credited.merged as pr (pr.url)}
                <a class="row" href={safeUrl(pr.url)} target="_blank" rel="noopener noreferrer">
                  <PrChip url={pr.url} number={pr.number} state={pr.state} ci={pr.ci} review={pr.review} compact />
                  <span class="t">{pr.title ?? prName(pr.url)}</span>
                  <span class="when">{ago(pr.merged_at, clock.now)}</span>
                </a>
              {/each}
            </div>
          {/if}
          {#if s.claims.length}
            <div class="part">
              <h3>Owns</h3>
              <div class="claims">
                {#each s.claims as c (c.kind + c.target)}
                  <span class="chip" title="{c.kind} {c.target}"><Icon name={c.kind === 'pr' ? 'pr' : c.kind === 'branch' ? 'branch' : 'board'} size={11} />{c.kind === 'pr' ? prName(c.target) : c.target}</span>
                {/each}
              </div>
            </div>
          {/if}
        </section>
      {:else}
        <p class="empty">No live session.</p>
      {/each}
    </div>

    <h2 class="section-title">People</h2>
    <div class="lanes">
      {#each people as p (p.id)}
        <section class="lane" aria-label={p.name}>
          <header>
            <Avatar who={p.id} size={24} />
            <strong>{p.name}</strong>
            {#if live.directory?.self === p.id}<span class="chip">you</span>{/if}
          </header>
          <div class="part">
            <h3>Now</h3>
            {#each p.now as c (c.id)}
              <button class="row" onclick={() => ui.openPeek(c.id)}>
                <StatusIcon state={c.state} /><span class="id">{c.id}</span><span class="t">{c.title}</span><AgentState summary={c.exec_summary} words={false} />
              </button>
            {:else}
              <p class="empty">Nothing in progress</p>
            {/each}
          </div>
          {#if p.prs.length}
            <div class="part">
              <h3>PRs awaiting review</h3>
              {#each p.prs as pr (pr.url)}
                <a class="row" href={safeUrl(pr.url)} target="_blank" rel="noopener noreferrer">
                  <PrChip url={pr.url} number={pr.number} state={pr.state} ci={pr.ci} review={pr.review} compact />
                  <span class="t">{pr.title ?? prName(pr.url)}</span>
                  <span class="when">{ago(pr.opened_at, clock.now)}</span>
                </a>
              {/each}
            </div>
          {/if}
          {#if p.issues.length}
            <div class="part">
              <h3>Open issues</h3>
              {#each p.issues.slice(0, 4) as i (i.ref)}
                <a class="row" href={safeUrl(i.url)} target="_blank" rel="noopener noreferrer"
                  ><Icon name="issue" size={14} /><span class="id">{repoName(i.repo)}#{i.number}</span><span class="t">{i.title}</span></a
                >
              {/each}
            </div>
          {/if}
          {#if p.jira.length}
            <div class="part">
              <h3>Jira</h3>
              {#each p.jira.slice(0, 4) as j (j.key)}
                <a class="row" href={safeUrl(j.url)} target="_blank" rel="noopener noreferrer"
                  ><Icon name="issue" size={14} /><span class="id">{j.key}</span><span class="t">{j.summary}</span><span class="when">{j.status}</span></a
                >
              {/each}
            </div>
          {/if}
          <div class="part">
            <h3>Merged lately{#if team}<span class="count">{p.mergedCount} in {team.days} days</span>{/if}</h3>
            {#each p.merged as pr (pr.url)}
              <a class="row" href={safeUrl(pr.url)} target="_blank" rel="noopener noreferrer">
                <PrChip url={pr.url} number={pr.number} state={pr.state} ci={pr.ci} review={pr.review} compact />
                <span class="t">{pr.title ?? prName(pr.url)}</span>
                <span class="when">{ago(pr.merged_at, clock.now)}</span>
              </a>
            {:else}
              <p class="empty">Nothing merged in the last {team?.days ?? 14} days</p>
            {/each}
            {#if p.mergedCount > p.merged.length}<a class="more" href="/feed?person={p.id}&kind=pr" onclick={link}>All in the feed</a>{/if}
          </div>
        </section>
      {/each}
    </div>

    {#if live.board}<TeamPrs prs={live.board.team_prs} synced={live.board.gh_synced_at} />{/if}
  </div>
</main>

<style>
  .body {
    display: grid;
    gap: var(--s3);
    padding: var(--s4) var(--s6) var(--s8);
    min-width: 0;
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
  }
  .lanes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 320px), 1fr));
    min-width: 0;
    gap: var(--s3);
    margin-bottom: var(--s4);
  }
  .lane {
    overflow-wrap: anywhere;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-content: start;
    gap: var(--s3);
    padding: var(--s3) var(--s3) var(--s4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    min-width: 0;
  }
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
    min-width: 0;
  }
  .sname {
    color: inherit;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .where {
    margin: -6px 0 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .part {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 2px;
  }
  h3 {
    margin: 0 0 2px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-3);
  }
  .row {
    all: unset;
    box-sizing: border-box;
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 30px;
    padding: 0 6px;
    border-radius: var(--radius);
    color: var(--text);
    cursor: pointer;
    min-width: 0;
  }
  .row:hover {
    background: var(--surface-hover);
    text-decoration: none;
  }
  .row:focus-visible {
    outline: 2px solid var(--accent);
  }
  .id,
  .kind {
    flex: none;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .t {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .when {
    flex: none;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .state {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: var(--text-xs);
    color: var(--green-ink);
  }
  .state.quiet {
    color: var(--text-3);
  }
  .claims {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    min-width: 0;
  }
  .claims .chip {
    max-width: 100%;
    overflow: hidden;
  }
  .count {
    margin-left: var(--s2);
    color: var(--text-2);
    font-weight: 500;
  }
  .more {
    font-size: var(--text-sm);
  }
  .empty {
    margin: 0;
    padding: 2px 6px;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
  }
  .summary {
    margin: 2px 0 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
</style>
