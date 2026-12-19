<script lang="ts">
  import { onMount } from 'svelte';
  import PageHeader from '../../shell/PageHeader.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { agoText, safeUrl } from '../../lib/format';
  import { link, workPath } from '../../lib/router.svelte';
  import { throttle } from '../../lib/throttle';
  import ShippingOverview from './ShippingOverview.svelte';
  import type { ProofKey, ProofMark, ServiceTrain, Train, TrainState } from '../../lib/types';

  let train = $state<Train | null>(null);
  let error = $state<string | null>(null);
  let req = 0;

  async function load() {
    const mine = ++req;
    try {
      const t = await api.train();
      if (mine !== req) return;
      train = t;
      error = null;
    } catch (e) {
      if (mine === req) error = (e as Error).message;
    }
  }
  const later = throttle(() => void load(), 800);
  onMount(() => void load());
  $effect(() => {
    const t = live.lastEvent?.type;
    if (t && /^(pr|release|evidence|council|install|work\.stage|decision)\b/.test(t)) later();
  });

  const COLS: { key: ProofKey; label: string; short: string }[] = [
    { key: 'review', label: 'Review on head', short: 'Review' },
    { key: 'ci', label: 'CI on head', short: 'CI' },
    { key: 'qa_deploy', label: 'QA deploy', short: 'QA' },
    { key: 'qa_verified', label: 'QA verified', short: 'Verified' },
    { key: 'deploy_audit', label: 'Deploy audit', short: 'Audit' },
    { key: 'rollout', label: 'Rollout order', short: 'Order' },
  ];
  const WORD: Record<ProofMark, string> = { yes: 'proved', no: 'missing', na: 'not needed' };
  const STATE: Record<TrainState, string> = { ready: 'Ready to tag', ready_after: 'Ready after', blocked: 'Blocked', empty: 'Nothing to ship' };
  const TONE: Record<TrainState, string> = { ready: 'ok', ready_after: 'warning', blocked: 'critical', empty: '' };

  const shipping = $derived.by(() => {
    const t = train;
    if (!t) return [];
    const at = (k: string) => {
      const i = t.order.indexOf(k);
      return i < 0 ? 99 : i;
    };
    return t.services.filter((s) => s.state !== 'empty').sort((a, b) => at(a.key) - at(b.key) || a.key.localeCompare(b.key));
  });
  const idle = $derived(train?.services.filter((s) => s.state === 'empty') ?? []);
  /** An order only means something once a service waits on another. */
  const ordered = $derived(shipping.some((s) => s.after.length));
  const cell = (s: ServiceTrain, id: string, key: ProofKey) => s.items.find((i) => i.id === id)?.matrix.cells.find((c) => c.key === key);
  let open = $state<Record<string, boolean>>({});
  const SHOWN = 4;
  /** LOOM-582: the service blocks shown, by the overview's filter. */
  let filter = $state<'all' | 'blocked' | 'ready'>('all');
  const shown = $derived(
    shipping.filter((s) => filter === 'all' || (filter === 'blocked' ? s.state === 'blocked' : s.state === 'ready' || s.state === 'ready_after')),
  );
</script>

<main data-page="train">
  <PageHeader title="Shipping" icon="rocket" sub="what each service would ship if tagged now" />
  <div class="page">
    <p class="muted lead">Every item merged since each service's prod tag, with its proof, and the order to tag in; <code>loom train</code> prints the same.</p>

    {#if train}
      <ShippingOverview {train} bind:filter />
      <section class="order" aria-label="Tag order" data-order={train.order.join(',')}>
        {#if train.order.length && ordered}
          <span class="muted">Tag in this order</span>
          {#each train.order as k, i (k)}
            {#if i}<Icon name="right" size={12} />{/if}
            <a class="step" href="#svc-{k}">{k}</a>
          {/each}
        {:else if train.order.length}
          <span class="muted">Any order: no service waits on another</span>
          {#each train.order as k (k)}<a class="step" href="#svc-{k}">{k}</a>{/each}
        {:else}
          <span class="muted">Nothing merged since any service's prod tag.</span>
        {/if}
        {#if train.cycle.length}
          <span class="chip critical">No order: {train.cycle.join(', ')} wait on each other</span>
        {/if}
      </section>

      {#each shown as s (s.key)}
        <section class="svc" id="svc-{s.key}" data-service={s.key} data-state={s.state} aria-labelledby="h-{s.key}">
          <header>
            <h2 id="h-{s.key}">{s.key}</h2>
            <span class="muted since">
              {#if s.tag}since <span class="mono">{s.tag}</span>{#if s.tagged_at}<span>&nbsp;· {agoText(s.tagged_at, clock.now)}</span>{/if}{:else}no prod tag recorded yet{/if}
            </span>
            <span class="grow"></span>
            <span class="chip {TONE[s.state]}" data-verdict={s.state}>{STATE[s.state]}{#if s.state === 'ready_after'}&nbsp;{s.after.join(', ')}{/if}</span>
          </header>

          {#if s.reasons.length}
            <ul class="reasons" aria-label="What stands in the way">
              {#each open[s.key] ? s.reasons : s.reasons.slice(0, SHOWN) as r, i (i)}
                <li><span class="x"><Icon name="x" size={11} /></span>{r}</li>
              {/each}
              {#if s.reasons.length > SHOWN}
                <li><button class="btn ghost small" onclick={() => (open[s.key] = !open[s.key])}>{open[s.key] ? 'Show fewer' : `Show ${s.reasons.length - SHOWN} more`}</button></li>
              {/if}
            </ul>
          {/if}

          {#if s.items.length}
            <table class="items">
              <thead>
                <tr>
                  <th>Item</th>
                  {#each COLS as c (c.key)}<th class="m" title={c.label}>{c.short}</th>{/each}
                  <th class="prs-h">PRs</th>
                </tr>
              </thead>
              <tbody>
                {#each s.items as i (i.id)}
                  <tr data-item={i.id} data-ready={i.matrix.ready}>
                    <td class="it">
                      <a href="{workPath(i.id)}#matrix" onclick={link}><span class="mono">{i.id}</span> <span class="title">{i.title}</span></a>
                      {#if i.next}<span class="next muted" data-next={i.next.owes}>{i.next.what}{i.next.owes === 'owner' ? ' (owner)' : i.next.who ? ` (${i.next.who})` : ''}</span>{/if}
                    </td>
                    {#each COLS as c (c.key)}
                      {@const x = cell(s, i.id, c.key)}
                      <td class="m" data-cell={c.key}>
                        {#if x}
                          <span class="mark {x.mark}" title="{c.label}: {WORD[x.mark]} · {x.text}" aria-label="{c.label}: {WORD[x.mark]}">
                            {#if x.mark === 'yes'}<Icon name="check" size={11} />{:else if x.mark === 'no'}<Icon name="x" size={11} />{:else}n/a{/if}
                          </span>
                          <span class="sm">{c.short}</span>
                        {/if}
                      </td>
                    {/each}
                    <td class="prs">
                      {#each i.prs as p (p.url)}<a class="mono" href={safeUrl(p.url)} target="_blank" rel="noopener noreferrer">{p.label}</a>{/each}
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {/if}

          <details class="rollback" data-rollback={s.rollback.steps.length}>
            <summary>
              {#if s.rollback.steps.length}
                Rollback: {s.rollback.steps.length} step{s.rollback.steps.length === 1 ? '' : 's'} back to <span class="mono">{s.rollback.to ?? 'the tag in prod'}</span>
              {:else}
                Rollback: no steps configured <span class="muted">· add <code>[rollback] {s.key}</code> to loom.toml</span>
              {/if}
              {#each s.rollback.notes.filter((n) => !n.noted) as n (n.pr)}
                <span class="chip critical" title="A plain revert can't undo it: record evidence flagged rollback_note">{n.work_id} needs a rollback note</span>
              {/each}
            </summary>
            {#if s.rollback.steps.length}
              <ol>
                {#each s.rollback.steps as step, i (i)}<li>{step}</li>{/each}
              </ol>
              <p class="muted note">loom only records these; a person runs them, with the owner's go for prod.</p>
            {/if}
            {#if s.rollback.notes.length}
              <ul class="notes">
                {#each s.rollback.notes as n (n.pr)}
                  <li><a class="mono" href={workPath(n.work_id)} onclick={link}>{n.work_id}</a> · {n.pr}: a revert can't undo it · {n.noted ? 'rollback note on file' : 'no rollback note yet'}</li>
                {/each}
              </ul>
            {/if}
          </details>

          {#if s.untracked.length}
            <div class="untracked">
              <h3>Merged with no item <span class="muted">{s.untracked.length}</span></h3>
              <ul>
                {#each s.untracked as p (p.url)}
                  <li><a class="mono" href={safeUrl(p.url)} target="_blank" rel="noopener noreferrer">{p.label}</a> <span class="title">{p.title ?? ''}</span>{#if p.author}<span class="muted">&nbsp;· {p.author}</span>{/if}</li>
                {/each}
              </ul>
            </div>
          {/if}
        </section>
      {/each}

      {#if idle.length}
        <p class="muted idle">Nothing to ship: {idle.map((s) => s.key).join(', ')}.</p>
      {/if}
    {:else if error}
      <p class="missing" role="alert">Release train: {error}</p>
    {:else}
      <div class="skeleton" aria-busy="true" aria-label="Loading the release train"></div>
    {/if}
  </div>
</main>

<style>
  .rollback {
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .rollback summary {
    cursor: pointer;
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: baseline;
  }
  .rollback ol,
  .rollback .notes {
    margin: var(--s2) 0 0;
    padding-left: 20px;
  }
  .rollback li {
    overflow-wrap: anywhere;
  }
  .rollback .note {
    margin: var(--s1) 0 0;
  }
  .page {
    max-width: 1040px;
    padding: 16px 24px 48px;
    display: grid;
    gap: 20px;
    grid-template-columns: minmax(0, 1fr);
  }
  .lead {
    margin: -12px 0 0;
    font-size: var(--text-md);
  }
  .order {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .step {
    padding: 1px 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius-pill);
    color: var(--fg);
    font-weight: 500;
  }
  .step:hover {
    text-decoration: none;
    background: var(--surface-hover);
  }
  .svc {
    min-width: 0;
    display: grid;
    gap: var(--s3);
    padding-top: var(--s4);
    border-top: 1px solid var(--line);
  }
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s2);
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  h3 {
    margin: 0 0 4px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--muted);
  }
  .since {
    font-size: var(--text-sm);
  }
  .grow {
    flex: 1;
  }
  .reasons,
  .untracked ul {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: 3px;
    font-size: var(--text-sm);
  }
  .reasons li {
    display: flex;
    gap: var(--s2);
    align-items: baseline;
    min-width: 0;
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .x {
    display: inline-flex;
    color: var(--critical-ink);
    flex: none;
  }
  table {
    width: 100%;
    table-layout: fixed;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th.prs-h {
    width: 150px;
  }
  th {
    text-align: left;
    font-weight: 600;
    color: var(--muted);
    padding: 4px 8px 4px 0;
    border-bottom: 1px solid var(--divider);
    white-space: nowrap;
  }
  td {
    padding: 6px 8px 6px 0;
    border-bottom: 1px solid var(--divider);
    vertical-align: middle;
  }
  th.m,
  td.m {
    width: 60px;
    text-align: center;
  }
  .it a {
    display: flex;
    gap: 6px;
    color: inherit;
    min-width: 0;
  }
  .it .mono {
    flex: none;
    white-space: nowrap;
  }
  .it a:hover .title {
    color: var(--primary);
  }
  .title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .prs {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .prs a + a {
    margin-left: 6px;
  }
  .mark {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 22px;
    height: 18px;
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    color: var(--muted);
  }
  .mark.yes {
    color: var(--success-ink);
    background: var(--success-soft);
  }
  .mark.no {
    color: var(--critical-ink);
    background: var(--critical-soft);
  }
  .sm {
    display: none;
  }
  .idle {
    margin: 0;
    font-size: var(--text-sm);
  }
  .missing {
    margin: 0;
    padding: 8px 12px;
    border-radius: var(--radius);
    color: var(--critical-ink);
    background: var(--critical-soft);
  }
  .skeleton {
    height: 160px;
    border-radius: var(--radius);
    background: var(--control-bg);
  }
  @media (max-width: 640px) {
    .page {
      padding: 16px 16px 32px;
    }
    thead {
      display: none;
    }
    table,
    tbody,
    tr,
    td {
      display: block;
    }
    tr {
      display: flex;
      flex-wrap: wrap;
      gap: 4px 6px;
      padding: 8px 0;
      border-bottom: 1px solid var(--divider);
    }
    td {
      border: 0;
      padding: 0;
    }
    td.it {
      flex: 1 0 100%;
    }
    td.m {
      width: auto;
      display: inline-flex;
      align-items: center;
      gap: 3px;
    }
    .sm {
      display: inline;
      font-size: var(--text-xs);
      color: var(--muted);
    }
    .prs {
      flex: 1 0 100%;
      white-space: normal;
    }
    .title {
      white-space: normal;
    }
  }
  .it .next {
    display: block;
    font-size: 12px;
    overflow-wrap: anywhere;
  }
</style>
