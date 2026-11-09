<script lang="ts">
  import { copyText } from '../../lib/copy';

  let { id }: { id: string } = $props();

  function copy(e: MouseEvent) {
    e.stopPropagation();
    void copyText(id);
  }
</script>

<button class="copy-id mono" onclick={copy} title="Copy {id}" aria-label="Copy {id}">{id}</button>

<style>
  .copy-id {
    all: unset;
    color: var(--muted);
    cursor: copy;
    white-space: nowrap;
    border-radius: 4px;
    padding: 0 2px;
    margin: 0 -2px;
    transition: background 0.12s var(--ease);
  }
  .copy-id:hover {
    background: var(--hover);
    color: var(--fg);
  }
  .copy-id:focus-visible {
    outline: 2px solid var(--brand);
  }
</style>
