<script lang="ts">
  import { hub, age, secsSince, usd, COLUMN_LABEL, count } from '../hub.svelte';
  import { clock } from '../../../lib/clock.svelte';
  import { tokens } from '../../../lib/format';
  import { STAGE_LABEL } from '../../../lib/stages';
  import PageHeader from '../../../shell/PageHeader.svelte';
  import Avatar from '../../../lib/icons/Avatar.svelte';
  import Icon from '../../../lib/icons/Icon.svelte';

  /** Each person on the hub: their commitments, what waits on them, live agent sessions, other work and usage. */

  const since = (ts: string): string => age(secsSince(ts, clock.now));
  const people = $derived(
    hub.people ? [...hub.people].sort((a, b) => (a.name ?? a.id).localeCompare(b.name ?? b.id)) : null,
  );
</script>

<div class="page" data-page="hub-people">
  <PageHeader title="People" icon="team" sub={people?.length ? count(people.length, 'person', 'people') : undefined}>
    <button class="btn small ghost" onclick={() => void hub.load()}>Refresh</button>
  </PageHeader>

  <div class="body">
    {#if !people && hub.error}
      <div class="problem" role="alert">
        <p>Couldn't load people: {hub.error}</p>
        <button class="btn small" onclick={() => void hub.load()}>Try again</button>
      </div>
    {:else if !people}
      <div aria-busy="true" aria-label="Loading people">
        {#each [0, 1] as i (i)}
          <section class="person">
            <div class="skeleton" style:height="24px" style:width="30%"></div>
            <div class="cols">
              {#each [0, 1, 2] as j (j)}<div class="skeleton" style:height="72px"></div>{/each}
            </div>
          </section>
        {/each}
      </div>
    {:else if !people.length}
      <div class="empty" data-empty>
        <Icon name="team" size={20} />
        <h2>Nobody linked yet: share the setup page</h2>
        <p>Each teammate signs in here, makes a laptop token and links their laptop. Their commitments, waits and agent sessions show up here after the first pass.</p>
        <a class="btn primary" href="#settings">Open the setup page</a>
      </div>
    {:else}
      {#if hub.error}<p class="stale" role="status">The last refresh failed: {hub.error}</p>{/if}
      {#each people as p (p.id)}
        {@const name = p.name ?? p.id}
        <section class="person" aria-labelledby="p-{p.id}" data-person={p.id}>
          <header>
            <Avatar who={p.id} label={name} size={24} />
            <h2 id="p-{p.id}">{name}</h2>
            <span class="faint seen">{p.last_seen ? `last seen ${since(p.last_seen)} ago` : 'not seen yet'}</span>
            <dl class="facts">
              <div>
                <dt>Agent sessions</dt>
                <dd>
                  {#if p.live_sessions}<span class="num">{p.live_sessions}</span> live{:else}No live sessions{/if}
                  {#if p.sessions_at}<span class="faint">· seen {since(p.sessions_at)} ago</span>{/if}
                </dd>
              </div>
              <div>
                <dt>This week</dt>
                <dd><span class="num">{tokens(p.usage_week.tokens)}</span> tokens · <span class="num">{usd(p.usage_week.cost_usd)}</span></dd>
              </div>
            </dl>
          </header>

          <div class="cols">
            <div class="list">
              <h3 class="section-title">Commitments <span class="count">{p.commitments.length || ''}</span></h3>
              {#if p.commitments.length}
                <ul>
                  {#each p.commitments as id (id)}
                    {@const c = hub.card(id)}
                    <li>
                      <button class="row" onclick={() => hub.open(id)} data-card={id}>
                        <span class="id">{id}</span>
                        <span class="text">{c?.title ?? 'Not on the board now'}</span>
                        {#if c}<span class="chip" class:warning={c.at_risk}>{COLUMN_LABEL[c.column]}</span>{/if}
                      </button>
                    </li>
                  {/each}
                </ul>
              {:else}
                <p class="quiet">Nothing assigned. Assign a feature or module from the Board.</p>
              {/if}
            </div>

            <div class="list">
              <h3 class="section-title">Waiting on {name} <span class="count">{p.waits_on_them.length || ''}</span></h3>
              {#if p.waits_on_them.length}
                <ul>
                  {#each p.waits_on_them as w, i (`${w.card}:${i}`)}
                    {@const card = w.card}
                    <li>
                      {#if card}
                        <button class="row" onclick={() => hub.open(card)} data-card={card}>
                          <span class="text">{w.what}{#if w.kind === 'owner'}<span class="faint">&nbsp;· decision</span>{/if}</span>
                          <span class="id">{card}</span>
                          <span class="age">{since(w.since)}</span>
                        </button>
                      {:else}
                        <div class="row">
                          <span class="text">{w.what}{#if w.kind === 'owner'}<span class="faint">&nbsp;· decision</span>{/if}</span>
                          <span class="age">{since(w.since)}</span>
                        </div>
                      {/if}
                    </li>
                  {/each}
                </ul>
              {:else}
                <p class="quiet">Nothing waits on {name}.</p>
              {/if}
            </div>

            <div class="list">
              <h3 class="section-title">Other work <span class="count">{p.other_work.length || ''}</span></h3>
              {#if p.other_work.length}
                <ul>
                  {#each p.other_work as w (w.work_id)}
                    <li>
                      <div class="row">
                        <span class="text">{w.title}<span class="faint">&nbsp;· {w.repo ?? 'no repo'}</span></span>
                        <span class="chip">{STAGE_LABEL[w.stage]}</span>
                        <span class="age" title="In this stage since {w.since}">{since(w.since)}</span>
                      </div>
                    </li>
                  {/each}
                </ul>
              {:else}
                <p class="quiet">No work outside the cards.</p>
              {/if}
            </div>
          </div>
        </section>
      {/each}
    {/if}
  </div>
</div>

<style>
  .body {
    display: grid;
    gap: var(--s6);
    max-width: 1320px;
    padding: var(--s4) var(--s6) var(--s6);
    min-width: 0;
  }
  .person {
    display: grid;
    gap: var(--s3);
    min-width: 0;
  }
  .person > header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s1) var(--s2);
    padding-bottom: var(--s2);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .seen {
    font-size: var(--text-sm);
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s5);
    margin: 0 0 0 auto;
    font-size: var(--text-sm);
  }
  .facts div {
    display: flex;
    gap: var(--s2);
    align-items: baseline;
  }
  .facts dt {
    color: var(--text-3);
  }
  .facts dd {
    margin: 0;
    color: var(--text-2);
  }
  .num {
    color: var(--text);
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .cols {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--s5);
    align-items: start;
  }
  .list {
    display: grid;
    gap: var(--s1);
    min-width: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  .row {
    all: unset;
    box-sizing: border-box;
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    width: 100%;
    min-height: var(--row);
    padding: 6px var(--s2);
    border-radius: var(--radius);
    font-size: var(--text-sm);
  }
  button.row {
    cursor: pointer;
    transition: background var(--fast) var(--ease);
  }
  @media (hover: hover) {
    button.row:hover {
      background: var(--surface-hover);
    }
  }
  button.row:focus-visible {
    outline: 2px solid var(--accent);
  }
  .text {
    flex: 1;
    min-width: 0;
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .text .faint {
    font-weight: 450;
  }
  .id {
    flex: none;
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .age {
    flex: none;
    min-width: 28px;
    text-align: right;
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
  }
  .quiet {
    margin: 0;
    padding: 6px var(--s2);
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .empty {
    display: grid;
    justify-items: start;
    gap: var(--s2);
    max-width: 520px;
    padding: var(--s6) 0;
    color: var(--text-2);
  }
  .empty p {
    margin: 0 0 var(--s2);
    font-size: var(--text-sm);
  }
  .empty h2 {
    color: var(--text);
  }
  .stale,
  .problem {
    margin: 0;
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    font-size: var(--text-sm);
    color: var(--amber-ink);
    background: var(--amber-soft);
  }
  .problem {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s3);
    color: var(--critical-ink);
    background: var(--critical-soft);
  }
  .problem p {
    margin: 0;
  }
  @media (max-width: 1000px) {
    .cols {
      grid-template-columns: minmax(0, 1fr);
      gap: var(--s3);
    }
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s5);
    }
    .facts {
      margin-left: 0;
      width: 100%;
    }
  }
</style>
