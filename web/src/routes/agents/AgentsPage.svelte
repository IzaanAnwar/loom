<script lang="ts">
  import PageHeader from '../../shell/PageHeader.svelte';
  import Agents from '../board/Agents.svelte';
</script>

<main>
  <PageHeader title="Agents" icon="agent"></PageHeader>
  <div class="page">
  <header>
    <p class="muted">Every live run, what it last did, and the runs that went silent, first, with the command that resumes them.</p>
  </header>
  <Agents />
  </div>
</main>

<style>
  .page {
    max-width: 760px;
    padding: 16px 24px 48px;
  }
  header p {
    margin: 0 0 16px;
    font-size: var(--text-md);
  }
</style>
