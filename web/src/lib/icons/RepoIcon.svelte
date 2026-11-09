<script lang="ts">
  import { repoName } from '../repos.svelte';
  /** A repo as a small lettered tile; the full name is in the title. */
  let { repo, size = 16 }: { repo: string; size?: number } = $props();
  const short = $derived(repoName(repo));
  const letters = $derived(
    short
      .split(/[-_]/)
      .map((p) => p[0] ?? '')
      .join('')
      .slice(0, 2)
      .toUpperCase(),
  );
</script>

<span class="repo" style:--size="{size}px" title={repo} role="img" aria-label="repo {short}">{letters}</span>

<style>
  .repo {
    flex: none;
    display: inline-grid;
    place-items: center;
    width: var(--size);
    height: var(--size);
    border-radius: var(--radius-sm);
    border: 1px solid var(--line-strong);
    color: var(--text-2);
    font-size: max(8px, calc(var(--size) * 0.5));
    font-weight: 600;
    letter-spacing: -0.02em;
    line-height: 1;
  }
</style>
