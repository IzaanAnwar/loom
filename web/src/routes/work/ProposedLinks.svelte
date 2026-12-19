<script lang="ts">
  import type { ProposedLink } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { repoName } from '../home/words';

  /** PRs that name this item but whose author isn't on it (LOOM-275): shown for the owner to link or dismiss. */
  let { id, links }: { id: string; links: ProposedLink[] } = $props();
  let busy = $state<string | null>(null);

  async function act(l: ProposedLink, accept: boolean) {
    busy = l.url;
    try {
      if (accept) await api.linkPr(id, l.url);
      else await api.dismissPr(id, l.url);
      live.toast(accept ? `Linked ${repoName(l.repo)}#${l.number} to ${id}.` : `Dismissed ${repoName(l.repo)}#${l.number}.`, 'info');
      await live.loadDetail(id);
    } catch (e) {
      live.toast(`Couldn't ${accept ? 'link' : 'dismiss'} it: ${(e as Error).message}`);
    } finally {
      busy = null;
    }
  }
</script>

<section class="sec" aria-label="Proposed PR links" data-proposed>
  <h3>Proposed PR links</h3>
  <p class="muted why">These PRs name {id}, but their author isn't on it, so loom didn't link them. A matching number from another tracker is the usual cause.</p>
  <ul>
    {#each links as l (l.url)}
      <li>
        <a href={l.url} target="_blank" rel="noreferrer">{repoName(l.repo)}#{l.number}</a>
        <span class="muted">by {l.author ?? 'someone'}{l.branch ? ` · ${l.branch}` : ''}</span>
        <span class="grow"></span>
        <button class="btn small" disabled={busy === l.url} onclick={() => act(l, true)}>Link</button>
        <button class="btn small ghost" disabled={busy === l.url} onclick={() => act(l, false)}>Not this item</button>
      </li>
    {/each}
  </ul>
</section>

<style>
  .why {
    margin: 0 0 8px;
    font-size: var(--text-sm);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 6px;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    font-size: var(--text-sm);
  }
  .grow {
    flex: 1;
  }
</style>
