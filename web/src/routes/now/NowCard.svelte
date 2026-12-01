<script lang="ts">
  import type { NowCard } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { agoText } from '../../lib/format';
  import { decisionPath, link } from '../../lib/router.svelte';
  import Markdown from '../../lib/Markdown.svelte';

  /** `keys`: the Needs you page answers with number keys, so each option shows its key. */
  /** `title`: the ask's short name, shown first where the card stands alone (the Needs you panel). */
  let {
    card,
    onanswered,
    onsending,
    keys = false,
    title,
    busy = $bindable(false),
    locked = false,
  }: {
    card: NowCard;
    onanswered?: () => void;
    onsending?: (id: string) => void;
    keys?: boolean;
    title?: string;
    busy?: boolean;
    locked?: boolean;
  } = $props();
  /** The page is sending an answer to this ask from a key or chip: the panel waits too. */
  const off = $derived(busy || locked);
  const isTask = $derived(card.kind === 'task' || card.kind === 'command');
  const whyShown = $derived(!!card.why && card.why.trim() !== (card.unblocks ?? '').trim());
  /** Markdown characters shown before Show all: a plan's table head and first rows, a question in full. */
  const ASK_CUT = 900;
  const CUT = 400;
  /** A one-line question reads as a heading; a longer body as text. */
  const SHORT = 160;

  let other = $state('');
  let error = $state('');

  /** CER-637: the owner's own Approve and create on a plan an agent approved for them; their answer is the one that counts. */
  async function approve() {
    if (off || !card.work_id) return;
    onsending?.(card.id);
    busy = true;
    error = '';
    const work = card.work_id;
    const ok = await live.resolveDecision(card.id, () => api.approvePlan(work, card.id), work);
    busy = false;
    if (ok) {
      live.toast(`The plan's items are created under ${work}`, 'info');
      onanswered?.();
    } else {
      error = 'Not created. Try again.';
    }
  }

  async function send(answer: string) {
    if (!answer.trim() || off) return;
    onsending?.(card.id);
    busy = true;
    error = '';
    const ok = await live.resolveDecision(card.id, () => api.answer(card.id, answer.trim()), card.work_id);
    busy = false;
    if (ok) {
      other = '';
      onanswered?.();
    } else {
      error = 'Not sent. Try again.';
    }
  }
</script>

<article class="card" data-now={card.id} aria-labelledby="q-{card.id}">
  {#if title}<p class="title">{title}</p>{/if}
  <p class="context">{card.context}</p>
  {#if card.situation}<div class="part" data-part="situation"><span class="tag">Now</span><Markdown text={card.situation} cut={CUT} /></div>{/if}
  {#if whyShown || (card.why && !title)}<div class="part" data-part="why"><span class="tag">Why it matters</span><Markdown text={card.why} cut={CUT} /></div>{/if}
  <h3 id="q-{card.id}" class="sr">{title ?? card.id}</h3>
  <div class="ask" class:prose={card.ask.length > SHORT}><Markdown text={card.ask} cut={ASK_CUT} copy="the question" /></div>
  {#if card.also_waiting.length}
    <p class="waiting">Also waiting: {card.also_waiting.join(', ')}</p>
  {/if}
  {#if card.owner_confirms}
    <div class="confirm" role="group" aria-label="Your approval" data-owner-confirms>
      <p>{card.answer_from?.handle ?? 'An agent'} approved for you. Items are only created when you approve.</p>
      <button class="option first" disabled={off} onclick={approve} data-option="1">
        <span class="label">{#if keys}<kbd aria-hidden="true">1</kbd>{/if}Approve and create</span>
      </button>
    </div>
  {:else}
  {#if !card.options.length && isTask}
    <div class="options" role="group" aria-label="Answers">
      <button class="option first" disabled={off} onclick={() => send('Done')} data-option="1">
        <span class="label">{#if keys}<kbd aria-hidden="true">1</kbd>{/if}Done</span>
      </button>
    </div>
  {/if}
  {#if card.options.length}
    <div class="options" role="group" aria-label="Answers">
      {#each card.options as o, i (o)}
        <button class="option" class:first={i === 0} disabled={off} onclick={() => send(o)} data-option={i + 1}>
          <span class="label">{#if keys && i < 9}<kbd aria-hidden="true">{i + 1}</kbd>{/if}{o}</span>
          {#if card.descriptions[i]}<span class="desc">{card.descriptions[i]}</span>{/if}
        </button>
      {/each}
    </div>
  {/if}
  <form class="other" onsubmit={(e) => { e.preventDefault(); void send(other); }}>
    <label class="sr" for="other-{card.id}">Answer in your own words</label>
    <input id="other-{card.id}" data-other bind:value={other} placeholder={card.options.length ? 'Or say something else…' : 'Your answer…'} disabled={off} />
    <button class="btn small" type="submit" disabled={off || !other.trim()}>Send</button>
  </form>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <footer>
    <a href={decisionPath(card.id)} onclick={link}>{card.id}</a>
    <span>·</span>
    <span>asked {agoText(card.opened_at, clock.now)}</span>
    {#if card.from_pop_up}<span>· its turn waits on you</span>{/if}
    {#if card.reworded}<span>· reworded {card.reworded === 1 ? 'once' : `${card.reworded} times`} for you</span>{/if}
  </footer>
</article>

<style>
  .card {
    display: grid;
    gap: 10px;
    padding: 14px 16px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    min-width: 0;
  }
  .title {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
    color: var(--text);
  }
  .context {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .part {
    margin: 0;
    font-size: var(--text-sm);
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  .part .tag {
    display: block;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-2);
  }
  .ask {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
    line-height: 1.4;
    overflow-wrap: anywhere;
  }
  .ask.prose {
    font-weight: 400;
    font-size: var(--text-sm);
    line-height: 1.5;
  }
  .waiting {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .options {
    display: grid;
    gap: 6px;
  }
  .option {
    display: grid;
    gap: 2px;
    text-align: left;
    padding: 10px 12px;
    min-height: 44px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-raised);
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }
  .option:hover:not(:disabled) {
    border-color: var(--accent);
  }
  .option.first {
    border-color: var(--accent);
  }
  .option .label {
    font-weight: 600;
    display: inline-flex;
    align-items: baseline;
    gap: 6px;
  }
  kbd {
    font: 500 var(--text-xs) var(--mono);
    color: var(--text-2);
    border: 1px solid var(--line);
    border-radius: 3px;
    padding: 0 4px;
  }
  .option .desc {
    font-size: var(--text-sm);
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .other {
    display: flex;
    gap: 6px;
    min-width: 0;
  }
  .other input {
    background: var(--surface-sunken);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    color: var(--text);
    flex: 1;
    min-width: 0;
    height: 32px;
    padding: 0 12px;
  }
  .other :global(.btn) {
    height: 32px;
  }
  @media (pointer: coarse) {
    .other input,
    .other :global(.btn) {
      height: 44px;
    }
  }
  footer {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .error {
    margin: 0;
    color: var(--danger-ink, var(--text));
    font-size: var(--text-sm);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
</style>
