<script lang="ts">
  import { api } from '../../lib/api';

  let {
    value = $bindable(''),
    label,
    id,
    rows = 8,
    placeholder = '',
    onsubmit,
    sans = false,
  }: {
    value: string;
    label: string;
    id: string;
    rows?: number;
    placeholder?: string;
    onsubmit?: () => void;
    /** Write in the UI's sans face, its placeholder at text contrast (the team hub's fields); the laptop keeps mono. */
    sans?: boolean;
  } = $props();

  let tab = $state<'write' | 'preview'>('write');
  let html = $state('');
  let error = $state('');

  async function preview() {
    tab = 'preview';
    error = '';
    try {
      html = (await api.preview(value)).html;
    } catch (e) {
      error = (e as Error).message;
    }
  }

  function keydown(e: KeyboardEvent) {
    if (onsubmit && e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      onsubmit();
    }
  }
</script>

<div class="mdfield">
  <div class="bar">
    <label for={id}>{label}</label>
    <span class="spacer"></span>
    <div role="tablist" aria-label="{label} mode">
      <button role="tab" type="button" class="tab" aria-selected={tab === 'write'} onclick={() => (tab = 'write')}>Write</button>
      <button role="tab" type="button" class="tab" aria-selected={tab === 'preview'} onclick={preview}>Preview</button>
    </div>
  </div>
  {#if tab === 'write'}
    <textarea {id} class="input" class:mono-ish={!sans} class:sans {rows} {placeholder} bind:value onkeydown={keydown}></textarea>
  {:else}
    <div class="preview md" data-preview={id}>
      {#if error}
        <p class="err">{error}</p>
      {:else if html}
        <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
        {@html html}
      {:else}
        <p class="muted">Nothing to preview.</p>
      {/if}
    </div>
  {/if}
</div>

<style>
  .mdfield {
    display: grid;
    gap: 4px;
  }
  .bar {
    display: flex;
    align-items: center;
  }
  label {
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--muted);
  }
  .spacer {
    flex: 1;
  }
  .tab {
    border: 0;
    background: none;
    padding: 2px 8px;
    border-radius: var(--radius);
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--muted);
    cursor: pointer;
  }
  .tab[aria-selected='true'] {
    background: var(--soft);
    color: var(--soft-ink);
  }
  .mono-ish {
    font-family: var(--mono);
    font-size: var(--text-md);
  }
  .sans {
    font-family: var(--font);
    font-size: var(--text-md);
  }
  .sans::placeholder {
    color: var(--text-3);
    opacity: 1;
  }
  .preview {
    min-height: 80px;
    padding: 8px 12px;
    border: 1px solid var(--divider);
    border-radius: var(--radius);
  }
  .err {
    color: var(--critical-ink);
  }
</style>
