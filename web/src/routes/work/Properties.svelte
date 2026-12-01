<script lang="ts">
  import { HORIZONS, type Horizon, type WorkView } from '../../lib/types';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { human } from '../../lib/format';
  import { link, workPath } from '../../lib/router.svelte';
  import { ui, type PropertyKind } from '../../lib/ui.svelte';
  import { repoName } from '../home/words';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import PriorityIcon from '../../lib/icons/PriorityIcon.svelte';
  import Avatar from '../../lib/icons/Avatar.svelte';
  import RepoIcon from '../../lib/icons/RepoIcon.svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import EpicProgress from '../roadmap/EpicProgress.svelte';
  import { STAGE_LABEL, STAGE_STATE, provenance } from '../../lib/stages';

  /** The item's properties as label and value rows; the four with keys open the same menus as `s`, `p`, `a`, `l`. */
  let { view, onedit }: { view: WorkView; onedit: () => void } = $props();
  const w = $derived(view.work);
  const owner = $derived(view.lineage?.owner ?? null);
  const menu = (kind: PropertyKind) => (ui.menu = { kind, id: w.id });
  const proofsDone = $derived(view.proofs.filter((p) => p.evidence_id).length);
  const moved = $derived(provenance(w.stage_cause));
  const fixedNow = $derived(['in_progress', 'in_review', 'done'].includes(w.state));
  const HORIZON_WORD: Record<Horizon, string> = { now: 'Now: on the board', next: 'Next', later: 'Later' };
  const plan = (h: Horizon) => void live.act(() => api.plan(w.id, h), w.id);
</script>

<dl class="props" aria-label="Properties">
  <dt>Stage</dt>
  <dd>
    <button class="val" onclick={() => menu('status')} title="Derived from runs, PRs, deploys, evidence and releases. Set the status by hand  S"
      ><StatusIcon state={STAGE_STATE[w.stage]} stage={w.stage} label={STAGE_LABEL[w.stage]} /><span>{STAGE_LABEL[w.stage]}</span></button
    >
    {#if w.stage === 'in_prod' && w.state !== 'done'}<span class="chip warning" title="No passing QA verification after its last merge">not QA verified</span>{/if}
    {#each view.standing?.failing ?? [] as f (f)}<span class="chip warning" title="The proof matrix has a ✗ here">✗ {f}</span>{/each}
    {#if w.stage_cause?.imported}<span class="chip warning" title="Imported as {human(w.stage_cause.imported)}; nothing in loom backs it">needs a look</span>{/if}
    {#if moved}<span class="why" class:warn={w.overridden || w.stage_cause?.accepted}>{moved}</span>{/if}
  </dd>

  <dt>Priority</dt>
  <dd>
    <button class="val" onclick={() => menu('priority')} title="Set priority  P"
      ><PriorityIcon priority={w.priority} /><span>{w.priority === 'none' ? 'No priority' : human(w.priority)}</span></button
    >
  </dd>

  <dt>Horizon</dt>
  <dd>
    {#if fixedNow || w.state === 'cancelled'}
      <span class="val static" title={fixedNow ? 'In progress or further along: always now' : ''}><Icon name="clock" size={14} /><span>{HORIZON_WORD[w.horizon]}</span></span>
    {:else}
      <label class="val horizon" title="Now is the board and `loom next`; next and later wait on the Planned page">
        <Icon name="clock" size={14} />
        <span class="sr-only">Horizon</span>
        <select value={w.horizon} onchange={(e) => plan(e.currentTarget.value as Horizon)} aria-label="Horizon">
          {#each HORIZONS as h (h)}<option value={h}>{HORIZON_WORD[h]}</option>{/each}
        </select>
      </label>
    {/if}
  </dd>

  <dt>Assignee</dt>
  <dd>
    <button class="val" onclick={() => menu('assignee')} title="Set assignee  A">
      {#if w.accountable_id}<Avatar who={w.accountable_id} size={18} /><span>{w.accountable_id}</span>{:else}<Icon name="me" size={14} /><span class="faint">unassigned</span>{/if}
    </button>
  </dd>

  <dt>Labels</dt>
  <dd class="wrap">
    <button class="val" onclick={() => menu('label')} title="Labels  L">
      {#each w.areas as a (a)}<span class="chip"><span class="dot"></span>{a}</span>{:else}<span class="faint">Add label</span>{/each}
    </button>
  </dd>

  <dt>Repo</dt>
  <dd>
    {#if w.repo}<span class="val static"><RepoIcon repo={w.repo} size={16} /><span>{repoName(w.repo)}</span></span>{:else}<button class="val" onclick={onedit}><span class="faint">No repo</span></button>{/if}
  </dd>

  {#if owner}
    <dt>Session</dt>
    <dd><span class="val static"><Avatar who={owner.session_name ?? owner.session_id} kind="session" size={18} /><span>{owner.session_name ?? `session ${owner.session_id.slice(0, 8)}`}</span></span></dd>
  {/if}

  {#if view.proofs.length}
    <dt>Proofs</dt>
    <dd>
      <span class="val static">
        <span class="track" role="progressbar" aria-label="Proofs met" aria-valuemin="0" aria-valuemax={view.proofs.length} aria-valuenow={proofsDone}
          ><span style:width="{(100 * proofsDone) / view.proofs.length}%"></span></span
        >
        <span>{proofsDone}/{view.proofs.length}</span>
      </span>
    </dd>
  {/if}

  {#if w.parent_id}
    <dt>Parent</dt>
    <dd><a class="val" href={workPath(w.parent_id)} onclick={link}><Icon name="link" size={13} /><span>{w.parent_id}</span></a></dd>
  {/if}

  {#if view.progress}
    <dt>Progress</dt>
    <dd class="stack"><EpicProgress progress={view.progress} detail /></dd>
  {/if}

  {#if view.children.length}
    <dt>Sub-items</dt>
    <dd class="stack">
      {#each view.children as c (c.id)}
        <a class="val" href={workPath(c.id)} onclick={(e) => (e.preventDefault(), ui.openPeek(c.id))} title={c.title}
          ><StatusIcon state={c.state} /><span class="id">{c.id}</span><span class="ell">{c.title}</span></a
        >
      {/each}
    </dd>
  {/if}

  {#if view.blocked_by.length}
    <dt>Blocked by</dt>
    <dd class="stack">
      {#each view.blocked_by as b (b.id)}
        <a class="val" href={workPath(b.id)} onclick={(e) => (e.preventDefault(), ui.openPeek(b.id))} title={b.title}
          ><StatusIcon state={b.state} /><span class="id">{b.id}</span><span class="ell">{b.title}</span></a
        >
      {/each}
    </dd>
  {/if}

  {#if view.blocks.length}
    <dt>Blocks</dt>
    <dd class="stack">
      {#each view.blocks as b (b.id)}
        <a class="val" href={workPath(b.id)} onclick={(e) => (e.preventDefault(), ui.openPeek(b.id))} title={b.title}
          ><StatusIcon state={b.state} /><span class="id">{b.id}</span><span class="ell">{b.title}</span></a
        >
      {/each}
    </dd>
  {/if}

  <dt>Release</dt>
  <dd>
    {#if w.released_in}
      <a class="val" href="/releases" onclick={link}><Icon name="rocket" size={13} /><span>{w.released_in}</span></a>
    {:else}
      <span class="val static faint">Not released</span>
    {/if}
  </dd>

  <dt>Risk</dt>
  <dd><span class="val static" class:hot={w.risk === 'high' || w.risk === 'critical'}>{human(w.risk)}</span></dd>

  <dt>Type</dt>
  <dd><span class="val static">{human(w.type)}</span></dd>

  {#if view.domains.length}
    <dt>Domains</dt>
    <dd><span class="val static">{view.domains.join(', ')}</span></dd>
  {/if}
</dl>

<style>
  .props {
    display: grid;
    grid-template-columns: 88px minmax(0, 1fr);
    align-items: start;
    gap: 2px var(--s2);
    margin: 0;
  }
  dt {
    padding-top: 6px;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  dd {
    margin: 0;
    min-width: 0;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px;
  }
  dd.stack {
    flex-direction: column;
    align-items: stretch;
  }
  .val {
    all: unset;
    box-sizing: border-box;
    display: inline-flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    min-height: 28px;
    max-width: 100%;
    padding: 2px 6px;
    border-radius: var(--radius);
    color: var(--text);
    font-size: var(--text-md);
    cursor: pointer;
    transition: background var(--fast) var(--ease);
  }
  .val:hover {
    background: var(--surface-hover);
    text-decoration: none;
  }
  .val:focus-visible {
    outline: 2px solid var(--accent);
  }
  .val.static {
    cursor: default;
  }
  .val.static:hover {
    background: none;
  }
  .hot {
    color: var(--red-ink);
  }
  .id {
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  .ell {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .stack .val {
    flex-wrap: nowrap;
  }
  .track {
    width: 72px;
    height: 4px;
    border-radius: 2px;
    background: var(--surface-active);
    overflow: hidden;
  }
  .track span {
    display: block;
    height: 100%;
    background: var(--green);
  }
  .horizon select {
    border: 0;
    outline: none;
    background: transparent;
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }
  .why {
    flex-basis: 100%;
    font-size: var(--text-xs);
    color: var(--text-2);
  }
  .why.warn {
    color: var(--warning-ink, var(--text-2));
  }
</style>
