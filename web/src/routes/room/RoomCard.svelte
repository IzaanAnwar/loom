<script lang="ts">
  import type { NowCard } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { copyText } from '../../lib/copy';
  import { ago } from '../../lib/format';
  import Markdown from '../../lib/Markdown.svelte';
  import { decisionPath, link, workPath } from '../../lib/router.svelte';
  import { diffLines } from './diff';

  /** A decision or a task as the owner acts on it in the room (CER-316, CER-611): compact first, as a chat app's
   *  card is: what it is, who asks, why it matters and the answers; Details opens the situation, the body (rendered
   *  Markdown), a task's values to copy and a wording change side by side, with an answer in the owner's words. */
  let { card, onanswered }: { card: NowCard; onanswered?: () => void } = $props();

  let other = $state('');
  let busy = $state(false);
  let error = $state('');
  let sent = $state<string | null>(null);
  let open = $state(false);

  const task = $derived(card.kind === 'task' || card.kind === 'command');
  const options = $derived(card.options.length ? card.options : task ? ['Done', 'Not now'] : []);
  const KIND: Record<string, string> = { decision: 'Decision', approval: 'Approval', review: 'Review', command: 'Run this', note: 'Note', task: 'Task' };
  const kindWord = $derived(card.gate_for ? `${card.gate_for} gate` : (KIND[card.kind] ?? card.kind));
  const asker = $derived(card.session_name ?? (card.asked_by.startsWith('service:') ? 'loom' : 'An agent'));
  /** A one-line question shows in the compact card; a body (a plan, a runbook) waits behind Details. */
  const question = $derived(card.ask && card.ask !== card.what && card.ask.length <= 200 && !card.ask.includes('\n') ? card.ask : '');
  const body = $derived(card.ask && card.ask !== card.what && !question ? card.ask : '');
  const extra = $derived(!!(body || card.situation || card.fields?.length || card.diff || card.verify || card.descriptions.some(Boolean)));
  const rows = $derived(card.diff ? diffLines(card.diff.before, card.diff.after) : []);

  async function send(answer: string) {
    if (!answer.trim() || busy) return;
    busy = true;
    error = '';
    const ok = await live.resolveDecision(card.id, () => api.answer(card.id, answer.trim()), card.work_id);
    busy = false;
    if (ok) {
      sent = answer.trim();
      other = '';
      onanswered?.();
    } else {
      error = 'Not sent. Try again.';
    }
  }
</script>

<article class="rcard" class:task class:open data-card-decision={card.id} aria-labelledby="rq-{card.id}">
  <header class="top">
    <span class="kind">{kindWord}</span>
    <span class="who">{asker}</span>
    {#if card.work_id}<a class="item" href={workPath(card.work_id)} onclick={link}>{card.work_id}</a>{/if}
    <span class="grow"></span>
    {#if sent}<span class="state answered" data-state="answered">Answered</span>{/if}
    <time datetime={card.opened_at} title={new Date(card.opened_at).toLocaleString()}>{ago(card.opened_at, clock.now)}</time>
  </header>
  <h3 id="rq-{card.id}">{question || card.what}</h3>
  {#if card.why && !task}<p class="why" class:clamp={!open}><span class="tag">Why it matters</span> {card.why}</p>{/if}

  {#if open}
    {#if card.situation}<div class="part"><span class="tag">Now</span><Markdown text={card.situation} /></div>{/if}
    {#if body}<div class="body"><Markdown text={body} cut={900} copy="the text" /></div>{/if}
    {#if card.fields?.length}
      <dl class="fields" aria-label="Values to copy">
        {#each card.fields as f (f.name)}
          <div class="field" data-field={f.name}>
            <dt>{f.name}</dt>
            <dd><code>{f.value}</code></dd>
            <button class="btn small" onclick={() => copyText(f.value, f.name)} aria-label="Copy {f.name}">Copy</button>
          </div>
        {/each}
      </dl>
    {/if}
    {#if card.verify}<p class="verify"><span class="tag">After Done, the agent checks</span><code>{card.verify}</code></p>{/if}
    {#if card.diff}
      <div class="diff" role="group" aria-label="Before and after">
        <div class="col"><h4>Before</h4><pre>{#each rows as r, i (i)}{#if r.side !== 'after'}<span class="ln {r.side === 'before' ? 'del' : ''}">{r.text}</span>{/if}{/each}</pre></div>
        <div class="col"><h4>After</h4><pre>{#each rows as r, i (i)}{#if r.side !== 'before'}<span class="ln {r.side === 'after' ? 'add' : ''}">{r.text}</span>{/if}{/each}</pre></div>
      </div>
    {/if}
    {#if card.also_waiting.length}<p class="waiting">Also waiting: {card.also_waiting.join(', ')}</p>{/if}
  {/if}

  {#if sent}
    <p class="done" role="status">You answered “{sent}”. {task ? 'The agent checks it and closes the task.' : 'The asking session hears it now.'}</p>
  {:else}
    {#if options.length}
      <div class="options" role="group" aria-label="Answers">
        {#each options as o, i (o)}
          <button class="option" class:first={i === 0} disabled={busy} onclick={() => send(o)} title={card.descriptions[i] || undefined}>{o}</button>
        {/each}
      </div>
      {#if open && card.descriptions.some(Boolean)}
        <dl class="descs">
          {#each options as o, i (o)}{#if card.descriptions[i]}<dt>{o}</dt><dd>{card.descriptions[i]}</dd>{/if}{/each}
        </dl>
      {/if}
    {/if}
    {#if open || !options.length}
      <form class="other" onsubmit={(e) => { e.preventDefault(); void send(other); }}>
        <label class="sr" for="ro-{card.id}">Answer in your own words</label>
        <input id="ro-{card.id}" bind:value={other} placeholder={options.length ? 'Or say something else…' : 'Your answer…'} disabled={busy} />
        <button class="btn small" type="submit" disabled={busy || !other.trim()}>Send</button>
      </form>
    {/if}
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <footer>
    <a href={decisionPath(card.id)} onclick={link}>{card.id}</a>
    {#if card.from_pop_up}<span>· its turn waits on you</span>{/if}
    {#if card.reworded}<span>· reworded {card.reworded === 1 ? 'once' : `${card.reworded} times`}</span>{/if}
    <span class="grow"></span>
    <button class="more" onclick={() => (open = !open)} aria-expanded={open} data-details={card.id}>
      {open ? 'Less' : extra ? 'Details and other answer' : 'Other answer'}
    </button>
  </footer>
</article>

<style>
  .rcard {
    display: grid;
    gap: 8px;
    padding: 12px 14px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    min-width: 0;
  }
  .top {
    display: flex;
    align-items: center;
    gap: var(--s2);
    flex-wrap: wrap;
    min-width: 0;
    font-size: var(--text-xs);
  }
  .kind {
    color: var(--text-2);
    font-weight: 600;
    text-transform: capitalize;
  }
  .state {
    padding: 0 7px;
    border-radius: var(--radius-pill);
    background: var(--amber-soft);
    color: var(--amber-ink);
    line-height: 18px;
  }
  .state.answered {
    background: var(--green-soft);
    color: var(--green-ink);
  }
  .item {
    font-family: var(--mono);
    color: var(--text-2);
  }
  .grow {
    flex: 1;
  }
  time,
  footer {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .part,
  .waiting {
    margin: 0;
    font-size: var(--text-sm);
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  .waiting {
    color: var(--text-2);
  }
  .tag {
    display: block;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  h3 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
    line-height: 1.35;
    overflow-wrap: anywhere;
  }
  .who {
    color: var(--text-2);
  }
  .why {
    margin: 0;
    color: var(--text-2);
    font-size: var(--text-sm);
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  .why .tag {
    display: inline;
    color: var(--text-2);
  }
  .why.clamp {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
  }
  .body {
    font-size: var(--text-sm);
    line-height: 1.5;
    min-width: 0;
  }
  .more {
    justify-self: start;
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent-ink);
    font: inherit;
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .fields {
    display: grid;
    gap: 4px;
    margin: 0;
  }
  .field {
    display: grid;
    grid-template-columns: minmax(5ch, max-content) minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--s2);
    padding: 4px 4px 4px var(--s2);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
  dt {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  dd {
    margin: 0;
    min-width: 0;
  }
  dd code,
  .verify code {
    font-family: var(--mono);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .verify {
    margin: 0;
    font-size: var(--text-sm);
  }
  .diff {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--s2);
    min-width: 0;
  }
  .col {
    min-width: 0;
  }
  h4 {
    margin: 0 0 2px;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  .col pre {
    margin: 0;
    padding: var(--s2);
    max-height: 320px;
    overflow: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    font-family: var(--font);
    font-size: var(--text-sm);
    line-height: 1.45;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .ln {
    display: block;
    min-height: 1.45em;
  }
  .ln.del {
    background: var(--red-soft);
    color: var(--red-ink);
  }
  .ln.add {
    background: var(--green-soft);
    color: var(--green-ink);
  }
  .options {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  /* One answer control everywhere: a 6px-radius button, the first one marked. */
  .option {
    min-height: 30px;
    padding: 0 12px;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
  }
  .option:hover:not(:disabled) {
    border-color: var(--accent);
    background: var(--surface-hover);
  }
  .option.first {
    border-color: var(--accent);
  }
  .descs {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: 2px var(--s2);
    margin: 0;
    font-size: var(--text-xs);
  }
  .descs dt {
    font-weight: 600;
  }
  .descs dd {
    color: var(--text-2);
  }
  .other {
    display: flex;
    gap: var(--s2);
  }
  .other input {
    flex: 1;
    min-width: 0;
    height: 32px;
    padding: 0 12px;
    border: 1px solid var(--control-border);
    border-radius: var(--radius);
    background: var(--control-bg);
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
  }
  .done {
    margin: 0;
    color: var(--green-ink);
    font-size: var(--text-sm);
  }
  .error {
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
  footer {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-wrap: wrap;
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
  .other :global(.btn) {
    height: 32px;
  }
  @media (pointer: coarse) {
    .option,
    .other input,
    .other :global(.btn) {
      min-height: 44px;
    }
    .more {
      min-height: 44px;
    }
  }
  @media (max-width: 640px) {
    .diff {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
