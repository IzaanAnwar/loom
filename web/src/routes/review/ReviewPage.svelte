<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import type { ReviewLayer, ReviewProfile } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import MarkdownField from '../board/MarkdownField.svelte';

  /** LOOM-233: how each repo is reviewed. A reviewer gets `loom review brief <pr>`: this profile cut to the PR's
   *  tier and the paths it changes. Every line shows its layer; the owner edits the board layer here. */
  let all = $state<ReviewProfile[] | null>(null);
  let error = $state<string | null>(null);
  let pick = $state<string | null>(null);
  let editing = $state(false);
  let text = $state('');
  let why = $state('');
  let busy = $state(false);

  async function load() {
    try {
      all = await api.review();
      error = null;
      if (!pick || !all.some((p) => p.repo === pick)) pick = all[0]?.repo ?? null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  onMount(() => {
    void live.start();
    void load();
  });

  const current = $derived(all?.find((p) => p.repo === pick) ?? null);
  const board = $derived(current?.edits.at(-1) ?? null);

  function layerWord(p: ReviewProfile): string {
    if (p.layer === 'repo') return 'REVIEW.md';
    if (p.layer === 'board') return `board v${p.edits.length}`;
    return 'default only';
  }
  const EXAMPLE = '## What failure looks like here\n- A charge that differs from the quote.\n\n## Always full review\n- `src/billing/**`';
  const LAYER: Record<ReviewLayer, string> = { default: 'loom default', repo: 'repo', board: 'board', pointer: 'pointer' };

  function edit() {
    text = board?.body_md ?? '';
    why = '';
    editing = true;
  }
  async function save() {
    if (!current) return;
    busy = true;
    const repo = current.repo;
    const ok = await live.act(async () => {
      const p = await api.setReview(repo, text, why);
      all = all?.map((x) => (x.repo === repo ? p : x)) ?? null;
    });
    busy = false;
    if (ok) editing = false;
  }
</script>

<main>
  <PageHeader title="Review" icon="check" sub={all ? `${all.length} repos` : undefined}></PageHeader>
  <div class="page">
    <p class="lead">
      Reviewers read <code>loom review brief &lt;pr&gt;</code>: this profile cut to the PR's risk tier and the files it changes. The
      repo's REVIEW.md wins over a board edit; AGENTS.md, CLAUDE.md and skills are pointed at, never copied.
    </p>
    {#if error}
      <p class="error" role="alert">Couldn't load review profiles: {error}</p>
    {:else if !all}
      <p class="muted">Loading…</p>
    {:else}
      <div class="repos" role="tablist" aria-label="Repos">
        {#each all as p (p.repo)}
          <button role="tab" class="repo" aria-selected={p.repo === pick} class:on={p.repo === pick} onclick={() => ((pick = p.repo), (editing = false))}>
            <span class="key">{p.repo}</span>
            <span class="layer" data-layer={p.layer ?? 'default'}>{layerWord(p)}</span>
          </button>
        {/each}
      </div>

      {#if current}
        <section class="profile" aria-label="{current.repo} review profile" data-review={current.repo}>
          <header>
            <h2>{current.name}</h2>
            <span class="meta">
              {#if current.no_clone}no clone under [gh] clones: the default and board layers only{:else if current.files.length}{current.files.join(' · ')}{:else}no project files{/if}
            </span>
          </header>

          {#if current.editable}
            <div class="edit">
              {#if editing}
                <MarkdownField bind:value={text} label="Board layer for {current.repo}" id="review-{current.repo}" rows={10} onsubmit={save}
                  placeholder={EXAMPLE} />
                <label class="why">
                  <span>Why</span>
                  <input bind:value={why} placeholder="What this change fixes, for the history" />
                </label>
                <div class="row-end">
                  <button class="btn ghost small" onclick={() => (editing = false)}>Cancel</button>
                  <button class="btn primary small" onclick={save} disabled={busy} title="⌘ Enter">Save v{current.edits.length + 1}</button>
                </div>
              {:else}
                <p class="note">
                  {#if board && board.body_md.trim()}Board layer v{board.version} by {board.by}, {ago(board.at, clock.now)}.{:else}No REVIEW.md: the board layer adds this repo's own rules.{/if}
                  <button class="btn ghost small" onclick={edit}>{board && board.body_md.trim() ? 'Edit' : 'Add rules'}</button>
                </p>
              {/if}
            </div>
          {:else}
            <p class="note">This repo has REVIEW.md: change it with a PR, so the repo keeps one source.</p>
          {/if}

          {#each current.sections as s, i (`${s.source}:${s.heading}:${i}`)}
            <div class="section">
              <h3>{s.heading || 'Notes'} <span class="src" data-layer={s.layer} title={s.source}>{LAYER[s.layer]}{s.layer === 'board' ? ` · ${s.source.replace(/^board /, '')}` : ''}</span></h3>
              <ul>
                {#each s.lines as l, j (j)}
                  <li>
                    <span class="text">{l.text.replace(/^\s*[-*]\s+/, '')}</span>
                    {#if l.tier || l.paths?.length}
                      <span class="scope">
                        {#if l.tier}<span class="chip">{l.tier} tier</span>{/if}
                        {#if l.paths?.length}<span class="chip" title={l.paths.join('\n')}>when the PR changes these paths</span>{/if}
                      </span>
                    {/if}
                  </li>
                {/each}
              </ul>
            </div>
          {/each}

          {#if current.edits.length}
            <details class="history">
              <summary>Board history · {current.edits.length} version{current.edits.length === 1 ? '' : 's'}</summary>
              <ol>
                {#each [...current.edits].reverse() as e (e.version)}
                  <li><span class="mono">v{e.version}</span> {e.by} · {ago(e.at, clock.now)}{e.why ? ` · ${e.why}` : ''}{e.body_md.trim() ? '' : ' · cleared'}</li>
                {/each}
              </ol>
            </details>
          {/if}
        </section>
      {/if}
    {/if}
  </div>
</main>

<style>
  .page {
    max-width: 880px;
    padding: var(--s3) var(--s5) 48px;
  }
  .lead {
    margin: 0 0 var(--s3);
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  code {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .repos {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    margin-bottom: var(--s4);
  }
  .repo {
    display: inline-flex;
    align-items: baseline;
    gap: var(--s2);
    min-height: 36px;
    padding: 0 var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .repo.on {
    border-color: var(--text-2);
    font-weight: 600;
  }
  .layer {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 400;
  }
  .layer[data-layer='repo'],
  .layer[data-layer='board'] {
    color: var(--text-2);
  }
  .profile header {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s1) var(--s3);
    margin-bottom: var(--s2);
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .meta {
    color: var(--text-3);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .note {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
    margin: 0 0 var(--s3);
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .edit {
    display: grid;
    gap: var(--s2);
    margin-bottom: var(--s3);
  }
  .why {
    display: grid;
    gap: var(--s1);
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .why input {
    min-height: 36px;
    padding: 0 var(--s2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
  }
  .row-end {
    display: flex;
    justify-content: flex-end;
    gap: var(--s2);
  }
  .section {
    margin-bottom: var(--s4);
  }
  h3 {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s2);
    margin: 0 0 var(--s1);
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .src {
    color: var(--text-3);
    font-size: var(--text-xs);
    font-weight: 400;
  }
  ul,
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
    border-top: 1px solid var(--line);
  }
  li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s3);
    align-items: baseline;
    padding: var(--s2) 0;
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
    min-width: 0;
  }
  .text {
    flex: 1 1 320px;
    min-width: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .scope {
    display: flex;
    gap: var(--s1);
    flex-wrap: wrap;
  }
  .chip {
    padding: 0 6px;
    border: 1px solid var(--line);
    border-radius: 4px;
    color: var(--text-2);
    font-size: var(--text-xs);
  }
  .history summary {
    cursor: pointer;
    color: var(--text-2);
    font-size: var(--text-sm);
    padding: var(--s1) 0;
  }
  .error {
    color: var(--critical-ink);
  }
  .muted {
    color: var(--text-3);
  }
  @media (max-width: 600px) {
    .page {
      padding: var(--s2) var(--s4) 40px;
    }
    .text {
      flex-basis: 100%;
    }
  }
</style>
