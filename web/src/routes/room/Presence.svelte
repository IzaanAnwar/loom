<script lang="ts">
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { link, sessionPath } from '../../lib/router.svelte';
  import { STAGE_LABEL } from '../../lib/stages';
  import type { SessionCard, Stage } from '../../lib/types';

  /** Who is here, from the session cards: a dot, the name, "ITEM-254 building · 3m"; subagents fold under their
   *  session with their own item, and a quiet session reads grey in the past tense. */
  /** `gone`: sessions the desk folds away by `room who`'s rule; they fold here too, so the two columns agree. */
  let { cards, gone = new Set() }: { cards: SessionCard[] | null; gone?: Set<string> } = $props();
  let goneOpen = $state(false);

  const ORDER: Record<SessionCard['status'], number> = { working: 0, waiting: 1, idle: 2, resting: 3, quiet: 4 };
  const sorted = $derived(
    [...(cards ?? [])].filter((c) => !gone.has(c.session_id)).sort((a, b) => ORDER[a.status] - ORDER[b.status] || a.handle.localeCompare(b.handle)),
  );
  const folded = $derived((cards ?? []).filter((c) => gone.has(c.session_id)));
  const here = $derived((cards ?? []).filter((c) => c.status !== 'quiet').length);
  const quiet = $derived((cards?.length ?? 0) - here - folded.length);
  const word: Record<SessionCard['status'], string> = { working: 'working', waiting: 'waiting on you', idle: 'idle', resting: 'resting', quiet: 'quiet' };
</script>

<section class="presence" aria-label="Who is here">
  <h3>{cards ? `${here} active${quiet ? ` · ${quiet} quiet` : ''}` : 'Who is here'}</h3>
  {#if !cards}
    <ul aria-hidden="true">{#each [0, 1, 2] as i (i)}<li class="skel"></li>{/each}</ul>
  {:else}
    <ul>
      {#each goneOpen ? [...sorted, ...folded] : sorted as c (c.session_id)}
        <li class="who {c.status}" data-member={c.handle}>
          <div class="line1">
            <span class="dot" title={word[c.status]}></span>
            <a href={sessionPath(c.session_id)} onclick={link} class="name">{c.handle}</a>
            <span class="age">{ago(c.last_seen_at, clock.now)}</span>
          </div>
          {#if c.item}
            <p class="item" title={c.item.title}>{c.item.id} {(STAGE_LABEL[c.item.stage as Stage] ?? c.item.stage).toLowerCase()}{c.eta ? ` · ${c.eta}` : ''}</p>
          {/if}
          <p class="doing" title={c.doing}>{c.doing}</p>
          {#if c.waiting_on}<p class="wait">Waiting on {c.waiting_on}</p>{/if}
          {#if c.subs?.length}
            <ul class="sublist" aria-label="Subagents of {c.handle}">
              {#each c.subs as s (s.handle)}
                <li data-member={s.handle} title={s.doing}>
                  <span class="sname">{s.handle.split('/').pop()}</span>{#if s.item}&nbsp;<span class="sitem">{s.item.id}</span>{/if}&nbsp;·&nbsp;<span class="sdo">{s.doing}</span>
                </li>
              {/each}
            </ul>
          {:else if c.subagents}<p class="subs">+{c.subagents} subagent{c.subagents === 1 ? '' : 's'}</p>{/if}
        </li>
      {:else}
        <li class="none">Nobody is here. Sessions join when they start.</li>
      {/each}
    </ul>
    {#if folded.length}
      <button class="gone" onclick={() => (goneOpen = !goneOpen)} aria-expanded={goneOpen} data-people-gone={folded.length}>
        {goneOpen ? 'Hide gone sessions' : `Gone (${folded.length})`}
      </button>
    {/if}
  {/if}
</section>

<style>
  .presence {
    display: grid;
    align-content: start;
    gap: var(--s2);
    padding: var(--s3);
    min-width: 0;
  }
  h3 {
    margin: 0;
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 600;
  }
  ul {
    display: grid;
    gap: var(--s3);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .sublist {
    margin: 2px 0 0;
    padding: 0 0 0 14px;
    gap: 1px;
    border-left: 1px solid var(--line);
  }
  .sublist li {
    font-size: var(--text-xs);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sname {
    font-weight: 600;
  }
  .sdo {
    color: var(--text-3);
  }
  .who {
    display: grid;
    gap: 1px;
    min-width: 0;
  }
  .line1 {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-width: 0;
  }
  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--g5);
  }
  .working .dot {
    background: var(--green);
  }
  .waiting .dot {
    background: var(--amber);
  }
  .idle .dot {
    background: var(--g6);
  }
  .resting .dot,
  .quiet .dot {
    background: transparent;
    box-shadow: inset 0 0 0 1.5px var(--g5);
  }
  .name {
    flex: 1;
    min-width: 0;
    color: var(--text);
    font-size: var(--text-sm);
    font-weight: 600;
    text-decoration: none;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .age {
    flex: none;
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  p {
    margin: 0 0 0 16px;
    font-size: var(--text-xs);
    color: var(--text-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .item {
    font-family: var(--mono);
  }
  .wait {
    color: var(--amber-ink);
  }
  .subs {
    color: var(--text-3);
  }
  .quiet .name,
  .quiet p,
  .resting .name,
  .resting p {
    color: var(--text-3);
  }
  .who .wait {
    color: var(--amber-ink);
  }
  .gone {
    justify-self: start;
    min-height: 30px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text-3);
    font: inherit;
    font-size: var(--text-xs);
    font-weight: 600;
    cursor: pointer;
  }
  .gone:hover {
    color: var(--text-2);
  }
  .none {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .skel {
    height: 40px;
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
</style>
