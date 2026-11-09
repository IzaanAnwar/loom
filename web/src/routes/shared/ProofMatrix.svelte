<script lang="ts">
  import Icon from '../../lib/icons/Icon.svelte';
  import { link } from '../../lib/router.svelte';
  import { safeUrl } from '../../lib/format';
  import type { CouncilVerdict, ProofMark, ProofMatrix } from '../../lib/types';

  /** The item's proof, one row per cell (✓, ✗ or n/a with what it rests on), then the council per PR. */
  let { matrix, compact = false }: { matrix: ProofMatrix; compact?: boolean } = $props();

  const WORD: Record<ProofMark, string> = { yes: 'proved', no: 'missing', na: 'not needed' };
  const internal = (url: string) => url.startsWith('/');
  const short = (sha: string | null) => (sha ? sha.slice(0, 7) : '—');
  const verdict = (v: CouncilVerdict) => (v.passed ? 'passes' : v.needs_owner ? 'needs the owner' : 'not yet');
</script>

<div class="matrix" class:compact data-matrix={matrix.work_id}>
  <ul class="cells" aria-label="Proof matrix">
    {#each matrix.cells as c (c.key)}
      <li data-cell={c.key} data-mark={c.mark}>
        <span class="mark {c.mark}" aria-label={WORD[c.mark]} title={WORD[c.mark]}>
          {#if c.mark === 'yes'}<Icon name="check" size={12} />{:else if c.mark === 'no'}<Icon name="x" size={12} />{:else}n/a{/if}
        </span>
        <span class="label">{c.label}</span>
        {#if !compact}
          <span class="text">{c.text}</span>
          {#if c.links?.length}
            <span class="links">
              {#each c.links as l, i (i)}
                {#if internal(l.url)}
                  <a href={l.url} onclick={link}>{l.label}</a>
                {:else}
                  <a href={safeUrl(l.url)} target="_blank" rel="noopener noreferrer">{l.label}</a>
                {/if}
              {/each}
            </span>
          {/if}
        {/if}
      </li>
    {/each}
  </ul>
  {#if !compact && matrix.council.length}
    <div class="council" aria-label="Council">
      {#each matrix.council as v (v.pr + v.when)}
        <details data-council={v.label}>
          <summary>
            <span class="mono">{v.label}</span>
            <span class="muted">{v.when === 'merge' ? 'before merge' : 'before release'} at <span class="mono">{short(v.head)}</span></span>
            <span class="chip {v.passed ? 'ok' : v.needs_owner ? 'warning' : ''}">{verdict(v)}</span>
          </summary>
          <ul>
            {#each v.checks as c (c.id)}
              <li>
                <span class="mark {c.mark === 'pass' ? 'yes' : c.mark === 'fail' ? 'no' : 'owner'}">
                  {#if c.mark === 'pass'}<Icon name="check" size={12} />{:else if c.mark === 'fail'}<Icon name="x" size={12} />{:else}owner{/if}
                </span>
                <span class="label">{c.name}</span>
                <span class="text">{c.why}</span>
                {#if c.link}
                  {#if internal(c.link)}<a class="links" href={c.link} onclick={link}>open</a>{:else}<a class="links" href={safeUrl(c.link)} target="_blank" rel="noopener noreferrer">open</a>{/if}
                {/if}
              </li>
            {/each}
          </ul>
        </details>
      {/each}
    </div>
  {/if}
</div>

<style>
  .matrix {
    display: grid;
    gap: var(--s2);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
  }
  li {
    display: grid;
    grid-template-columns: 28px minmax(140px, 200px) minmax(0, 1fr) auto;
    align-items: baseline;
    gap: var(--s2);
    padding: 5px 0;
    border-bottom: 1px solid var(--divider);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .compact li {
    grid-template-columns: 28px minmax(0, 1fr);
    padding: 2px 0;
    border: 0;
  }
  .mark {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 22px;
    height: 18px;
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    color: var(--muted);
    align-self: center;
  }
  .mark.yes {
    color: var(--success-ink);
    background: var(--success-soft);
  }
  .mark.no {
    color: var(--critical-ink);
    background: var(--critical-soft);
  }
  .mark.owner {
    color: var(--warning-ink);
    background: var(--warning-soft);
    padding: 0 4px;
  }
  .label {
    font-weight: 500;
  }
  .text {
    color: var(--muted);
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .links {
    display: inline-flex;
    flex-wrap: wrap;
    gap: var(--s2);
    justify-content: flex-end;
    font-size: var(--text-xs);
  }
  .council {
    display: grid;
    gap: var(--s1);
  }
  summary {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: center;
    font-size: var(--text-sm);
    cursor: pointer;
    padding: 4px 0;
  }
  details ul {
    padding-left: var(--s4);
  }
  @media (max-width: 640px) {
    li {
      grid-template-columns: 28px minmax(0, 1fr);
    }
    li .text,
    li .links {
      grid-column: 2;
      justify-content: flex-start;
    }
  }
</style>
