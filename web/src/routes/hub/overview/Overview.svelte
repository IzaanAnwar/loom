<script lang="ts">
  import type { Snippet } from 'svelte';
  import { hub, age, secsSince, usd, COLUMN_LABEL, cap, day, prose } from '../hub.svelte';
  import { clock } from '../../../lib/clock.svelte';
  import { tokens } from '../../../lib/format';
  import PageHeader from '../../../shell/PageHeader.svelte';
  import Icon from '../../../lib/icons/Icon.svelte';
  import Avatar from '../../../lib/icons/Avatar.svelte';
  import RepoIcon from '../../../lib/icons/RepoIcon.svelte';

  /** Management's one screen: what waits, what is at risk, CI, what is verified and not released, what shipped, cost. */

  const o = $derived(hub.overview);
  const since = (ts: string): string => age(secsSince(ts, clock.now));
  const byName = (a: string, b: string): number => hub.name(a).localeCompare(hub.name(b));
  const oldestFirst = <T extends { since: string }>(a: T, b: T): number => Date.parse(a.since) - Date.parse(b.since);

  const decisions = $derived(
    (o?.owner_decisions ?? []).filter((d) => !d.answered_at).sort((a, b) => Date.parse(a.asked_at) - Date.parse(b.asked_at)),
  );
  const personWaits = $derived([...(o?.person_waits ?? [])].sort((a, b) => byName(a.who, b.who) || oldestFirst(a, b)));
  const externalWaits = $derived([...(o?.external_waits ?? [])].sort(oldestFirst));
  const ci = $derived([...(o?.ci ?? [])].sort((a, b) => Number(b.red_on_head) - Number(a.red_on_head) || a.repo.localeCompare(b.repo)));
  const red = $derived(ci.filter((c) => c.red_on_head).length);
  const releases = $derived([...(o?.verified_not_released ?? [])].filter((r) => r.waiting.length).sort((a, b) => b.oldest_secs - a.oldest_secs));
  const costPeople = $derived([...(o?.cost_week.by_person ?? [])].sort((a, b) => byName(a.person, b.person)));

  /** The oldest wait in a repo, counted from now when its time is known. */
  const oldest = (r: (typeof releases)[number]): string => {
    const first = [...r.waiting].sort(oldestFirst)[0];
    return first ? since(first.since) : age(r.oldest_secs);
  };
  /** Scrolls to a section; the hub's routes live in the hash, so no anchor links. */
  const jump = (id: string): void => document.getElementById(id)?.scrollIntoView({ block: 'start' });
  const plural = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

  /** Open features, at risk first, then by target date: who has each, how far its parts got, target vs likely. */
  const features = $derived(
    (hub.board?.cards ?? [])
      .filter((c) => !c.parent && c.column !== 'shipped')
      .sort((a, b) => Number(b.at_risk) - Number(a.at_risk) || (a.target_date ?? '9999').localeCompare(b.target_date ?? '9999')),
  );
  const done = (c: { rollup: { qa_verified: number; in_prod: number } }): number => c.rollup.qa_verified + c.rollup.in_prod;
</script>

{#snippet row(card: string | null, body: Snippet)}
  <li>
    {#if card}
      <button class="row" onclick={() => hub.open(card)} data-card={card}>{@render body()}</button>
    {:else}
      <div class="row">{@render body()}</div>
    {/if}
  </li>
{/snippet}

{#snippet person(id: string)}
  <span class="who"><Avatar who={id} label={hub.name(id)} size={16} />{hub.name(id)}</span>
{/snippet}

{#snippet head(id: string, title: string, count: number | null, extra?: Snippet)}
  <header>
    <h2 id={id} class="section-title">{title}</h2>
    {#if count}<span class="count">{count}</span>{/if}
    {#if extra}<span class="extra">{@render extra()}</span>{/if}
  </header>
{/snippet}

<div class="page" data-page="hub-overview">
  <PageHeader title="Overview" icon="home" sub={o ? `Updated ${since(o.at)} ago` : undefined}>
    <button class="btn small ghost" onclick={() => void hub.load()}>Refresh</button>
  </PageHeader>

  <div class="body">
    {#if !o && hub.error}
      <div class="problem" role="alert">
        <p>Couldn't load the overview: {hub.error}</p>
        <button class="btn small" onclick={() => void hub.load()}>Try again</button>
      </div>
    {:else if !o}
      <div class="grid" aria-busy="true" aria-label="Loading the overview">
        {#each [0, 1] as c (c)}
          <div class="col">
            {#each [3, 2, 3] as n, i (i)}
              <section class="block">
                <div class="skeleton" style:height="14px" style:width="40%"></div>
                {#each Array(n) as _, j (j)}<div class="skeleton" style:height="20px"></div>{/each}
              </section>
            {/each}
          </div>
        {/each}
      </div>
    {:else}
      {#if hub.error}
        <p class="stale" role="status">Showing what loaded {since(o.at)} ago. The last refresh failed: {hub.error}</p>
      {/if}
      {#if hub.daily}<p class="daily" data-daily>{hub.daily}</p>{/if}

      <ul class="glance" aria-label="At a glance">
        <li class:hot={decisions.length > 0}><button class="jump" onclick={() => jump('decisions-h')}>{plural(decisions.length, 'decision waits', 'decisions wait')}</button></li>
        <li class:hot={o.at_risk.length > 0}><button class="jump" onclick={() => jump('risk-h')}>{o.at_risk.length} at risk</button></li>
        <li class:bad={red > 0}><button class="jump" onclick={() => jump('ci-h')}>{red ? plural(red, 'repo red', 'repos red') : ci.length ? 'CI green' : 'No CI reported'}</button></li>
        <li><button class="jump" onclick={() => jump('shipped-h')}>{o.shipped_this_week.length} shipped this week</button></li>
        <li><button class="jump" onclick={() => jump('cost-h')}>{usd(o.cost_week.cost_usd)} this week</button></li>
      </ul>

      <section class="block" aria-labelledby="features-h" data-features>
        {@render head('features-h', 'Features in progress', features.length)}
        {#if features.length}
          <ul class="rows features">
            {#each features as c (c.id)}
              {#snippet body()}
                <span class="id lead">{c.id}</span>
                <span class="main">
                  <span class="text one">{c.title}</span>
                  <span class="faint small">{c.modules.length ? plural(c.modules.length, 'module', 'modules') : 'No modules yet'}</span>
                </span>
                <span class="fcol owner">{#if c.assignee}{@render person(c.assignee)}{:else}<span class="faint">Unassigned</span>{/if}</span>
                <span class="fcol parts" title="{done(c)} of {c.rollup.total} parts QA verified or in prod">
                  <span class="track"><span style:width="{c.rollup.total ? (100 * done(c)) / c.rollup.total : 0}%"></span></span>
                  <span class="num">{done(c)}/{c.rollup.total}</span>
                </span>
                <span class="fcol dates">
                  {#if c.target_date}<span>Target {day(c.target_date)}</span>{:else}<span class="faint">No target</span>{/if}
                  {#if c.forecast}<span class:late={c.at_risk} class:faint={!c.at_risk}>likely {day(c.forecast.p50)}–{day(c.forecast.p85)}</span>{/if}
                </span>
                <span class="fcol stage"><span class="chip" class:critical={c.at_risk}>{c.at_risk ? 'At risk' : COLUMN_LABEL[c.column]}</span></span>
              {/snippet}
              {@render row(c.id, body)}
            {/each}
          </ul>
        {:else}
          <p class="quiet">No features in progress. Assign one from the Board.</p>
        {/if}
      </section>

      <div class="grid">
        <div class="col">
          <section class="block" aria-labelledby="decisions-h" style:order="1" data-decisions>
            {@render head('decisions-h', 'Waiting on an owner decision', decisions.length)}
            {#if decisions.length}
              <ul class="rows">
                {#each decisions as d (d.id)}
                  {#snippet body()}
                    <span class="main">
                      <span class="text">{d.text}</span>
                      <span class="meta">
                        {@render person(d.person)}
                        {#if d.product}<span>{d.product}</span>{/if}
                        {#if d.also.length}<span class="chip">asked {d.also.length + 1}×</span>{/if}
                      </span>
                    </span>
                    {#if d.card}<span class="id">{d.card}</span>{/if}
                    <span class="age" title="Asked {d.asked_at}">{since(d.asked_at)}</span>
                  {/snippet}
                  {@render row(d.card, body)}
                {/each}
              </ul>
            {:else}
              <p class="quiet">No question waits on anyone. Agents' questions to their person show up here.</p>
            {/if}
          </section>

          <section class="block" aria-labelledby="people-h" style:order="4" data-person-waits>
            {@render head('people-h', 'Waiting on a teammate', personWaits.length)}
            {#if personWaits.length}
              <ul class="rows">
                {#each personWaits as w, i (`${w.card}:${w.who}:${i}`)}
                  {#snippet body()}
                    <span class="main">
                      <span class="text">{w.what}</span>
                      <span class="meta">{@render person(w.who)}</span>
                    </span>
                    <span class="id">{w.card}</span>
                    <span class="age" title="Since {w.since}">{since(w.since)}</span>
                  {/snippet}
                  {@render row(w.card, body)}
                {/each}
              </ul>
            {:else}
              <p class="quiet">No card waits on a teammate.</p>
            {/if}
          </section>

          <section class="block" aria-labelledby="external-h" style:order="5" data-external-waits>
            {@render head('external-h', 'Waiting on something outside', externalWaits.length)}
            {#if externalWaits.length}
              <ul class="rows">
                {#each externalWaits as w, i (`${w.card}:${w.who}:${i}`)}
                  {#snippet body()}
                    <span class="main">
                      <span class="text">{w.what}</span>
                      <span class="meta"><span>{cap(w.who)}</span></span>
                    </span>
                    <span class="id">{w.card}</span>
                    <span class="age" title="Since {w.since}">{since(w.since)}</span>
                  {/snippet}
                  {@render row(w.card, body)}
                {/each}
              </ul>
            {:else}
              <p class="quiet">Nothing waits on a vendor, CI or a release.</p>
            {/if}
          </section>

          <section class="block" aria-labelledby="shipped-h" style:order="7" data-shipped>
            {@render head('shipped-h', 'Shipped this week', o.shipped_this_week.length)}
            {#if o.shipped_this_week.length}
              <ul class="rows">
                {#each o.shipped_this_week as c (c.id)}
                  {#snippet body()}
                    <span class="id lead">{c.id}</span>
                    <span class="main"><span class="text one">{c.title}</span></span>
                    {#if c.assignee}{@render person(c.assignee)}{/if}
                  {/snippet}
                  {@render row(c.id, body)}
                {/each}
              </ul>
            {:else}
              <p class="quiet">Nothing reached prod since Monday. Cards land here once they are in prod and its checks pass.</p>
            {/if}
          </section>
        </div>

        <div class="col">
          <section class="block" aria-labelledby="risk-h" style:order="2" data-at-risk>
            {@render head('risk-h', 'At risk', o.at_risk.length)}
            {#if o.at_risk.length}
              <ul class="rows">
                {#each o.at_risk as c (c.id)}
                  {#snippet body()}
                    <span class="id lead">{c.id}</span>
                    <span class="main">
                      <span class="text one">{c.title}</span>
                      {#each c.reasons as r (r)}<span class="reason">{prose(r)}</span>{/each}
                    </span>
                    <span class="side">
                      <span class="chip">{COLUMN_LABEL[c.column]}</span>
                      {#if c.assignee}{@render person(c.assignee)}{/if}
                    </span>
                  {/snippet}
                  {@render row(c.id, body)}
                {/each}
              </ul>
            {:else}
              <p class="quiet">Every card's forecast lands before its target date.</p>
            {/if}
          </section>

          <section class="block" aria-labelledby="ci-h" style:order="3" data-ci>
            {@render head('ci-h', 'CI on the target branch', null, red ? redCount : undefined)}
            {#snippet redCount()}<span class="chip critical"><Icon name="block" size={11} />{plural(red, 'repo red', 'repos red')}</span>{/snippet}
            {#if ci.length}
              <ul class="rows">
                {#each ci as c (c.repo)}
                  <li class="row static" data-repo={c.repo} data-red={c.red_on_head}>
                    <RepoIcon repo={c.repo} />
                    <span class="main">
                      <span class="text">
                        {c.repo}
                        {#if c.branch}<span class="faint">on {c.branch}</span>{/if}
                        {#if c.head_sha}<span class="mono faint" title={c.head_sha}>{c.head_sha.slice(0, 7)}</span>{/if}
                      </span>
                      {#if c.red_on_head && c.failing.length}<span class="reason bad">Failing: {c.failing.join(', ')}</span>{/if}
                      {#if c.oldest_running}
                        <span class="reason">
                          {c.oldest_running.workflow}
                          {c.oldest_running.status === 'queued' ? 'queued' : 'running'} for {since(c.oldest_running.since)}
                        </span>
                      {/if}
                      <span class="meta faint">Reported by {hub.name(c.reported_by)}, {since(c.at)} ago</span>
                    </span>
                    {#if c.red_on_head}
                      <span class="chip critical"><Icon name="x" size={11} />Red</span>
                    {:else}
                      <span class="chip ok"><Icon name="check" size={11} />Green</span>
                    {/if}
                  </li>
                {/each}
              </ul>
            {:else}
              <p class="quiet">No CI reported yet. It shows up after a linked laptop sees a merge.</p>
            {/if}
          </section>

          <section class="block" aria-labelledby="release-h" style:order="6" data-releases>
            {@render head('release-h', 'Verified, not released', releases.reduce((n, r) => n + r.waiting.length, 0))}
            {#if releases.length}
              <ul class="rows">
                {#each releases as r (r.repo)}
                  <li class="row static" data-repo={r.repo}>
                    <RepoIcon repo={r.repo} />
                    <span class="main">
                      <span class="text">{r.repo}</span>
                      <span class="meta">
                        {#each r.waiting as w (`${w.person}:${w.work_id}`)}
                          <button class="id link" onclick={() => hub.open(w.card)} title="{w.person}/{w.label ?? w.work_id}">{w.card}</button>
                        {/each}
                      </span>
                    </span>
                    <span class="side">
                      <span class="faint">{plural(r.waiting.length, 'item', 'items')}, oldest</span>
                      <span class="age">{oldest(r)}</span>
                    </span>
                  </li>
                {/each}
              </ul>
            {:else}
              <p class="quiet">Everything QA verified is in prod.</p>
            {/if}
          </section>

          <section class="block" aria-labelledby="cost-h" style:order="8" data-cost>
            {@render head('cost-h', 'Cost this week', null, total)}
            {#snippet total()}<span class="num">{usd(o.cost_week.cost_usd)}</span><span class="faint">· {tokens(o.cost_week.tokens)} tokens</span>{/snippet}
            {#if costPeople.length}
              <table class="cost">
                <thead>
                  <tr><th scope="col">Person</th><th scope="col" class="n">Tokens</th><th scope="col" class="n">Cost</th></tr>
                </thead>
                <tbody>
                  {#each costPeople as p (p.person)}
                    <tr><td>{@render person(p.person)}</td><td class="n">{tokens(p.tokens)}</td><td class="n">{usd(p.cost_usd)}</td></tr>
                  {/each}
                </tbody>
              </table>
              <p class="note faint">Since Monday, estimated at list prices. Alphabetical.</p>
            {:else}
              <p class="quiet">No usage reported since Monday.</p>
            {/if}
          </section>
        </div>
      </div>
    {/if}
  </div>
</div>

<style>
  .body {
    display: grid;
    gap: var(--s4);
    max-width: 1320px;
    padding: var(--s4) var(--s6) var(--s6);
    min-width: 0;
  }
  .features .fcol {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
    font-size: var(--text-sm);
  }
  .features .owner {
    width: 120px;
  }
  .features .parts {
    width: 120px;
    color: var(--text-2);
  }
  .features .dates {
    width: 200px;
    justify-content: flex-end;
    font-variant-numeric: tabular-nums;
  }
  .features .stage {
    width: 84px;
    justify-content: flex-end;
  }
  .features .late {
    color: var(--red-ink);
  }
  .features .small {
    font-size: var(--text-xs);
  }
  .track {
    flex: 1;
    height: 4px;
    border-radius: 2px;
    background: var(--surface-active);
    overflow: hidden;
  }
  .track span {
    display: block;
    height: 100%;
    background: var(--green);
  }
  @media (max-width: 900px) {
    .features .parts,
    .features .dates {
      display: none;
    }
  }
  .grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: var(--s6);
    align-items: start;
  }
  .col {
    display: grid;
    gap: var(--s5);
    min-width: 0;
  }
  .block {
    display: grid;
    gap: var(--s1);
    min-width: 0;
  }
  .block > header {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    padding-bottom: var(--s1);
    border-bottom: 1px solid var(--line);
  }
  .extra {
    display: inline-flex;
    align-items: baseline;
    gap: var(--s1);
    margin-left: auto;
    font-size: var(--text-sm);
  }
  .num {
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .daily {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .glance {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s4);
    margin: 0;
    padding: 0 0 var(--s3);
    list-style: none;
    font-size: var(--text-sm);
    font-variant-numeric: tabular-nums;
    border-bottom: 1px solid var(--line);
  }
  .jump {
    all: unset;
    cursor: pointer;
    color: var(--text-2);
    border-radius: var(--radius-sm);
  }
  .jump:hover {
    color: var(--text);
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .jump:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .glance .hot .jump {
    color: var(--warning-ink);
    font-weight: 600;
  }
  .glance .bad .jump {
    color: var(--critical-ink);
    font-weight: 600;
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    min-width: 0;
  }
  .rows > li + li {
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
  .row.static {
    align-items: flex-start;
  }
  .row.static > :global(.repo) {
    margin-top: 2px;
  }
  .main {
    display: grid;
    gap: 2px;
    flex: 1;
    min-width: 0;
  }
  .text {
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .text.one {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .text .faint {
    font-weight: 450;
    margin-left: 4px;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px var(--s3);
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .reason {
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .reason.bad {
    color: var(--critical-ink);
  }
  .who {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-sm);
    color: var(--text-2);
    white-space: nowrap;
  }
  .side {
    display: inline-flex;
    align-items: baseline;
    gap: var(--s2);
    flex: none;
    font-size: var(--text-sm);
  }
  .id {
    flex: none;
    font-size: var(--text-sm);
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .id.lead {
    width: 64px;
  }
  .id.link {
    all: unset;
    cursor: pointer;
    color: var(--accent-ink);
    font-size: var(--text-sm);
  }
  .id.link:hover {
    text-decoration: underline;
  }
  .id.link:focus-visible {
    outline: 2px solid var(--accent);
    border-radius: var(--radius-sm);
  }
  .age {
    flex: none;
    min-width: 32px;
    text-align: right;
    font-size: var(--text-sm);
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
  }
  .quiet {
    margin: 0;
    padding: 6px var(--s2);
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .note {
    margin: 0;
    padding: 0 var(--s2);
    font-size: var(--text-xs);
  }
  .cost {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
    font-variant-numeric: lining-nums tabular-nums;
  }
  .cost th,
  .cost td {
    padding: 6px var(--s2);
    text-align: left;
    border-bottom: 1px solid var(--line);
  }
  .cost th {
    font-weight: 500;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .cost .n {
    text-align: right;
    width: 1%;
    white-space: nowrap;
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
    .grid {
      display: flex;
      flex-direction: column;
      gap: var(--s5);
    }
    .col {
      display: contents;
    }
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s5);
    }
    .row {
      flex-wrap: wrap;
    }
    .side {
      width: 100%;
    }
  }
</style>
