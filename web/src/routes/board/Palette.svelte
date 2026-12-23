<script lang="ts" module>
  export interface Command {
    id: string;
    group: 'Needs you' | 'Work' | 'Actions' | 'Go to' | 'Views';
    label: string;
    hint?: string;
    run: () => void;
  }
</script>

<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from '../../lib/api';
  import { fuzzy } from '../../lib/fuzzy';
  import Icon from '../../lib/icons/Icon.svelte';
  import { navigate } from '../../lib/router.svelte';
  import { ledTo, openRow, recentOpened, semanticLine, type Opened } from '../../lib/search';
  import type { SearchResults, SearchRow as Row } from '../../lib/types';
  import SearchRow from '../search/SearchRow.svelte';

  /** ⌘K: commands, then search. 8 rows at most: a strong command, the Top hit, and up to 3 groups of 2. */
  let { commands, onclose }: { commands: Command[]; onclose: () => void } = $props();

  const SLOTS = 7;
  const DEBOUNCE = 60;
  let dialog: HTMLDialogElement;
  let input: HTMLInputElement;
  let query = $state('');
  let res = $state<SearchResults | null>(null);
  let pending = $state(false);
  let failed = $state(false);
  let recentPrompts = $state<Row[]>([]);
  let activeKey = $state<string | null>(null);
  /** Enter before the rows arrived: open the first one when they do. */
  let enterWhenReady = $state<{ alt: boolean } | null>(null);
  let done = false;
  let logged = false;
  let typedAt = 0;
  let note = $state<string | null>(null);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let inflight: AbortController | undefined;
  const opened: Opened[] = recentOpened();

  type Entry =
    | { key: string; type: 'command'; c: Command; section: string }
    | { key: string; type: 'row'; r: Row; section: string; top?: boolean }
    | { key: string; type: 'opened'; o: Opened; section: string };

  function finish() {
    if (done) return;
    done = true;
    log(null);
    onclose();
  }

  /** One row per search in `search_log` (queries only): when a row opens, or when the palette closes on a query. */
  function log(rank: number | null) {
    const q = query.trim();
    if (logged || !q || !res) return;
    logged = true;
    const ms = rank === null || !typedAt ? null : Math.round(performance.now() - typedAt);
    api.searchLog({ q, results: res.total, clicked_rank: rank, ms_to_click: ms }).catch(() => {});
  }

  /** ⌥M: this row is the right result for the query; it goes into the eval file as a new case. */
  async function mark(e: Entry | undefined) {
    if (!e || e.type !== 'row' || !query.trim()) return;
    try {
      const r = await api.searchMark(query.trim(), e.r.id);
      note = `Saved as eval case ${r.case} (${r.key})`;
    } catch (err) {
      note = `Not saved: ${(err as Error).message}`;
    }
  }

  const strongCommand = $derived.by(() => {
    const q = query.trim();
    if (q.length < 3) return null;
    let best: { c: Command; s: number } | null = null;
    for (const c of commands) {
      if (c.group === 'Work') continue;
      const s = fuzzy(q, c.label);
      if ((s > 990 || s >= 5 * q.length) && (!best || s > best.s)) best = { c, s };
    }
    return best?.c ?? null;
  });

  const entries = $derived.by((): Entry[] => {
    const q = query.trim();
    if (!q) {
      const out: Entry[] = [];
      for (const o of opened) out.push({ key: `o-${o.id}`, type: 'opened', o, section: 'Recent' });
      for (const r of recentPrompts) out.push({ key: `p-${r.id}`, type: 'row', r, section: 'Your last prompts' });
      for (const c of commands.filter((c) => c.group !== 'Work')) out.push({ key: `c-${c.id}`, type: 'command', c, section: c.group });
      return out;
    }
    const out: Entry[] = [];
    if (strongCommand) out.push({ key: `c-${strongCommand.id}`, type: 'command', c: strongCommand, section: 'Command' });
    if (!res) return out;
    const top = res.top;
    if (top) out.push({ key: `r-${top.id}`, type: 'row', r: top, section: 'Top hit', top: true });
    for (const g of res.groups.filter((g) => g.shown)) {
      // LOOM-655: every time the owner typed the words shows, not two of them.
      const mine = g.rows.some((r) => r.why === 'phrase');
      const shown = mine ? 8 : 2;
      for (const r of g.rows.filter((r) => r.id !== top?.id).slice(0, shown))
        out.push({ key: `r-${r.id}`, type: 'row', r, section: mine ? 'Your messages' : g.label });
    }
    return out;
  });

  const footer = $derived.by(() => {
    if (!res || !query.trim()) return '';
    let more = 0;
    for (const g of res.groups) more += Math.max(0, g.total - entries.filter((e) => e.type === 'row' && e.r.group === g.group).length);
    return more ? `+ ${more} more` : '';
  });

  const status = $derived.by(() => {
    if (note) return note;
    if (failed) return 'Search is unavailable: is loom serve running?';
    if (!res) return '';
    if (res.index.docs === 0) return 'The search index is being built';
    if (res.index.behind > 0 && res.index.lag_s !== null && res.index.lag_s > 120) return `${res.index.behind} changes not indexed yet`;
    return semanticLine(res.index);
  });

  const reserved = $derived(query.trim() !== '' && res === null && pending);
  const active = $derived(entries.find((e) => e.key === activeKey) ?? entries[0]);

  $effect(() => {
    if (activeKey !== null && !entries.some((e) => e.key === activeKey)) activeKey = entries[0]?.key ?? null;
  });

  /** LOOM-655: everything, the owner's own messages, or the agents' replies (a `type:` filter on the query). */
  const SAID = [
    { label: 'Everything', token: '' },
    { label: 'Said by me', token: 'type:prompt' },
    { label: 'Agent replies', token: 'type:answer' },
  ];
  const said = $derived(SAID.find((s) => s.token && query.split(/\s+/).includes(s.token))?.token ?? '');
  function setSaid(token: string) {
    const words = query.split(/\s+/).filter((w) => w && !SAID.some((s) => s.token && s.token === w));
    query = [...words, token].filter(Boolean).join(' ');
    oninput();
    input.focus();
  }

  function schedule(q: string) {
    clearTimeout(timer);
    inflight?.abort();
    if (!q.trim()) {
      res = null;
      pending = false;
      return;
    }
    pending = true;
    timer = setTimeout(async () => {
      const ctl = new AbortController();
      inflight = ctl;
      try {
        const r = await api.search(q, 20, ctl.signal);
        if (ctl.signal.aborted) return;
        res = r;
        failed = false;
        if (enterWhenReady) {
          const alt = enterWhenReady.alt;
          enterWhenReady = null;
          void tick().then(() => pick(active, alt));
        }
      } catch (e) {
        if ((e as Error).name !== 'AbortError') failed = true;
      } finally {
        if (inflight === ctl) pending = false;
      }
    }, DEBOUNCE);
  }

  function oninput() {
    if (!typedAt) typedAt = performance.now();
    note = null;
    activeKey = null;
    enterWhenReady = null;
    schedule(query);
  }

  onMount(() => {
    dialog.showModal();
    input.focus();
    api.searchRecent().then((r) => (recentPrompts = r), () => {});
    return () => {
      clearTimeout(timer);
      inflight?.abort();
    };
  });

  function close() {
    dialog.close();
    finish();
  }

  function pick(e: Entry | undefined, alt = false) {
    if (!e) return;
    if (e.type === 'row' && query.trim()) log(entries.filter((x) => x.type === 'row').findIndex((x) => x.key === e.key) + 1);
    close();
    void tick().then(() => {
      if (e.type === 'command') e.c.run();
      else if (e.type === 'opened') openRow(e.o);
      else {
        const led = alt ? ledTo(e.r) : null;
        if (led) navigate(`/work/${encodeURIComponent(led)}`);
        else openRow(e.r, res ? [...res.parsed.terms, ...res.parsed.phrases.flat()] : []);
      }
    });
  }

  function all() {
    const q = query.trim();
    close();
    if (q) void tick().then(() => navigate(`/search?q=${encodeURIComponent(q)}`));
  }

  function removeToken(token: string) {
    query = query.replace(token, '').replace(/\s+/g, ' ').trim();
    oninput();
    input.focus();
  }

  function move(by: number) {
    const i = Math.max(0, entries.findIndex((e) => e.key === active?.key));
    const next = entries[Math.max(0, Math.min(entries.length - 1, i + by))];
    activeKey = next?.key ?? null;
    void tick().then(() => dialog?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }));
  }

  function keydown(e: KeyboardEvent) {
    if (e.key === 'ArrowDown' || (e.key === 'n' && e.ctrlKey)) {
      e.preventDefault();
      move(1);
    } else if (e.key === 'ArrowUp' || (e.key === 'p' && e.ctrlKey)) {
      e.preventDefault();
      move(-1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (e.metaKey || e.ctrlKey) all();
      else if (pending && active?.type !== 'command') enterWhenReady = { alt: e.altKey };
      else pick(active, e.altKey);
    } else if (e.altKey && e.code === 'KeyM') {
      e.preventDefault();
      void mark(active);
    } else if (e.key === 'Backspace' && input.selectionStart === 0 && input.selectionEnd === 0 && res?.parsed.chips.length) {
      e.preventDefault();
      removeToken(res.parsed.chips[res.parsed.chips.length - 1].token);
    }
  }

  const label = (e: Entry) => (e.type === 'command' ? e.c.label : e.type === 'opened' ? e.o.title : e.r.title);
</script>

<dialog bind:this={dialog} class="palette" onclose={finish} oncancel={finish} aria-label="Search and commands">
  <div class="bar">
    <Icon name="search" size={16} />
    <input
      bind:this={input}
      bind:value={query}
      {oninput}
      onkeydown={keydown}
      class="query"
      placeholder="Search or run a command"
      role="combobox"
      aria-expanded="true"
      aria-controls="palette-list"
      aria-activedescendant={active ? `pal-${active.key}` : undefined}
      aria-label="Search"
      autocomplete="off"
      spellcheck="false"
      enterkeyhint="search"
    />
    <button class="btn ghost small icon close" onclick={close} aria-label="Close" title="Close  Esc"><Icon name="close" size={14} /></button>
  </div>
  {#if query.trim() && (said || res?.groups.some((g) => g.rows.some((r) => r.kind === 'prompt' || r.kind === 'answer')))}
    <div class="said" role="group" aria-label="Who said it">
      {#each SAID as s (s.label)}
        <button class="said-opt" aria-pressed={said === s.token} onclick={() => setSaid(s.token)}>{s.label}</button>
      {/each}
    </div>
  {/if}
  {#if res && query.trim() && res.parsed.chips.length}
    <div class="chips" aria-label="Filters">
      {#each res.parsed.chips as c (c.token + c.kind)}
        <span class="chip">{c.kind}: {c.label}<button onclick={() => removeToken(c.token)} aria-label="Remove {c.kind} {c.label}"><Icon name="close" size={11} /></button></span>
      {/each}
    </div>
  {/if}
  <ul id="palette-list" role="listbox" aria-label="Results" aria-busy={pending}>
    {#each entries as e, i (e.key)}
      {#if i === 0 || entries[i - 1].section !== e.section}
        {#if e.section !== 'Top hit' && e.section !== 'Command'}<li class="group" role="presentation">{e.section}</li>{/if}
      {/if}
      <li
        id="pal-{e.key}"
        role="option"
        aria-selected={e.key === active?.key}
        class:active={e.key === active?.key}
        class:result={e.type !== 'command'}
        data-kind={e.type === 'row' ? e.r.kind : e.type}
        onmousemove={() => (activeKey = e.key)}
        onmousedown={(ev) => {
          ev.preventDefault();
          pick(e, ev.altKey);
        }}
        title={label(e)}
      >
        {#if e.type === 'command'}
          <span class="cmd-icon" aria-hidden="true"><Icon name="lightning" size={14} /></span>
          <span class="label">{e.c.label}</span>
          {#if e.c.hint}<span class="hint">{e.c.hint}</span>{/if}
        {:else if e.type === 'opened'}
          <span class="cmd-icon" aria-hidden="true"><Icon name="clock" size={14} /></span>
          <span class="label">{e.o.title}</span>
        {:else}
          <SearchRow row={e.r} top={e.top} />
        {/if}
      </li>
    {/each}
    {#if reserved}
      {#each Array(SLOTS) as _, i (i)}<li class="slot" role="presentation" aria-hidden="true"><span></span></li>{/each}
    {/if}
    {#if query.trim() && res && !pending && res.total === 0}
      <li class="none" role="presentation">
        No matches for "{query.trim()}".
        {#if res.suggestion}
          <button class="link" onclick={() => { query = res!.suggestion!; oninput(); input.focus(); }}>Did you mean <i>{res.suggestion}</i>?</button>
        {:else if res.relax}
          <button class="link" onclick={() => removeToken(res!.relax!.token)}>Remove {res.relax.kind}:{res.relax.label}</button>
        {/if}
      </li>
    {:else if !query.trim()}
      <li class="hint-line" role="presentation">Type a word you said, ITEM-n, #PR, a person</li>
    {/if}
  </ul>
  <footer>
    {#if footer}<button class="link" onclick={all}>{footer} · <kbd>⌘</kbd><kbd>↵</kbd> all</button>{/if}
    <span class="grow"></span>
    {#if status}<span class="status">{status}</span>{/if}
    <span class="keys"><kbd>↑</kbd><kbd>↓</kbd> move <kbd>↵</kbd> open <kbd>⌥</kbd><kbd>↵</kbd> item{#if query.trim() && active?.type === 'row'} <kbd>⌥</kbd><kbd>M</kbd> right result{/if}</span>
  </footer>
</dialog>

<style>
  .said {
    display: flex;
    gap: 4px;
    padding: 0 12px 8px;
  }
  .said-opt {
    padding: 2px 8px;
    border: 1px solid var(--border);
    border-radius: 999px;
    background: none;
    color: var(--text-2);
    font-size: var(--text-xs);
    cursor: pointer;
  }
  .said-opt[aria-pressed='true'] {
    border-color: var(--accent);
    color: var(--text);
  }
  .palette {
    margin: 12vh auto auto;
    width: min(640px, calc(100vw - 32px));
    padding: 0;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--card);
    color: var(--fg);
    box-shadow: var(--overlay-shadow);
    overflow: hidden;
    animation: pop 0.12s var(--ease);
  }
  .palette::backdrop {
    background: var(--scrim);
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: scale(0.98);
    }
  }
  .bar {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 0 var(--s2) 0 var(--s4);
    border-bottom: 1px solid var(--divider);
    color: var(--text-3);
  }
  .query {
    flex: 1;
    min-width: 0;
    border: 0;
    padding: 12px 0;
    background: transparent;
    color: var(--fg);
    font-size: 15px;
    outline: none;
  }
  .close {
    display: none;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1);
    padding: 6px var(--s3);
    border-bottom: 1px solid var(--divider);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 1px 4px 1px 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius-pill);
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .chip button {
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border: 0;
    border-radius: var(--radius-pill);
    background: none;
    color: var(--text-3);
    cursor: pointer;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 4px;
    max-height: min(480px, 64vh);
    overflow-y: auto;
  }
  li[role='option'] {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 36px;
    padding: 6px 8px;
    border-radius: var(--radius);
    font-size: var(--text-md);
    cursor: pointer;
  }
  li.result {
    align-items: flex-start;
    min-height: 52px;
    padding: 7px 8px;
  }
  li.active {
    background: var(--surface-active);
  }
  .slot {
    height: 52px;
    padding: 7px 8px 7px 40px;
  }
  .slot span {
    display: block;
    width: 60%;
    height: 12px;
    margin-top: 6px;
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
  .cmd-icon {
    display: grid;
    place-items: center;
    width: 24px;
    color: var(--text-3);
  }
  .label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hint {
    color: var(--muted);
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .group {
    padding: 8px 8px 4px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--muted);
  }
  .none,
  .hint-line {
    padding: 16px 12px;
    color: var(--muted);
    font-size: var(--text-md);
  }
  .hint-line {
    padding: 8px 12px;
    font-size: var(--text-sm);
    color: var(--text-3);
  }
  .link {
    border: 0;
    padding: 0;
    background: none;
    color: var(--text-2);
    font: inherit;
    cursor: pointer;
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .none .link {
    display: block;
    margin-top: 6px;
  }
  footer {
    display: flex;
    white-space: nowrap;
    gap: var(--s2);
    align-items: center;
    padding: 8px 12px;
    border-top: 1px solid var(--divider);
    font-size: var(--text-xs);
    color: var(--muted);
  }
  .grow {
    flex: 1;
  }
  .status {
    color: var(--text-3);
  }
  .keys kbd {
    margin-left: 4px;
  }
  @media (max-width: 720px) {
    .palette {
      margin: 0;
      width: 100vw;
      max-width: 100vw;
      height: 100dvh;
      max-height: 100dvh;
      border: 0;
      border-radius: 0;
      display: flex;
      flex-direction: column;
      animation: none;
    }
    .palette:not([open]) {
      display: none;
    }
    .bar {
      padding: 0 var(--s2) 0 var(--s4);
    }
    .query {
      padding: 14px 0;
      font-size: 16px;
    }
    .close {
      display: grid;
    }
    .chips {
      display: none;
    }
    ul {
      flex: 1;
      max-height: none;
    }
    li.result {
      min-height: 56px;
      padding: 9px 8px;
    }
    .keys {
      display: none;
    }
  }
</style>
