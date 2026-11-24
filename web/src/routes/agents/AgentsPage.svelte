<script lang="ts">
  import PageHeader from '../../shell/PageHeader.svelte';
  import Agents from '../board/Agents.svelte';
  import Reach from '../shared/Reach.svelte';
  import SessionCards from '../home/SessionCards.svelte';
  import { live } from '../../lib/live.svelte';

  void live.start();
</script>

<main>
  <PageHeader title="Agents" icon="agent"></PageHeader>
  <div class="page">
  <header>
    <p class="muted">Every live run, what it last did, and the runs that went silent, first, with the command that resumes them.</p>
  </header>
  <Reach reach={live.home?.reach} />
  <Agents />
  <SessionCards />
  </div>
</main>

<style>
  .page {
    display: grid;
    gap: var(--s5);
    max-width: 960px;
    padding: 16px 24px 48px;
  }
  header p {
    margin: 0 0 16px;
    font-size: var(--text-md);
  }
</style>
