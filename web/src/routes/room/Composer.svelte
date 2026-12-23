<script lang="ts">
  import { api } from '../../lib/api';
  import type { Uploaded } from '../../lib/types';
  import Icon from '../../lib/icons/Icon.svelte';
  import { COMMANDS, parse, wordAt, type Draft } from './room';

  /** The docked composer: Enter or ⌘↵ sends, Shift+Enter adds a line; `@` completes members, `#` items, and a
   *  leading `/` offers the CLI's verbs. Images and text files paste, drop or attach (LOOM-316): each uploads at
   *  once, is kept by loom by its content hash, and reaches the session as a path it reads. */
  let {
    id,
    label,
    placeholder,
    members,
    teammates = [],
    items,
    commands = true,
    attach = true,
    target,
    onsend,
  }: {
    id: string;
    label: string;
    placeholder: string;
    members: string[];
    /** People from `[team] members`: `@id` reaches their laptop through the hub. */
    teammates?: { id: string; name: string }[];
    items: { id: string; title: string }[];
    commands?: boolean;
    attach?: boolean;
    /** Who it goes to, in words ("Kaze, privately"). */
    target?: string;
    onsend: (d: Draft, files: Uploaded[]) => Promise<string | null>;
  } = $props();

  /** What loom keeps: images and text it can scrub; anything else is refused before it uploads. */
  const ACCEPT = '.png,.jpg,.jpeg,.gif,.webp,.md,.txt,.log,.json,.jsonl,.csv,.yaml,.yml,.toml,.diff,.patch,.sql';
  const MAX = 10 * 1024 * 1024;
  interface Pending {
    key: number;
    name: string;
    preview?: string;
    up?: Uploaded;
    error?: string;
  }
  let files = $state<Pending[]>([]);
  let dragging = $state(false);
  let picker: HTMLInputElement | undefined = $state();
  let nextKey = 0;
  const uploading = $derived(files.some((f) => !f.up && !f.error));

  function add(list: FileList | File[] | null | undefined) {
    for (const file of list ?? []) {
      const key = nextKey++;
      const named = file.name || `pasted-${key}.${(file.type.split('/')[1] ?? 'png').replace('jpeg', 'jpg')}`;
      const ext = `.${named.split('.').pop()!.toLowerCase()}`;
      if (!ACCEPT.split(',').includes(ext)) {
        files = [...files, { key, name: named, error: 'loom keeps images and text files only' }];
        continue;
      }
      if (file.size > MAX) {
        files = [...files, { key, name: named, error: 'over 10 MB' }];
        continue;
      }
      const preview = file.type.startsWith('image/') ? URL.createObjectURL(file) : undefined;
      files = [...files, { key, name: named, preview }];
      const body = file.name ? file : new File([file], named, { type: file.type });
      api
        .upload(body)
        .then((up) => (files = files.map((f) => (f.key === key ? { ...f, up } : f))))
        .catch((e: Error) => (files = files.map((f) => (f.key === key ? { ...f, error: e.message } : f))));
    }
  }
  function remove(key: number) {
    const f = files.find((x) => x.key === key);
    if (f?.preview) URL.revokeObjectURL(f.preview);
    files = files.filter((x) => x.key !== key);
  }
  function paste(e: ClipboardEvent) {
    if (!attach || !e.clipboardData?.files.length) return;
    e.preventDefault();
    add(e.clipboardData.files);
  }
  function drop(e: DragEvent) {
    dragging = false;
    if (!attach || !e.dataTransfer?.files.length) return;
    e.preventDefault();
    add(e.dataTransfer.files);
  }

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
      const people = teammates.map((t) => ({ handle: t.id, hint: `teammate · ${t.name}`, also: t.name }));
      const local = ['all', ...members].map((m) => ({ handle: m, hint: m === 'all' ? 'everyone in the room' : '', also: '' }));
      return [...local, ...people]
        .filter((m) => m.handle.toLowerCase().includes(word.query) || m.also.toLowerCase().includes(word.query))
        .slice(0, 8)
        .map((m) => ({ value: `@${m.handle} `, label: `@${m.handle}`, hint: m.hint }));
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
    const ready = files.flatMap((f) => (f.up ? [f.up] : []));
    const d = parse(text.trim() || !ready.length ? text : `Sent ${ready.length === 1 ? 'a file' : `${ready.length} files`}`);
    if ('error' in d) {
      note = d.error;
      return;
    }
    if (uploading) {
      note = 'Wait for the files to finish uploading.';
      return;
    }
    sending = true;
    note = null;
    try {
      note = await onsend(d, ready);
      text = '';
      for (const f of files) if (f.preview) URL.revokeObjectURL(f.preview);
      files = [];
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

<form
  class="composer"
  class:dragging
  onsubmit={(e) => (e.preventDefault(), void send())}
  aria-label={label}
  ondragover={(e) => {
    if (attach && e.dataTransfer?.types.includes('Files')) {
      e.preventDefault();
      dragging = true;
    }
  }}
  ondragleave={() => (dragging = false)}
  ondrop={drop}
>
  {#if target}<p class="target">To <strong>{target}</strong></p>{/if}
  {#if files.length}
    <ul class="files" aria-label="Attached files">
      {#each files as f (f.key)}
        <li class="file" class:err={!!f.error} data-file={f.name}>
          {#if f.preview}<img src={f.preview} alt="" width="28" height="28" />{:else}<span class="ficon" aria-hidden="true"><Icon name="edit" size={12} /></span>{/if}
          <span class="fname" title={f.name}>{f.name}</span>
          <span class="fstate">{f.error ?? (f.up ? 'ready' : 'uploading…')}</span>
          <button type="button" class="btn ghost icon small" onclick={() => remove(f.key)} aria-label="Remove {f.name}"><Icon name="close" size={11} /></button>
        </li>
      {/each}
    </ul>
  {/if}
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
    onpaste={paste}
  ></textarea>
  <div class="row">
    {#if attach}
      <input bind:this={picker} class="sr" type="file" multiple accept={ACCEPT} onchange={(e) => { add((e.currentTarget as HTMLInputElement).files); (e.currentTarget as HTMLInputElement).value = ''; }} tabindex="-1" aria-hidden="true" data-attach-input />
      <button type="button" class="btn ghost icon small attach" onclick={() => picker?.click()} aria-label="Attach a file" title="Attach an image or a text file (or paste, or drop)"><Icon name="plus" size={13} /></button>
    {/if}
    {#if note}<span class="note" role="status">{note}</span>{:else}<span class="keys">Enter sends · Shift+Enter new line · @ a session or teammate · # an item{commands ? ' · / commands' : ''}</span>{/if}
    <button class="btn primary small send" disabled={sending || uploading || (!text.trim() && !files.some((f) => f.up))}>Send</button>
  </div>
</form>

<style>
  /* The key hint is for a keyboard: shown while typing on a desktop, never on touch. */
  .keys {
    visibility: hidden;
  }
  .composer:focus-within .keys {
    visibility: visible;
  }
  @media (pointer: coarse) {
    .keys {
      display: none;
    }
    .row {
      justify-content: space-between;
    }
    .attach,
    .send {
      height: 36px;
      min-width: 44px;
      margin: 4px 0;
    }
  }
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
  .composer.dragging {
    border-style: dashed;
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .target {
    margin: 0;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .target strong {
    color: var(--text-2);
    font-weight: 600;
  }
  .files {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .file {
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
    padding: 2px 2px 2px 4px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    font-size: var(--text-xs);
    min-width: 0;
  }
  .file.err {
    border-color: var(--red);
  }
  .file img {
    width: 28px;
    height: 28px;
    object-fit: cover;
    border-radius: 3px;
  }
  .ficon {
    display: inline-grid;
    place-items: center;
    width: 22px;
    height: 22px;
    color: var(--text-3);
  }
  .fname {
    min-width: 0;
    max-width: 22ch;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .fstate {
    color: var(--text-3);
  }
  .file.err .fstate {
    color: var(--red-ink);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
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
    flex: 1;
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
