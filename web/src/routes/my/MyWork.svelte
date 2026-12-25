<script lang="ts">
  import { onMount } from 'svelte';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { decisionPath, link } from '../../lib/router.svelte';
  import { ui } from '../../lib/ui.svelte';
  import { views } from '../../lib/views.svelte';
  import PageHeader from '../../shell/PageHeader.svelte';
  import PrChip from '../../lib/icons/PrChip.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import ListView from '../board/ListView.svelte';
  import { COLUMNS, columnOf } from '../board/filters';
  import AgentLine from '../home/AgentLine.svelte';
  import PrLine from '../home/PrLine.svelte';

  /** The individual developer's page: what is mine, what my agents do, and what they wait on me for. */
  onMount(() => void live.start());

  const me = $derived.by(() => {
    if (live.directory?.self) return live.directory.self;
    const counts: Record<string, number> = {};
    for (const c of live.cards()) if (c.accountable_id) counts[c.accountable_id] = (counts[c.accountable_id] ?? 0) + 1;
    return Object.entries(counts).sort((a, b) => b[1] - a[1])[0]?.[0] ?? null;
  });
  const mine = $derived(live.cards().filter((c) => c.accountable_id === me && c.state !== 'cancelled'));
  const groups = $derived(
    COLUMNS.map((col) => ({ key: col.key, label: col.label, state: col.state, cards: views.sorted(col.key, mine.filter((c) => columnOf(c) === col.key)) }))
      .filter((g) => g.cards.length),
  );
  const waiting = $derived(live.home?.needs_me.decisions ?? []);
  const reviews = $derived(live.home?.needs_me.reviews ?? []);
  const sessions = $derived(live.home?.live.sessions ?? []);
  const prs = $derived(mine.flatMap((c) => c.prs.filter((p) => p.state === 'open' || p.state === 'draft').map((p) => ({ card: c, pr: p }))));
</script>

<main class="page" data-page="my">
  <PageHeader title="My work" icon="me" sub={me ?? undefined}>
    <button class="btn primary small" onclick={() => (ui.create = { state: 'todo' })}><Icon name="plus" size={13} />New<kbd>C</kbd></button>
  </PageHeader>

  <div class="cols">
    <div class="left">
      <section aria-labelledby="mine-h">
        <h2 class="section-title" id="mine-h">My items <span class="count">{mine.length}</span></h2>
        {#if live.board}
          <div class="list"><ListView {groups} /></div>
        {:else}
          <span class="skeleton" style:height="120px"></span>
        {/if}
      </section>
    </div>

    <div class="right">
      <section aria-labelledby="wait-h">
        <h2 class="section-title" id="wait-h">My agents wait on me <span class="count">{waiting.length}</span></h2>
        <ul class="rows">
          {#each waiting as d (d.id)}
            <li>
              <a class="row" href={decisionPath(d.id)} onclick={link}>
                <Icon name="flag" size={14} />
                <span class="id">{d.id}</span>
                <span class="t">{d.what}</span>
                <span class="faint">{d.session_name ?? d.work?.id ?? ''}</span>
                <span class="when">{ago(d.opened_at, clock.now)}</span>
              </a>
            </li>
          {:else}
            <li class="empty">Nothing waits on you.</li>
          {/each}
        </ul>
      </section>

      <section aria-labelledby="rev-h">
        <h2 class="section-title" id="rev-h">Review requests to me <span class="count">{reviews.length}</span></h2>
        <ul class="stack">
          {#each reviews as pr (pr.url)}<PrLine {pr} author />{:else}<li class="empty">No reviews asked of you.</li>{/each}
        </ul>
      </section>

      <section aria-labelledby="prs-h">
        <h2 class="section-title" id="prs-h">PRs on my items <span class="count">{prs.length}</span></h2>
        <ul class="rows">
          {#each prs as { card, pr } (pr.url)}
            <li>
              <button class="row" onclick={() => ui.openPeek(card.id)}>
                <PrChip {...pr} />
                <span class="t">{card.title}</span>
                <span class="id">{card.id}</span>
              </button>
            </li>
          {:else}
            <li class="empty">No open PRs on your items.</li>
          {/each}
        </ul>
      </section>

      <section aria-labelledby="ses-h">
        <h2 class="section-title" id="ses-h">My sessions <span class="count">{sessions.length}</span></h2>
        {#each sessions as lane (lane.session.id)}
          <div class="session">
            <div class="sh">
              <span class="live {lane.status}"><span class="dot"></span></span>
              <strong>{lane.session.name ?? `session ${lane.session.id.slice(0, 8)}`}</strong>
              <span class="faint">{lane.repos.join(', ')}</span>
            </div>
            <ul class="stack">
              {#each lane.runs.filter((r) => r.kind !== 'session') as r (r.id)}<AgentLine {r} />{:else}<li class="empty">No subagents.</li>{/each}
            </ul>
          </div>
        {:else}
          <p class="empty">No live session. Start Claude Code to see it here.</p>
        {/each}
      </section>
    </div>
  </div>
</main>

<style>
  .cols {
    display: grid;
    grid-template-columns: minmax(0, 1.4fr) minmax(320px, 1fr);
    gap: var(--s6);
    padding: var(--s4) var(--s6) var(--s8);
    align-items: start;
  }
  .left,
  .right {
    display: grid;
    gap: var(--s6);
    min-width: 0;
  }
  section {
    display: grid;
    /* A row's unbroken title must not size the column (its min-content would push the page sideways). */
    grid-template-columns: minmax(0, 1fr);
    gap: var(--s2);
    min-width: 0;
  }
  .list {
    border: 1px solid var(--line);
    border-radius: var(--radius);
    overflow: hidden;
    background: var(--surface);
  }
  .list :global(.list) {
    padding-bottom: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .stack {
    display: grid;
    gap: 6px;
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
    color: var(--text);
    cursor: pointer;
  }
  .row:hover {
    background: var(--surface-hover);
    text-decoration: none;
  }
  .row:focus-visible {
    outline: 2px solid var(--accent);
  }
  .id {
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
  /* A long session name or item id gives way before the row runs off a phone (LOOM-316's e2e found it). */
  .row .faint {
    flex: 0 1 auto;
    min-width: 0;
    max-width: 35%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .empty {
    margin: 0;
    padding: 4px var(--s2);
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .session {
    display: grid;
    gap: 6px;
  }
  .sh {
    display: flex;
    align-items: center;
    gap: var(--s2);
    font-size: var(--text-sm);
  }
  .live {
    color: var(--green);
  }
  .live.quiet {
    color: var(--text-3);
  }
  @media (max-width: 1000px) {
    .cols {
      grid-template-columns: minmax(0, 1fr);
      padding: var(--s3) var(--s4) var(--s6);
    }
  }
</style>
