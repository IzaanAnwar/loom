<script lang="ts">
  import { onMount } from 'svelte';
  import { ui } from '../lib/ui.svelte';

  let dialog: HTMLDialogElement;
  onMount(() => dialog.showModal());

  const GROUPS: { title: string; keys: [string[], string][] }[] = [
    {
      title: 'Anywhere',
      keys: [
        [['⌘', 'K'], 'Search and commands: items, sessions, PRs, the room and docs; ⌘↵ opens all results'],
        [['C'], 'Create an item'],
        [['/'], 'Search or filter'],
        [['G', 'H'], 'Go to Home (then V overview, A roadmap, M my work, T team, F feed, G progress, O room, B board, P planned, R releases, L release train, I insights, X mistakes, E learning, C coordination)'],
        [['?'], 'This list'],
      ],
    },
    {
      title: 'Board and list',
      keys: [
        [['J'], 'Next item'],
        [['K'], 'Previous item'],
        [['←', '→'], 'Column to the left or right (board)'],
        [['Enter'], 'Open the item in the side panel'],
        [['Esc'], 'Close the panel'],
        [['B'], 'Switch between Board and List'],
        [['⇧', 'H / L'], 'Move to the previous or next state'],
      ],
    },
    {
      title: 'Planned and Roadmap',
      keys: [
        [['N'], 'Put the item on now: it goes on the board and `loom next` offers it'],
        [['P'], 'On an untriaged GitHub issue: plan it as an item linked to the issue'],
      ],
    },
    {
      title: 'On an item',
      keys: [
        [['S'], 'Set status'],
        [['P'], 'Set priority'],
        [['A'], 'Set assignee'],
        [['L'], 'Labels'],
        [['⌘', 'Enter'], 'Send a comment or save'],
      ],
    },
  ];
</script>

<dialog bind:this={dialog} class="help" onclose={() => (ui.help = false)} aria-label="Keyboard shortcuts">
  <header>
    <h2>Keyboard shortcuts</h2>
    <button class="btn ghost small" onclick={() => dialog.close()}>Close<kbd>Esc</kbd></button>
  </header>
  <div class="cols">
    {#each GROUPS as g (g.title)}
      <section>
        <h3>{g.title}</h3>
        <dl>
          {#each g.keys as [k, what] (what)}
            <dt>{#each k as key (key)}<kbd>{key}</kbd>{/each}</dt>
            <dd>{what}</dd>
          {/each}
        </dl>
      </section>
    {/each}
  </div>
</dialog>

<style>
  .help {
    margin: 10vh auto auto;
    width: min(720px, calc(100vw - 32px));
    padding: 0;
    border: 0;
    border-radius: var(--radius);
    background: var(--surface-raised);
    color: var(--text);
    box-shadow: var(--shadow-float);
    animation: pop var(--fast) var(--ease);
  }
  .help::backdrop {
    background: var(--scrim);
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: scale(0.99);
    }
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--s3) var(--s4);
    border-bottom: 1px solid var(--line);
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .cols {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: var(--s4);
    padding: var(--s4);
  }
  h3 {
    margin: 0 0 var(--s2);
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-2);
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px var(--s3);
    margin: 0;
  }
  dt {
    display: flex;
    gap: 2px;
    white-space: nowrap;
  }
  dd {
    margin: 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
</style>
