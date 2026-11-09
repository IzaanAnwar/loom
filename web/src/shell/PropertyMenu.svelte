<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { fuzzy } from '../lib/fuzzy';
  import { live } from '../lib/live.svelte';
  import { ui, type PropertyKind } from '../lib/ui.svelte';
  import { PRIORITIES, WORK_STATES, type Priority, type WorkState } from '../lib/types';
  import { human } from '../lib/format';
  import StatusIcon from '../lib/icons/StatusIcon.svelte';
  import PriorityIcon from '../lib/icons/PriorityIcon.svelte';
  import Avatar from '../lib/icons/Avatar.svelte';
  import Icon from '../lib/icons/Icon.svelte';

  /** `s`, `p`, `a`, `l`: pick a status, priority, assignee or labels for one item, by typing or arrows. */
  const { kind, id } = untrack(() => ui.menu) as { kind: PropertyKind; id: string };

  let dialog: HTMLDialogElement;
  let input: HTMLInputElement;
  let query = $state('');
  let active = $state(0);

  const card = $derived(live.cards().find((c) => c.id === id) ?? live.details.get(id)?.work);
  const TITLE: Record<PropertyKind, string> = { status: 'Status', priority: 'Priority', assignee: 'Assignee', label: 'Labels' };

  type Option = { key: string; label: string; on: boolean };
  const options = $derived.by((): Option[] => {
    if (!card) return [];
    if (kind === 'status') return WORK_STATES.map((s) => ({ key: s, label: human(s), on: card.state === s }));
    if (kind === 'priority') return PRIORITIES.map((p) => ({ key: p, label: p === 'none' ? 'No priority' : human(p), on: card.priority === p }));
    if (kind === 'assignee') {
      const people = new Set(
        [...(live.directory?.people.map((p) => p.id) ?? []), ...live.cards().flatMap((c) => (c.accountable_id ? [c.accountable_id] : []))],
      );
      return [{ key: '', label: 'Unassigned', on: !card.accountable_id }, ...[...people].sort().map((p) => ({ key: p, label: p, on: card.accountable_id === p }))];
    }
    const labels = new Set([...live.cards().flatMap((c) => c.areas), ...card.areas]);
    const typed = query.trim().toLowerCase();
    const list = [...labels].sort().map((l) => ({ key: l, label: l, on: card.areas.includes(l) }));
    if (typed && /^[a-z0-9][a-z0-9-]*$/.test(typed) && !labels.has(typed)) list.unshift({ key: typed, label: `Add label "${typed}"`, on: false });
    return list;
  });
  const results = $derived.by(() => {
    const q = query.trim();
    if (!q) return options;
    return options
      .map((o) => ({ o, s: o.label.startsWith('Add label') ? 1000 : fuzzy(q, o.label) }))
      .filter((x) => x.s >= 0)
      .sort((a, b) => b.s - a.s)
      .map((x) => x.o);
  });

  $effect(() => {
    void query;
    active = Math.max(0, results.findIndex((o) => o.on));
  });

  onMount(() => {
    dialog.showModal();
    input.focus();
  });

  function close() {
    if (dialog.open) dialog.close();
    ui.menu = null;
  }

  async function pick(o: Option | undefined) {
    if (!o || !card) return;
    if (kind === 'label') {
      const areas = o.on ? card.areas.filter((a) => a !== o.key) : [...card.areas, o.key];
      query = '';
      await live.edit(id, { areas });
      return;
    }
    if (kind === 'status' && o.key === 'done' && 'stage' in card && card.stage !== 'qa_verified' && card.stage !== 'in_prod')
      ui.accept = { id, title: card.title, stage: card.stage };
    else if (kind === 'status') void live.move(id, o.key as WorkState);
    else if (kind === 'priority') void live.edit(id, { priority: o.key as Priority });
    else void live.edit(id, { accountable_id: o.key || null });
    close();
  }

  function keydown(e: KeyboardEvent) {
    if (e.key === 'ArrowDown' || (e.key === 'n' && e.ctrlKey)) {
      e.preventDefault();
      active = Math.min(results.length - 1, active + 1);
    } else if (e.key === 'ArrowUp' || (e.key === 'p' && e.ctrlKey)) {
      e.preventDefault();
      active = Math.max(0, active - 1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      e.stopPropagation();
      void pick(results[active]);
    } else if (/^[1-9]$/.test(e.key) && !query && kind !== 'label' && kind !== 'assignee') {
      e.preventDefault();
      void pick(results[Number(e.key) - 1]);
    }
    void tick().then(() => dialog?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }));
  }
</script>

<dialog bind:this={dialog} class="menu" onclose={() => (ui.menu = null)} aria-label="{TITLE[kind]} for {id}">
  <div class="head">
    <span class="for">{id}</span>
    <input
      bind:this={input}
      bind:value={query}
      onkeydown={keydown}
      placeholder={kind === 'label' ? 'Toggle or add a label…' : `Set ${TITLE[kind].toLowerCase()}…`}
      role="combobox"
      aria-expanded="true"
      aria-controls="menu-list"
      aria-label={TITLE[kind]}
      autocomplete="off"
      spellcheck="false"
    />
  </div>
  <ul id="menu-list" role="listbox" aria-label={TITLE[kind]} aria-multiselectable={kind === 'label'}>
    {#each results as o, i (o.key)}
      <li
        role="option"
        aria-selected={i === active}
        class:active={i === active}
        onmousemove={() => (active = i)}
        onmousedown={(e) => {
          e.preventDefault();
          void pick(o);
        }}
      >
        {#if kind === 'status'}<StatusIcon state={o.key as WorkState} />
        {:else if kind === 'priority'}<PriorityIcon priority={o.key as Priority} />
        {:else if kind === 'assignee'}{#if o.key}<Avatar who={o.key} size={16} />{:else}<Icon name="me" size={14} />{/if}
        {:else}<span class="box" class:on={o.on}>{#if o.on}<Icon name="check" size={11} />{/if}</span>{/if}
        <span class="label">{o.label}</span>
        {#if o.on && kind !== 'label'}<Icon name="check" size={13} />{/if}
        {#if i < 9 && (kind === 'status' || kind === 'priority')}<kbd>{i + 1}</kbd>{/if}
      </li>
    {:else}
      <li class="none" role="presentation">Nothing matches</li>
    {/each}
  </ul>
</dialog>

<style>
  .menu {
    margin: 18vh auto auto;
    width: min(380px, calc(100vw - 32px));
    padding: 0;
    border: 0;
    border-radius: var(--radius);
    background: var(--surface-raised);
    color: var(--text);
    box-shadow: var(--shadow-float);
    overflow: hidden;
    animation: pop var(--fast) var(--ease);
  }
  .menu::backdrop {
    background: transparent;
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: translateY(-4px) scale(0.99);
    }
  }
  .head {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 0 var(--s3);
    border-bottom: 1px solid var(--line);
  }
  .for {
    flex: none;
    padding: 0 6px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: var(--text-xs);
    line-height: 18px;
  }
  input {
    flex: 1;
    height: 40px;
    border: 0;
    background: transparent;
    outline: none;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 4px;
    max-height: 320px;
    overflow-y: auto;
  }
  li[role='option'] {
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 32px;
    padding: 0 var(--s2);
    border-radius: var(--radius);
    cursor: pointer;
  }
  li.active {
    background: var(--surface-active);
  }
  .label {
    flex: 1;
  }
  .box {
    display: inline-grid;
    place-items: center;
    width: 14px;
    height: 14px;
    border: 1px solid var(--line-strong);
    border-radius: 3px;
  }
  .box.on {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--on-accent);
  }
  .none {
    padding: var(--s3);
    color: var(--text-3);
  }
</style>
