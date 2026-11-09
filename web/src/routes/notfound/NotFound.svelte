<script lang="ts">
  import { link, route } from '../../lib/router.svelte';
  import PageHeader from '../../shell/PageHeader.svelte';
</script>

<main data-page="not-found">
  <PageHeader title="Not found" icon="search" />
  <div class="page">
    <p class="lead">There is no page at <span class="mono">{route.path}</span>.</p>
    <p class="muted">The link may be old or mistyped. An item or decision id opens from search (<kbd>⌘K</kbd>).</p>
    <p><a class="btn small" href="/" onclick={link}>Go to Home</a> <a class="btn ghost small" href="/board" onclick={link}>Open the board</a></p>
  </div>
</main>

<style>
  .page {
    max-width: 640px;
    padding: var(--s6) var(--s5);
  }
  .lead {
    font-size: var(--text-lg);
    margin: 0 0 var(--s2);
    overflow-wrap: anywhere;
  }
  .muted {
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  kbd {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  @media (max-width: 600px) {
    .page {
      padding: var(--s4);
    }
  }
</style>
