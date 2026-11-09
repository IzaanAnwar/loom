<script lang="ts">
  import { tick } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import Avatar from '../../lib/icons/Avatar.svelte';
  import Icon from '../../lib/icons/Icon.svelte';

  /** A markdown box with @mentions and a preview. `mirrorTo` names where "Also post to GitHub" posts, if anywhere. */
  let {
    value = $bindable(''),
    label = 'New comment',
    placeholder = 'Leave a comment… Markdown, @ to mention',
    submitLabel = 'Comment',
    mirrorTo,
    busy = false,
    autofocus = false,
    onsubmit,
    oncancel,
  }: {
    value?: string;
    label?: string;
    placeholder?: string;
    submitLabel?: string;
    mirrorTo?: string | null;
    busy?: boolean;
    autofocus?: boolean;
    onsubmit: (body: string, mirror: boolean) => void | Promise<void>;
    oncancel?: () => void;
  } = $props();

  let area = $state<HTMLTextAreaElement>();
  let mirror = $state(false);
  let previewing = $state(false);
  let html = $state('');
  let mention = $state<{ at: number; q: string; i: number } | null>(null);

  const people = $derived.by(() => {
    const out: Record<string, { handle: string; label: string; kind: 'human' | 'session' }> = {};
    for (const c of live.cards()) if (c.accountable_id) out[c.accountable_id] = { handle: c.accountable_id, label: c.accountable_id, kind: 'human' };
    for (const p of live.directory?.people ?? []) out[p.id] = { handle: p.id, label: p.name ?? p.id, kind: 'human' };
    const sessions = live.directory?.sessions ?? live.home?.live.sessions.map((s) => s.session) ?? [];
    for (const s of sessions) {
      const name = s.name ?? `session-${s.id.slice(0, 8)}`;
      out[`s:${s.id}`] = { handle: name.replace(/\s+/g, '-'), label: name, kind: 'session' };
    }
    return Object.values(out);
  });
  const matches = $derived(
    mention ? people.filter((p) => p.handle.toLowerCase().includes(mention!.q.toLowerCase()) || p.label.toLowerCase().includes(mention!.q.toLowerCase())).slice(0, 6) : [],
  );

  function grow() {
    if (!area) return;
    area.style.height = 'auto';
    area.style.height = `${Math.min(area.scrollHeight, 420)}px`;
  }

  function track() {
    grow();
    if (!area) return;
    const upto = value.slice(0, area.selectionStart);
    const m = upto.match(/(^|\s)@([\w.-]*)$/);
    mention = m ? { at: upto.length - m[2].length, q: m[2], i: 0 } : null;
  }

  async function insert(handle: string) {
    if (!mention || !area) return;
    const end = mention.at + mention.q.length;
    value = `${value.slice(0, mention.at)}${handle} ${value.slice(end)}`;
    const caret = mention.at + handle.length + 1;
    mention = null;
    await tick();
    area.focus();
    area.setSelectionRange(caret, caret);
    grow();
  }

  async function send() {
    const body = value.trim();
    if (!body || busy) return;
    await onsubmit(body, mirror && !!mirrorTo);
    previewing = false;
    await tick();
    grow();
  }

  function keydown(e: KeyboardEvent) {
    if (mention && matches.length) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        mention.i = (mention.i + (e.key === 'ArrowDown' ? 1 : matches.length - 1)) % matches.length;
        return;
      }
      if (e.key === 'Enter' || e.key === 'Tab') {
        e.preventDefault();
        void insert(matches[mention.i].handle);
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        mention = null;
        return;
      }
    }
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void send();
    } else if (e.key === 'Escape' && oncancel) {
      e.preventDefault();
      e.stopPropagation();
      oncancel();
    }
  }

  async function togglePreview() {
    previewing = !previewing;
    if (previewing) {
      try {
        html = (await api.preview(value)).html;
      } catch (err) {
        html = `<p>${(err as Error).message}</p>`;
      }
    } else {
      await tick();
      area?.focus();
    }
  }
</script>

<div class="composer">
  {#if previewing}
    <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
    <div class="md preview" data-preview="comment">{@html html || '<p class="faint">Nothing to preview</p>'}</div>
  {:else}
    <!-- svelte-ignore a11y_autofocus -->
    <textarea
      bind:this={area}
      bind:value
      aria-label={label}
      {placeholder}
      rows="2"
      {autofocus}
      oninput={track}
      onclick={track}
      onkeydown={keydown}
      onblur={() => setTimeout(() => (mention = null), 120)}
    ></textarea>
  {/if}
  {#if mention && matches.length}
    <ul class="mentions" role="listbox" aria-label="Mention">
      {#each matches as p, i (p.handle)}
        <li
          role="option"
          aria-selected={i === mention.i}
          class:active={i === mention.i}
          onmousedown={(e) => {
            e.preventDefault();
            void insert(p.handle);
          }}
        >
          <Avatar who={p.label} kind={p.kind} size={16} />
          <span>{p.label}</span>
          {#if p.kind === 'session'}<span class="faint">session</span>{/if}
        </li>
      {/each}
    </ul>
  {/if}
  <div class="tools">
    <button type="button" class="btn ghost small" onclick={togglePreview} aria-pressed={previewing}>{previewing ? 'Write' : 'Preview'}</button>
    <span class="grow"></span>
    {#if mirrorTo !== undefined}
      <label class="mirror" title={mirrorTo ? `Also posts this comment on ${mirrorTo} through gh` : 'Link a GitHub issue or open a PR to post there'}>
        <input type="checkbox" bind:checked={mirror} disabled={!mirrorTo} />
        <Icon name="github" size={13} />
        <span>Also post to GitHub</span>
      </label>
    {/if}
    {#if oncancel}<button type="button" class="btn ghost small" onclick={oncancel}>Cancel</button>{/if}
    <button type="button" class="btn primary small" onclick={send} disabled={busy || !value.trim()} title="⌘ Enter">{submitLabel}</button>
  </div>
</div>

<style>
  .composer {
    position: relative;
    display: grid;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--surface);
    transition:
      border-color var(--fast) var(--ease),
      box-shadow var(--fast) var(--ease);
  }
  .composer:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  textarea {
    min-height: 56px;
    padding: var(--s2) var(--s3);
    border: 0;
    background: transparent;
    outline: none;
    resize: none;
    line-height: 1.5;
  }
  .preview {
    min-height: 56px;
    padding: var(--s2) var(--s3);
  }
  .tools {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 4px 6px 6px;
  }
  .grow {
    flex: 1;
  }
  .mirror {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--text-2);
    font-size: var(--text-sm);
    cursor: pointer;
    white-space: nowrap;
  }
  .mirror:has(input:disabled) {
    opacity: 0.55;
    cursor: default;
  }
  .mirror input {
    margin: 0;
    accent-color: var(--accent);
  }
  .mentions {
    position: absolute;
    left: var(--s3);
    bottom: calc(100% - 4px);
    z-index: 5;
    list-style: none;
    margin: 0;
    padding: 4px;
    min-width: 220px;
    border-radius: var(--radius);
    background: var(--surface-raised);
    box-shadow: var(--shadow-float);
  }
  .mentions li {
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 28px;
    padding: 0 var(--s2);
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  .mentions li.active {
    background: var(--surface-active);
  }
  @media (max-width: 520px) {
    .mirror span {
      display: none;
    }
  }
</style>
