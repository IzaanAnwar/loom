<script lang="ts">
  import { COMMANDS, parse, wordAt, type Draft } from './room';

  /** The docked composer: Enter or ⌘↵ sends, Shift+Enter adds a line; `@` completes members, `#` items, and a
   *  leading `/` offers the CLI's verbs. */
  let {
    id,
    label,
    placeholder,
    members,
    items,
    commands = true,
    onsend,
  }: {
    id: string;
    label: string;
    placeholder: string;
    members: string[];
    items: { id: string; title: string }[];
    commands?: boolean;
    onsend: (d: Draft) => Promise<string | null>;
  } = $props();

  let text = $state('');
  let note = $state<string | null>(null);
  let sending = $state(false);
  let caret = $state(0);
  let pick = $state(0);
  let closed = $state(false);
  let el: HTMLTextAreaElement | undefined = $state();

  interface Option {
    value: string;
    label: string;
    hint: string;
  }
  const word = $derived(wordAt(text, caret));
  const options = $derived.by((): Option[] => {
    if (closed) return [];
    if (commands && /^\/\w*$/.test(text)) {
      return COMMANDS.filter((c) => c.name.startsWith(text)).map((c) => ({ value: `${c.name} `, label: `${c.name} ${c.hint}`, hint: c.about }));
    }
    if (!word) return [];
    if (word.sigil === '@') {
      return ['all', ...members]
        .filter((m) => m.toLowerCase().includes(word.query))
        .slice(0, 8)
        .map((m) => ({ value: `@${m} `, label: `@${m}`, hint: m === 'all' ? 'everyone in the room' : '' }));
    }
    return items
      .filter((i) => i.id.toLowerCase().includes(word.query) || i.title.toLowerCase().includes(word.query))
      .slice(0, 8)
      .map((i) => ({ value: `${i.id} `, label: i.id, hint: i.title }));
  });

  function complete(o: Option) {
    if (/^\/\w*$/.test(text)) text = o.value;
    else if (word) text = text.slice(0, word.start) + o.value + text.slice(caret);
    pick = 0;
    queueMicrotask(() => {
      const at = word ? word.start + o.value.length : text.length;
      el?.setSelectionRange(at, at);
      caret = at;
      el?.focus();
    });
  }

  async function send() {
    const d = parse(text);
    if ('error' in d) {
      note = d.error;
      return;
    }
    sending = true;
    note = null;
    try {
      note = await onsend(d);
      text = '';
    } catch (e) {
      note = (e as Error).message;
    } finally {
      sending = false;
    }
  }

  function keydown(e: KeyboardEvent) {
    if (options.length) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        pick = (pick + (e.key === 'ArrowDown' ? 1 : options.length - 1)) % options.length;
        return;
      }
      if (e.key === 'Tab' || (e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey)) {
        e.preventDefault();
        complete(options[Math.min(pick, options.length - 1)]);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closed = true;
        return;
      }
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void send();
    }
  }
  const sync = () => {
    caret = el?.selectionStart ?? text.length;
    closed = false;
  };
  export function focus() {
    el?.focus();
  }
</script>

<form class="composer" onsubmit={(e) => (e.preventDefault(), void send())} aria-label={label}>
  {#if options.length}
    <ul class="pop" role="listbox" id="{id}-options" aria-label="Suggestions">
      {#each options as o, i (o.value)}
        <li role="option" aria-selected={i === pick}>
          <button type="button" class:on={i === pick} onmousedown={(e) => (e.preventDefault(), complete(o))}>
            <span class="ol">{o.label}</span>{#if o.hint}<span class="oh">{o.hint}</span>{/if}
          </button>
        </li>
      {/each}
    </ul>
  {/if}
  <textarea
    {id}
    bind:this={el}
    bind:value={text}
    rows="1"
    {placeholder}
    aria-label="Message"
    aria-autocomplete="list"
    aria-controls={options.length ? `${id}-options` : undefined}
    onkeydown={keydown}
    oninput={sync}
    onclick={sync}
    onkeyup={(e) => (e.key.startsWith('Arrow') ? sync() : undefined)}
  ></textarea>
  <div class="row">
    {#if note}<span class="note" role="status">{note}</span>{:else}<span class="keys">Enter sends · Shift+Enter new line{commands ? ' · / for commands' : ''}</span>{/if}
    <button class="btn primary small" disabled={sending || !text.trim()}>Send</button>
  </div>
</form>

<style>
  .composer {
    position: relative;
    display: grid;
    gap: var(--s1);
    padding: var(--s2) var(--s3);
    border: 1px solid var(--control-border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .composer:focus-within {
    border-color: var(--accent);
  }
  textarea {
    width: 100%;
    min-height: 22px;
    max-height: 30vh;
    border: 0;
    padding: 2px 0;
    resize: none;
    field-sizing: content;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    line-height: 1.5;
    outline: none;
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--s2);
    justify-content: space-between;
    min-width: 0;
  }
  .keys,
  .note {
    min-width: 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .note {
    color: var(--text-2);
    white-space: normal;
  }
  .pop {
    position: absolute;
    left: 0;
    right: 0;
    bottom: calc(100% + 4px);
    z-index: 5;
    display: grid;
    margin: 0;
    padding: 4px;
    list-style: none;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-raised);
    box-shadow: var(--shadow-float);
  }
  .pop button {
    display: flex;
    gap: var(--s2);
    align-items: baseline;
    width: 100%;
    padding: 4px var(--s2);
    border: 0;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    text-align: left;
    cursor: pointer;
  }
  .pop button.on {
    background: var(--surface-active);
  }
  .ol {
    flex: none;
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .oh {
    min-width: 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
