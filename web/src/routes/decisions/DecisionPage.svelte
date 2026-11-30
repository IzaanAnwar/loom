<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { link, runPath, workPath } from '../../lib/router.svelte';
  import { agoText, safeUrl, shortRun } from '../../lib/format';
  import { clock } from '../../lib/clock.svelte';
  import { answerSource, contextHref } from '../../lib/provenance';
  import { throttle } from '../../lib/throttle';
  import type { DecisionView } from '../../lib/types';
  import DecisionItem from '../board/DecisionItem.svelte';
  import Crumbs from '../shared/Crumbs.svelte';
  import Timeline from '../shared/Timeline.svelte';

  let { id }: { id: string } = $props();

  let view = $state<DecisionView | null>(null);
  let error = $state<string | null>(null);
  let req = 0;

  async function load() {
    const mine = ++req;
    try {
      const v = await api.decision(id);
      if (mine !== req) return;
      view = v;
      error = null;
    } catch (e) {
      if (mine === req) error = (e as Error).message;
    }
  }
  const later = throttle(() => void load(), 300);

  onMount(() => void load());

  let replacing = $state(false);
  let newAnswer = $state('');
  let reason = $state('');
  let busy = $state(false);
  let failure = $state<string | null>(null);

  async function supersede(answer: string, why: string) {
    busy = true;
    failure = null;
    try {
      await api.supersede(id, answer, why);
      replacing = false;
      newAnswer = '';
      reason = '';
      await load();
    } catch (e) {
      failure = (e as Error).message;
    } finally {
      busy = false;
    }
  }
  const steps = $derived(view?.answers ?? []);

  async function approve() {
    const work = view?.decision.work_id;
    if (!work) return;
    busy = true;
    failure = null;
    const ok = await live.resolveDecision(id, () => api.approvePlan(work, id), work);
    busy = false;
    if (ok) live.toast(`The plan's items are created under ${work}`, 'info');
    await load();
  }

  $effect(() => {
    if (live.lastEvent?.decision_id === id) later();
  });
</script>

<main class="page" data-page="decision" data-id={id}>
  <Crumbs trail={[{ label: 'Needs you', href: '/needs' }, { label: id }]} />
  {#if view}
    {@const d = view.decision}
    <DecisionItem {d} showWork={false} confirms={view.owner_confirms} />
    {#if view.owner_confirms && d.work_id}
      <section class="confirm" aria-label="Your approval" data-owner-confirms>
        <p>{d.answer_from?.handle ?? 'An agent'} approved for you. Items are only created when you approve.</p>
        <button class="btn primary small" disabled={busy} onclick={approve}>Approve and create</button>
      </section>
    {/if}
    <dl class="facts">
      {#if view.work}
        <dt>Item</dt>
        <dd><a href={workPath(view.work.id)} onclick={link}><span class="mono">{view.work.id}</span> {view.work.title}</a></dd>
      {/if}
      <dt>Asked by</dt>
      <dd>
        {d.asked_by}
        {#if d.run_id}·
          <a href={runPath(d.run_id)} onclick={link}>run <span class="mono">{shortRun(d.run_id)}</span></a>{/if}
      </dd>
      {#if d.gate_for}<dt>Gate</dt><dd>Holds {view.work?.id ?? 'the item'} before {d.gate_for}</dd>{/if}
      {#if d.answer && d.answer_from}
        {@const f = d.answer_from}
        {@const href = contextHref(f.context)}
        <dt>{view.owner_confirms ? 'Relayed answer' : 'Answered'}</dt>
        <dd data-answer-from={f.via}>
          “{d.answer}” by {answerSource(f)}{#if d.answered_at}&nbsp;· <span title={d.answered_at}>{agoText(d.answered_at, clock.now)}</span>{/if}
          {#if f.context}&nbsp;· context {#if href}<a href={safeUrl(href)}>{f.context}</a>{:else}{f.context}{/if}{/if}
          {#if f.replaced}<div class="muted">replaced “{f.replaced}”: {f.reason}</div>{/if}
        </dd>
      {/if}
    </dl>

    {#if view.conflicts?.length}
      <section class="conflicts" aria-label="Conflicting answers" data-conflicts={view.conflicts.length}>
        <h2>Conflicting answers</h2>
        {#each view.conflicts as c, i (i)}
          <div class="conflict">
            <p>
              {#if c.kind === 'same_question'}<a href="/decisions/{c.other}" onclick={link} class="mono">{c.other}</a> asked the same and was answered differently.{:else}A later answer disagreed with this one.{/if}
            </p>
            <ul>
              <li><strong>“{c.standing}”</strong> <span class="muted">{c.standing_from ? answerSource(c.standing_from) : ''} · standing</span></li>
              <li><strong>“{c.other_answer}”</strong> <span class="muted">{c.other_from ? answerSource(c.other_from) : ''}{c.other_from?.context ? ` · context ${c.other_from.context}` : ''}</span></li>
            </ul>
            {#if c.kind === 'later_answer'}
              <div class="row">
                <button class="btn small" disabled={busy} onclick={() => supersede(c.standing, `kept "${c.standing}" over "${c.other_answer}" on the board`)}>Keep “{c.standing}”</button>
                <button class="btn small primary" disabled={busy} onclick={() => supersede(c.other_answer, `took "${c.other_answer}" over "${c.standing}" on the board`)}>Use “{c.other_answer}”</button>
              </div>
            {/if}
          </div>
        {/each}
      </section>
    {/if}

    {#if steps.length > 1}
      <section aria-label="Answers" class="answers">
        <h2>Answers</h2>
        <ol>
          {#each steps as s, i (i)}
            <li data-step={s.kind}>
              <span class="chip {s.kind === 'conflict' ? 'warning' : ''}">{s.kind}</span>
              “{s.answer}” <span class="muted">by {answerSource(s.from)} · {agoText(s.at, clock.now)}{s.from.reason ? ` · ${s.from.reason}` : ''}</span>
            </li>
          {/each}
        </ol>
      </section>
    {/if}

    {#if d.answer && d.state !== 'dropped'}
      {#if replacing}
        <form class="replace" onsubmit={(e) => { e.preventDefault(); if (newAnswer.trim() && reason.trim()) void supersede(newAnswer.trim(), reason.trim()); }}>
          <label>New answer <input bind:value={newAnswer} required /></label>
          <label>Why <input bind:value={reason} required placeholder="answered by mistake, changed my mind…" /></label>
          <div class="row">
            <button type="button" class="btn ghost small" onclick={() => (replacing = false)}>Cancel</button>
            <button class="btn primary small" disabled={busy || !newAnswer.trim() || !reason.trim()}>Replace the answer</button>
          </div>
        </form>
      {:else}
        <div><button class="btn ghost small" onclick={() => (replacing = true)}>Replace the answer…</button></div>
      {/if}
    {/if}
    {#if failure}<p class="missing" role="alert">{failure}</p>{/if}
    <Timeline events={view.events} />
  {:else if error}
    <p class="missing" role="alert">{id}: {error}</p>
  {:else}
    <div class="skeleton" aria-busy="true" aria-label="Loading {id}"></div>
  {/if}
</main>

<style>
  .page {
    max-width: 760px;
    padding: 16px 24px 48px;
    display: grid;
    gap: 16px;
    grid-template-columns: minmax(0, 1fr);
  }
  .page :global(.crumbs) {
    margin-bottom: 0;
  }
  .facts {
    display: grid;
    grid-template-columns: 96px minmax(0, 1fr);
    gap: 4px 12px;
    margin: 0;
    font-size: var(--text-sm);
  }
  dt {
    color: var(--muted);
    font-weight: 600;
  }
  dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  h2 {
    margin: 0 0 6px;
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .confirm {
    margin-top: -4px;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
    padding: 10px 12px;
    border: 1px solid var(--warning);
    border-radius: var(--radius);
    background: var(--warning-soft);
  }
  @media (pointer: coarse) {
    .confirm :global(.btn) {
      height: 44px;
      padding: 0 12px;
    }
  }
  .confirm p {
    flex: 1 1 280px;
    margin: 0;
    font-size: var(--text-sm);
  }
  .conflicts {
    padding: 10px 12px;
    border: 1px solid var(--warning);
    border-radius: var(--radius);
    background: var(--warning-soft);
  }
  .conflict p {
    margin: 0 0 4px;
    font-size: var(--text-sm);
  }
  .conflicts ul,
  .answers ol {
    margin: 0 0 8px;
    padding-left: 18px;
    font-size: var(--text-sm);
    display: grid;
    gap: 3px;
  }
  .row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  .replace {
    display: grid;
    gap: 8px;
    font-size: var(--text-sm);
  }
  .replace label {
    display: grid;
    gap: 2px;
    color: var(--muted);
  }
  .missing {
    margin: 0;
    padding: 8px 12px;
    border-radius: var(--radius);
    color: var(--critical-ink);
    background: var(--critical-soft);
  }
  .skeleton {
    height: 120px;
    border-radius: var(--radius);
    background: var(--control-bg);
  }
  @media (max-width: 640px) {
    .page {
      padding: 12px 16px 32px;
    }
  }
</style>
