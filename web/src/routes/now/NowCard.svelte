<script lang="ts">
  import type { NowCard } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { copyText } from '../../lib/copy';
  import { agoText } from '../../lib/format';
  import { STAGE_LABEL } from '../../lib/stages';
  import { decisionPath, link, workPath } from '../../lib/router.svelte';
  import Markdown from '../../lib/Markdown.svelte';
  import { diffLines } from '../room/diff';

  /** CER-645: the one ask card every page shows (Needs you, the room, the decision and item pages). It stands alone:
   *  the question as a headline, what it is about and who asks, why it matters (always), the situation, what a merge
   *  gate's PR gives you to judge, a task's values to copy, before and after, your earlier answers, whether its asker
   *  is still there, the answers with what each does, Explain more, and the commands that are for agents folded.
   *  `keys`: Needs you answers with number keys, so each option shows its key. `compact`: the room's card, which
   *  opens its details on demand. */
  let {
    card,
    onanswered,
    onsending,
    keys = false,
    compact = false,
    busy = $bindable(false),
    locked = false,
  }: {
    card: NowCard;
    onanswered?: () => void;
    onsending?: (id: string) => void;
    keys?: boolean;
    compact?: boolean;
    busy?: boolean;
    locked?: boolean;
  } = $props();
  /** The page is sending an answer to this ask from a key or chip: the card waits too. */
  const off = $derived(busy || locked);
  const isTask = $derived(card.kind === 'task' || card.kind === 'command');
  /** D-1023: a gate is never dropped from here; only the owner's answer clears it. */
  const stillNeeded = $derived(card.still_needed && !card.gate_for);
  const options = $derived(card.options.length ? card.options : isTask ? ['Done'] : []);
  const KIND: Record<string, string> = { decision: 'Question', approval: 'Approval', review: 'Review', command: 'Run this', note: 'Note', task: 'Task' };
  const kindWord = $derived(card.gate_for ? `${card.gate_for[0].toUpperCase()}${card.gate_for.slice(1)} gate` : (KIND[card.kind] ?? card.kind));
  /** Markdown characters shown before Show all: a plan's table head and first rows, a question in full. */
  const ASK_CUT = 900;
  const CUT = 400;
  /** The ask's body, when it says more than the headline. A gate's is the panel below. */
  const body = $derived(!card.gate && card.ask_plain.trim() && card.ask_plain.trim() !== card.headline.trim() ? card.ask_plain : '');
  const rows = $derived(card.diff ? diffLines(card.diff.before, card.diff.after) : []);
  const details = $derived(
    !!(body || card.situation || card.fields?.length || card.diff || card.verify || card.gate || card.earlier?.length || card.descriptions.some(Boolean)),
  );

  let open = $state(false);
  const full = $derived(!compact || open);
  let other = $state('');
  let error = $state('');
  let sent = $state<string | null>(null);
  let explaining = $state(false);
  let explained = $state(false);
  let dropping = $state(false);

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
      sent = answer.trim();
      other = '';
      onanswered?.();
    } else {
      error = 'Not sent. Try again.';
    }
  }

  /** Explain more: the asker rewords it in plain words; the ask stays here, marked. */
  async function explain() {
    if (off || explaining) return;
    explaining = true;
    error = '';
    try {
      await api.explain(card.id);
      explained = true;
    } catch {
      error = 'The request did not reach the asker. Try again.';
    } finally {
      explaining = false;
    }
  }

  async function drop() {
    if (off) return;
    busy = true;
    const ok = await live.resolveDecision(card.id, () => api.drop(card.id), card.work_id);
    busy = false;
    if (ok) onanswered?.();
    else error = 'Not dropped. Try again.';
  }

  /** A local screenshot loads from the reader's raw files; a link stays a link. */
  function shot(p: string): { src: string | null; href: string } {
    if (/^https?:\/\//.test(p)) return { src: null, href: p };
    const enc = p.split('/').map(encodeURIComponent).join('/');
    return { src: `/api/docs/file${enc}`, href: `/docs?path=${enc}` };
  }
  const CI_WORD: Record<string, string> = { green: 'Checks green', red: 'Checks failing', running: 'Checks running', none: 'No checks ran' };
</script>

<article class="card" class:compact data-now={card.id} data-card-decision={card.id} aria-labelledby="q-{card.id}">
  <header class="top">
    <span class="kind">{kindWord}</span>
    {#if card.work}
      <span class="about" data-about
        >About <a href={workPath(card.work.id)} onclick={link}>{card.work.id}</a> {card.work.title} · {card.work.stage ? STAGE_LABEL[card.work.stage] : card.work.state} · {card.asker}</span
      >
    {:else}
      <span class="about" data-about>From {card.asker}</span>
    {/if}
    <span class="grow"></span>
    {#if sent}<span class="state" data-state="answered">Answered</span>{/if}
    <time datetime={card.opened_at} title={new Date(card.opened_at).toLocaleString()}>{agoText(card.opened_at, clock.now)}</time>
  </header>

  <h3 id="q-{card.id}" class="headline">{card.headline}</h3>
  {#if card.origin}<p class="origin" data-origin>{card.origin}</p>{/if}

  {#if card.liveness || card.explain_asked || explained || stillNeeded || card.passed_by || card.held}
    <ul class="flags">
      {#if card.passed_by}<li class="warn" data-passed-by>Earlier {card.passed_by}; merge gates are yours now, so it waits for your answer</li>{/if}
      {#if card.held}<li data-held>You said “{card.held.said}” {agoText(card.held.at, clock.now)}; {card.held.told ? 'the builder was told' : 'no session holds its PR, so nobody was told'}</li>{/if}
      {#if card.explain_asked || explained}<li data-explain-asked>You asked for a plainer explanation{card.explain_asked ? ` ${agoText(card.explain_asked, clock.now)}` : ''}; the asker rewords it here</li>{/if}
      {#if card.liveness || stillNeeded}
        <li class="warn" data-liveness={card.liveness ? '' : undefined} data-still-needed={stillNeeded ? '' : undefined}>
          <span>{[card.liveness ? `${card.liveness}.` : '', stillNeeded ? `Open ${agoText(card.opened_at, clock.now).replace(' ago', '')}: is it still needed?` : ''].filter(Boolean).join(' ')}</span>
          {#if stillNeeded}
            {#if dropping}
              <span class="acts"><button class="btn small" disabled={off} onclick={drop}>Drop it</button><button class="btn small" onclick={() => (dropping = false)}>Keep it</button></span>
            {:else}
              <button class="btn small" disabled={off} onclick={() => (dropping = true)}>No longer needed</button>
            {/if}
          {/if}
        </li>
      {/if}
    </ul>
  {/if}

  <div class="part why" data-part="why">
    <span class="tag">Why it matters{#if !card.why_given}<span class="hint">&nbsp;· loom filled this in from the item</span>{/if}</span>
    <Markdown text={card.why} cut={CUT} />
  </div>

  {#if full}
    {#if card.situation}<div class="part" data-part="situation"><span class="tag">Now</span><Markdown text={card.situation} cut={CUT} /></div>{/if}

    {#if card.gate}
      {@const g = card.gate}
      <section class="gate" data-gate aria-label="What the PR holds">
        <p class="pr"><a href={g.pr_url} target="_blank" rel="noopener noreferrer">{g.pr_label}</a>{#if g.pr_title}<span>{g.pr_title}</span>{/if}</p>
        <p class="reason">{g.reason}</p>
        {#if g.summary?.length}
          <ul class="summary" aria-label="What it does">{#each g.summary as l, i (i)}<li>{l}</li>{/each}</ul>
        {/if}
        <dl class="facts">
          <div><dt>Review</dt><dd class:ok={g.review_ok} class:bad={!g.review_ok}>{g.review}{g.rounds ? ` · ${g.rounds} ${g.rounds === 1 ? 'round' : 'rounds'}` : ''}</dd></div>
          <div><dt>Checks</dt><dd class:ok={g.ci === 'green'} class:bad={g.ci === 'red'}>{CI_WORD[g.ci] ?? g.ci}</dd></div>
          {#if g.files_changed != null}<div><dt>Files</dt><dd>{g.files_changed} changed{g.matched?.length ? `; ${g.matched.length} behind this gate` : ''}</dd></div>{/if}
        </dl>
        {#if g.matched?.length}
          <ul class="files" aria-label="Files behind this gate">{#each g.matched as f (f)}<li><code>{f}</code></li>{/each}</ul>
        {/if}
        {#if g.ui}
          {#if g.screenshots?.length}
            <div class="shots" aria-label="Screenshots">
              {#each g.screenshots as p (p)}
                {@const s = shot(p)}
                <a class="shot" href={s.href} onclick={s.src ? link : undefined} target={s.src ? undefined : '_blank'} rel="noopener noreferrer">
                  {#if s.src}<img src={s.src} alt="Screenshot {p.split('/').pop()}" loading="lazy" />{:else}{p}{/if}
                </a>
              {/each}
            </div>
          {:else}
            <p class="warn-line" data-no-shots>No screenshots on the item yet. Ask for them with Explain more before you approve.</p>
          {/if}
        {/if}
      </section>
    {/if}

    {#if body}<div class="ask"><Markdown text={body} cut={ASK_CUT} copy="the question" /></div>{/if}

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
    {#if card.verify}<p class="verify" data-verify><span class="tag">After Done, the agent checks</span><code>{card.verify}</code></p>{/if}
    {#if card.diff}
      <div class="diff" role="group" aria-label="Before and after">
        <div class="col"><h4>Before</h4><pre>{#each rows as r, i (i)}{#if r.side !== 'after'}<span class="ln {r.side === 'before' ? 'del' : ''}">{r.text}</span>{/if}{/each}</pre></div>
        <div class="col"><h4>After</h4><pre>{#each rows as r, i (i)}{#if r.side !== 'before'}<span class="ln {r.side === 'after' ? 'add' : ''}">{r.text}</span>{/if}{/each}</pre></div>
      </div>
    {/if}

    {#if card.earlier?.length}
      <div class="earlier" data-earlier>
        <span class="tag">You already answered</span>
        <ul>
          {#each card.earlier as e (e.id)}
            <li><a href={decisionPath(e.id)} onclick={link}>{e.id}</a> {e.what} <span class="said">“{e.answer}”</span></li>
          {/each}
        </ul>
      </div>
    {/if}
    {#if card.also_waiting.length}<p class="waiting">Also waiting: {card.also_waiting.join(', ')}</p>{/if}
  {/if}

  {#if sent}
    <p class="done" role="status">You answered “{sent}”. {isTask ? 'The agent checks it and closes the task.' : 'The asking session hears it now.'}</p>
  {:else if card.owner_confirms}
    <div class="confirm" role="group" aria-label="Your approval" data-owner-confirms>
      <p id="confirm-{card.id}">Waiting for you. {card.answer_from?.handle ?? 'An agent'} said yes on your behalf, but the items are only created when you approve.</p>
      <div class="options" class:inline={!full}>
        <button class="option first" disabled={off} onclick={approve} data-option="1" aria-describedby="confirm-{card.id}">
          <span class="label">{#if keys}<kbd aria-hidden="true">1</kbd>{/if}Approve and create</span>
          {#if full}<span class="desc">Creates the plan's items under {card.work_id}</span>{/if}
        </button>
      </div>
    </div>
  {:else}
    {#if options.length}
      <div class="options" class:inline={!full} role="group" aria-label="Answers">
        {#each options as o, i (o)}
          <button class="option" class:first={i === 0} disabled={off} onclick={() => send(o)} data-option={i + 1} title={!full ? card.descriptions[i] || undefined : undefined}>
            <span class="label">{#if keys && i < 9}<kbd aria-hidden="true">{i + 1}</kbd>{/if}{o}</span>
            {#if full && card.descriptions[i]}<span class="desc">{card.descriptions[i]}</span>{/if}
          </button>
        {/each}
      </div>
    {/if}
    {#if full || !options.length}
      <form class="other" onsubmit={(e) => { e.preventDefault(); void send(other); }}>
        <label class="sr" for="other-{card.id}">Answer {card.id} in your own words</label>
        <input id="other-{card.id}" data-other bind:value={other} placeholder={options.length ? 'Or say something else…' : 'Your answer…'} disabled={off} />
        <button class="btn small" type="submit" disabled={off || !other.trim()}>Send</button>
      </form>
    {/if}
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if full && card.for_agents?.length}
    <details class="for-agents"><summary>For agents</summary>{#each card.for_agents as c (c)}<code class="mono">{c}</code>{/each}</details>
  {/if}

  <footer>
    <a href={decisionPath(card.id)} onclick={link}>{card.id}</a>
    {#if card.from_pop_up}<span>· its turn waits on you</span>{/if}
    {#if card.reworded}<span>· reworded {card.reworded === 1 ? 'once' : `${card.reworded} times`} for you</span>{/if}
    <span class="grow"></span>
    {#if !sent && !card.explain_asked && !explained}
      <button class="link" disabled={off || explaining} onclick={explain} data-explain title="The asker rewords it in plain words; it stays here until then">Explain more</button>
    {/if}
    {#if compact}
      <button class="link" onclick={() => (open = !open)} aria-expanded={open} data-details={card.id}>
        {open ? 'Less' : details ? 'Details and other answer' : 'Other answer'}
      </button>
    {/if}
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
  .card.compact {
    gap: 8px;
    padding: 12px 14px;
  }
  .top {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
    flex-wrap: wrap;
    min-width: 0;
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .kind {
    font-weight: 600;
  }
  .about {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .about a {
    font-family: var(--mono);
    color: var(--accent-ink);
  }
  .grow {
    flex: 1;
  }
  .state {
    padding: 0 7px;
    border-radius: var(--radius-pill);
    background: var(--green-soft);
    color: var(--green-ink);
    line-height: 18px;
  }
  .headline {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
    line-height: 1.35;
    overflow-wrap: anywhere;
  }
  .origin,
  .waiting {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .flags {
    display: grid;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-sm);
  }
  .flags li {
    padding: 4px 8px;
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    color: var(--text);
  }
  .flags li.warn {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px var(--s2);
    background: var(--amber-soft);
    color: var(--text);
  }
  .flags .acts {
    display: inline-flex;
    gap: 6px;
  }
  .hint {
    font-weight: 400;
  }
  .part {
    margin: 0;
    font-size: var(--text-sm);
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  .tag {
    display: block;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-2);
  }
  .gate {
    display: grid;
    gap: 6px;
    padding: 10px 12px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-sunken);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .gate p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .pr {
    display: flex;
    flex-wrap: wrap;
    gap: 0 6px;
  }
  .pr a {
    font-family: var(--mono);
    font-weight: 600;
    color: var(--accent-ink);
  }
  .pr span {
    font-weight: 600;
  }
  .reason {
    color: var(--text-2);
  }
  .summary,
  .files,
  .earlier ul {
    margin: 0;
    padding-left: 18px;
    display: grid;
    gap: 2px;
  }
  .files code {
    font-family: var(--mono);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .facts {
    display: grid;
    gap: 2px;
    margin: 0;
  }
  .facts div {
    display: grid;
    grid-template-columns: 7ch minmax(0, 1fr);
    gap: var(--s2);
  }
  dt {
    color: var(--text-2);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  dd.ok {
    color: var(--green-ink);
  }
  dd.bad {
    color: var(--red-ink);
  }
  .shots {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(140px, 200px));
    gap: var(--s2);
  }
  .shot img {
    display: block;
    width: 100%;
    aspect-ratio: 16 / 10;
    max-height: 160px;
    object-fit: cover;
    object-position: top;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
  }
  .warn-line {
    color: var(--amber-ink);
  }
  .ask {
    margin: 0;
    font-size: var(--text-sm);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  .ask :global(img),
  .part :global(img) {
    max-width: 100%;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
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
  dd code,
  .verify code,
  .for-agents code {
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
    color: var(--text-2);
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
  .earlier {
    font-size: var(--text-sm);
  }
  .earlier a {
    font-family: var(--mono);
    color: var(--accent-ink);
  }
  .said {
    font-weight: 600;
  }
  .options {
    display: grid;
    gap: 6px;
  }
  .options.inline {
    display: flex;
    flex-wrap: wrap;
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
    transition:
      border-color var(--fast) var(--ease),
      transform var(--fast) var(--ease);
  }
  .options.inline .option {
    min-height: 32px;
    padding: 4px 12px;
  }
  .option:hover:not(:disabled) {
    border-color: var(--accent);
  }
  .option:active:not(:disabled) {
    transform: scale(0.97);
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
  .for-agents {
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .for-agents code {
    display: block;
    margin-top: 4px;
  }
  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent-ink);
    font: inherit;
    cursor: pointer;
  }
  .link:disabled {
    color: var(--text-2);
    cursor: default;
  }
  footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  footer .link {
    font-size: var(--text-sm);
  }
  .done {
    margin: 0;
    color: var(--green-ink);
    font-size: var(--text-sm);
  }
  .confirm {
    display: grid;
    gap: 8px;
  }
  .confirm p {
    margin: 4px 0 0;
    padding-left: 8px;
    border-left: 2px solid var(--warning-ink);
    color: var(--text);
    font-weight: 500;
    font-size: var(--text-sm);
  }
  @media (pointer: coarse) {
    .confirm kbd {
      display: none;
    }
  }
  .error {
    margin: 0;
    color: var(--red-ink);
    font-size: var(--text-sm);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
  @media (pointer: coarse) {
    .other input,
    .other :global(.btn),
    .options.inline .option,
    .link {
      min-height: 44px;
    }
  }
  @media (max-width: 640px) {
    .diff {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
