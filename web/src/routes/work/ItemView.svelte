<script lang="ts">
  import WhyState from './WhyState.svelte';
  import { onMount, tick } from 'svelte';
  import { live } from '../../lib/live.svelte';
  import { link, workPath } from '../../lib/router.svelte';
  import type { ThreadEntry } from '../../lib/types';
  import { repoName } from '../home/words';
  import CopyId from '../board/CopyId.svelte';
  import RunTree from '../board/RunTree.svelte';
  import DecisionItem from '../board/DecisionItem.svelte';
  import MarkdownField from '../board/MarkdownField.svelte';
  import WorkDrawer from '../board/WorkDrawer.svelte';
  import Lineage from './Lineage.svelte';
  import PlanPanel from './PlanPanel.svelte';
  import EpicTop from './EpicTop.svelte';
  import ItemFacts from './ItemFacts.svelte';
  import ProposedLinks from './ProposedLinks.svelte';
  import ProofMatrix from '../shared/ProofMatrix.svelte';
  import Properties from './Properties.svelte';
  import Handoff from './Handoff.svelte';
  import Related from './Related.svelte';
  import Thread from './Thread.svelte';
  import RepoIcon from '../../lib/icons/RepoIcon.svelte';
  import Icon from '../../lib/icons/Icon.svelte';

  /** One item, like an issue page: title and description edited in place, properties beside, one thread below. */
  let { id, mode = 'page' }: { id: string; mode?: 'page' | 'peek' } = $props();

  onMount(() => {
    live.watching.add(id);
    void live.loadDetail(id);
    return () => live.watching.delete(id);
  });

  const view = $derived(live.details.get(id));
  const error = $derived(live.detailErrors.get(id));
  const w = $derived(view?.work);

  let title = $state('');
  let titleEl = $state<HTMLTextAreaElement>();
  let editingBody = $state(false);
  let body = $state('');
  let details = $state(false);
  let showAgents = $state(true);

  $effect(() => {
    if (w && document.activeElement !== titleEl) title = w.title;
  });
  // Sized again on the next frame and on every width change: the first measure can run before layout (the peek
  // panel opening, fonts loading) and leave the title clipped to one line.
  function fit() {
    if (!titleEl) return;
    titleEl.style.height = 'auto';
    titleEl.style.height = `${titleEl.scrollHeight}px`;
  }
  $effect(() => {
    void title;
    fit();
    const frame = requestAnimationFrame(fit);
    return () => cancelAnimationFrame(frame);
  });
  $effect(() => {
    if (!titleEl || typeof ResizeObserver !== 'function') return;
    const watch = new ResizeObserver(fit);
    watch.observe(titleEl);
    return () => watch.disconnect();
  });

  async function saveTitle() {
    const t = title.replace(/\s+/g, ' ').trim();
    if (!w || !t || t === w.title) {
      if (w) title = w.title;
      return;
    }
    await live.edit(id, { title: t });
  }
  function titleKey(e: KeyboardEvent) {
    if (e.key === 'Enter') {
      e.preventDefault();
      titleEl?.blur();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      title = w?.title ?? '';
      titleEl?.blur();
    }
  }
  async function editBody() {
    body = w?.body_md ?? '';
    editingBody = true;
    await tick();
    document.getElementById(`body-${id}`)?.focus();
  }
  async function saveBody() {
    if (await live.edit(id, { body_md: body })) editingBody = false;
  }
  function bodyClick(e: MouseEvent) {
    if ((e.target as HTMLElement).closest('a, input')) return;
    void editBody();
  }

  const decisions = $derived(view ? view.decisions.filter((d) => d.state === 'open') : []);
  const entries = $derived<ThreadEntry[]>(
    view?.thread ??
      (view?.comments ?? []).map((c) => ({
        id: c.id,
        at: c.created_at,
        source: 'loom' as const,
        kind: 'comment',
        actor: c.actor_id,
        actor_kind: c.actor_id.startsWith('agent:') ? ('agent' as const) : ('human' as const),
        title: 'commented',
        body_md: c.body_md,
        comment_id: c.id,
      })),
  );
  const threadHtml = $derived<Record<string, string>>(
    view?.html.thread ?? view?.html.comments ?? {},
  );
  const mirrorTo = $derived.by(() => {
    const lin = view?.lineage;
    if (!lin) return null;
    const issue = lin.issues[0]?.ref;
    if (issue) return issue;
    const open = lin.prs.find((p) => p.pr.state === 'open' || p.pr.state === 'draft') ?? lin.prs[lin.prs.length - 1];
    return open ? `${open.pr.repo.replace(/^.*\//, '')}#${open.pr.number}` : null;
  });
</script>

<article class="item {mode}" data-page="work" data-id={id} data-detail={id}>
  {#if w && view}
    <div class="main">
      <div class="crumb">
        {#if w.repo}<RepoIcon repo={w.repo} size={16} /><span class="muted">{repoName(w.repo)}</span><span class="faint">/</span>{/if}
        {#if w.parent_id}<a href={workPath(w.parent_id)} onclick={link} class="muted">{w.parent_id}</a><span class="faint">/</span>{/if}
        <CopyId {id} />
        <span class="grow"></span>
        <button class="btn ghost small" onclick={() => (details = true)} title="Edit every field">Edit details</button>
      </div>

      <label class="sr-only" for="title-{id}">Title</label>
      <textarea
        id="title-{id}"
        class="title"
        rows="1"
        bind:this={titleEl}
        bind:value={title}
        onblur={saveTitle}
        onkeydown={titleKey}
        spellcheck="false"
      ></textarea>

      {#if view.progress}<EpicTop {id} />{/if}

      {#if view.next}
        <p class="next" data-next={view.next.owes}>
          <span class="muted">Next</span>
          <span>{view.next.what}</span>{#if view.next.owes === 'owner'}<span class="chip waiting">owner</span>{:else if view.next.who}<span class="chip">{view.next.who}</span>{/if}
          {#if view.next.command && view.next.owes !== 'owner'}
            <details class="for-agents"><summary>for agents</summary><code class="mono">{view.next.command}</code></details>
          {/if}
        </p>
      {/if}

      <Handoff {view} />

      {#if editingBody}
        <div class="body-edit">
          <MarkdownField bind:value={body} label="Description" id="body-{id}" rows={10} onsubmit={saveBody} />
          <div class="row-end">
            <button class="btn ghost small" onclick={() => (editingBody = false)}>Cancel</button>
            <button class="btn primary small" onclick={saveBody} title="⌘ Enter">Save</button>
          </div>
        </div>
      {:else if view.html.body}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
        <div class="body" onclick={bodyClick} title="Click to edit">
          <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by the server (pulldown-cmark + ammonia) -->
          <div class="md" data-body={id}>{@html view.html.body}</div>
        </div>
      {:else}
        <button class="add-body" onclick={editBody}>Add a description…</button>
      {/if}

      <div class="peek-props"><Properties {view} onedit={() => (details = true)} /></div>

      <Related {id} />

      {#if view.proofs.length}
        <details class="sec fold" aria-label="Proofs" open={view.proofs.some((p) => !p.evidence_id)}>
          <summary><h3>Proofs</h3> <span class="muted">{view.proofs.filter((p) => p.evidence_id).length} of {view.proofs.length} met</span></summary>
          <ul class="proofs">
            {#each view.proofs as p (p.n)}
              <li class:met={p.evidence_id}>
                <span class="tick" aria-label={p.evidence_id ? 'met' : 'open'}>{#if p.evidence_id}<Icon name="check" size={11} />{/if}</span>
                <span>{p.text}</span>
              </li>
            {/each}
          </ul>
        </details>
      {/if}

      {#if view.matrix && (view.prs.length || view.matrix.deps.length)}
        <details class="sec fold" aria-label="Proof matrix" id="matrix" open={!view.matrix.ready}>
          <summary><h3>Proof for the current head</h3> <span class="chip {view.matrix.ready ? 'ok' : ''}" data-ready={view.matrix.ready}>{view.matrix.ready ? 'ready to ship' : 'not ready'}</span></summary>
          <ProofMatrix matrix={view.matrix} />
        </details>
      {/if}

      {#if decisions.length}
        <section class="sec" aria-label="Waiting on you">
          <h3>Waiting on you</h3>
          <div class="stack">
            {#each decisions as d (d.id)}<DecisionItem {d} showWork={false} />{/each}
          </div>
        </section>
      {/if}

      {#if view.progress}<PlanPanel {id} />{/if}
      <WhyState id={view.work.id} />
      {#if view.facts}<ItemFacts facts={view.facts} waits={view.standing?.waits ?? []} />{/if}

      {#if view.proposed_prs?.length}<ProposedLinks {id} links={view.proposed_prs} />{/if}

      {#if view.lineage}
        <details class="sec fold lineage-sec" open={view.lineage.prs.some((p) => p.pr.state === 'open' || p.pr.state === 'draft')}>
          <summary><h3>PRs and issues</h3> <span class="muted">{view.lineage.prs.length} PRs · {view.lineage.issues.length} issues</span></summary>
          <Lineage {view} />
        </details>
      {/if}

      {#if view.runs.length}
        <section class="sec" aria-label="Agents">
          <button class="h3" onclick={() => (showAgents = !showAgents)} aria-expanded={showAgents}>
            <span class="chev" class:shut={!showAgents}><Icon name="down" size={12} /></span>Agents
            <span class="count">{view.runs.length}</span>
          </button>
          {#if showAgents}<RunTree runs={view.runs} />{/if}
        </section>
      {/if}

      <div class="activity">
        <Thread workId={id} {entries} html={threadHtml} {mirrorTo} />
      </div>
    </div>

    {#if mode === 'page'}
      <aside class="side">
        <div class="side-in"><Properties {view} onedit={() => (details = true)} /></div>
      </aside>
    {/if}
  {:else if error}
    <p class="missing" role="alert">{id}: {error}</p>
  {:else}
    <div class="main" aria-busy="true" aria-label="Loading {id}">
      <span class="skeleton" style:height="16px" style:width="140px"></span>
      <span class="skeleton" style:height="28px" style:width="70%"></span>
      <span class="skeleton" style:height="96px"></span>
      <span class="skeleton" style:height="160px"></span>
    </div>
  {/if}
</article>

{#if details}
  <WorkDrawer editId={id} onclose={() => (details = false)} />
{/if}

<style>
  .item {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 280px;
    align-items: start;
    min-height: 100%;
  }
  .main {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--s4);
    align-content: start;
    min-width: 0;
    max-width: 860px;
    width: 100%;
    justify-self: center;
    padding: var(--s5) var(--s8) var(--s8);
  }
  .side-in {
    position: sticky;
    top: 60px;
  }
  .side {
    align-self: stretch;
    padding: var(--s5) var(--s4);
    border-left: 1px solid var(--line);
    background: var(--surface-app);
  }
  .crumb {
    display: flex;
    align-items: center;
    gap: 6px;
    min-height: 24px;
    font-size: var(--text-sm);
  }
  .grow {
    flex: 1;
  }
  .title {
    width: 100%;
    margin: 0;
    padding: 2px 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text);
    font-size: var(--text-xl);
    font-weight: 600;
    line-height: 1.3;
    letter-spacing: -0.012em;
    resize: none;
    overflow: hidden;
    outline: none;
  }
  .title:focus {
    box-shadow: 0 0 0 1px var(--line-strong);
  }
  .body {
    margin: -4px -8px 0;
    padding: 4px 8px;
    border-radius: var(--radius);
    cursor: text;
    transition: background var(--fast) var(--ease);
  }
  .body:hover {
    background: var(--surface-hover);
  }
  .add-body {
    all: unset;
    color: var(--text-3);
    cursor: text;
  }
  .body-edit {
    display: grid;
    gap: var(--s2);
  }
  .row-end {
    display: flex;
    justify-content: flex-end;
    gap: var(--s2);
  }
  .sec {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--s2);
    padding-top: var(--s3);
    border-top: 1px solid var(--line);
  }
  .sec h3,
  .h3 {
    all: unset;
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-2);
  }
  .h3 {
    cursor: pointer;
  }
  .h3:focus-visible {
    outline: 2px solid var(--accent);
  }
  .chev {
    display: inline-flex;
    color: var(--text-3);
    transition: transform var(--fast) var(--ease);
  }
  .chev.shut {
    transform: rotate(-90deg);
  }
  .stack {
    display: grid;
    gap: var(--s2);
  }
  .proofs {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 4px;
  }
  .proofs li {
    display: flex;
    align-items: flex-start;
    gap: var(--s2);
  }
  .tick {
    display: inline-grid;
    place-items: center;
    flex: none;
    width: 14px;
    height: 14px;
    margin-top: 2px;
    border: 1px solid var(--line-strong);
    border-radius: 3px;
  }
  .met .tick {
    background: var(--green);
    border-color: var(--green);
    color: var(--surface);
  }
  .met span:last-child {
    color: var(--text-2);
  }
  .lineage-sec :global(.lineage) {
    margin: 0;
  }
  .activity {
    padding-top: var(--s4);
    border-top: 1px solid var(--line);
  }
  .missing {
    margin: var(--s5);
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    color: var(--red-ink);
    background: var(--red-soft);
  }

  .peek {
    grid-template-columns: minmax(0, 1fr);
  }
  .peek .main {
    padding: var(--s4) var(--s5) var(--s6);
    max-width: none;
  }
  .peek-props {
    padding: var(--s2) 0;
    border-top: 1px solid var(--line);
  }
  .peek-props :global(.props) {
    grid-template-columns: 80px minmax(0, 1fr) 80px minmax(0, 1fr);
  }

  .item:not(.peek) .peek-props {
    display: none;
  }
  @container (max-width: 760px) {
    .item:not(.peek) {
      grid-template-columns: minmax(0, 1fr);
    }
    .item:not(.peek) .side {
      display: none;
    }
    .item:not(.peek) .peek-props {
      display: block;
    }
    .item:not(.peek) .main {
      padding: var(--s4) var(--s4) var(--s6);
    }
  }
  @container (max-width: 560px) {
    .peek-props :global(.props) {
      grid-template-columns: 80px minmax(0, 1fr);
    }
  }
  .next {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 6px 8px;
    margin: 0 0 12px;
    font-size: 13px;
    min-width: 0;
  }
  .next code {
    font-size: 12px;
    overflow-wrap: anywhere;
    min-width: 0;
  }
  .fold > summary {
    display: flex;
    align-items: baseline;
    gap: 8px;
    cursor: pointer;
    list-style-position: inside;
  }
  .fold > summary h3 {
    display: inline;
  }
  .for-agents {
    flex-basis: 100%;
    font-size: var(--text-sm);
  }
</style>
