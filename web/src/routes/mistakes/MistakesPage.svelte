<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago, tokens } from '../../lib/format';
  import { live } from '../../lib/live.svelte';
  import { throttle } from '../../lib/throttle';
  import { ui } from '../../lib/ui.svelte';
  import { DETECTED_BY, MISTAKE_KINDS, MISTAKE_SOURCES, type Mistake, type MistakeCount, type Mistakes } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';

  /** The mistake history: what went wrong, as hooks saw it (observed) or as the owner or a reviewer wrote it (human).
   *  Agents' own accounts are left out unless asked for, and always shown as unverified claims. */
  let data = $state<Mistakes | null>(null);
  let error = $state<string | null>(null);
  let kind = $state('');
  let repo = $state('');
  let detectedBy = $state('');
  let source = $state('');
  let since = $state('');
  let claims = $state(false);
  let outcome = $state('');
  let open = $state<string | null>(null);
  let note = $state({ text: '', detected_by: '', fix: '', impact: '' });
  let noteError = $state<string | null>(null);

  const SINCE: [string, string][] = [
    ['', 'All time'],
    ['1d', 'Last day'],
    ['7d', 'Last 7 days'],
    ['30d', 'Last 30 days'],
  ];
  const DAY = 86_400_000;

  function filter(): Record<string, string> {
    const f: Record<string, string> = {};
    if (kind) f.kind = kind;
    if (repo) f.repo = repo;
    if (detectedBy) f.detected_by = detectedBy;
    if (source) f.source = source;
    if (since) f.since = new Date(clock.now - Number(since.slice(0, -1)) * DAY).toISOString();
    if (claims) f.claims = 'true';
    if (outcome) f.outcome = outcome;
    return f;
  }

  async function load() {
    try {
      data = await api.mistakes(filter());
      error = null;
    } catch (e) {
      error = (e as Error).message;
    }
  }
  onMount(() => {
    void live.start();
  });
  $effect(() => {
    void [kind, repo, detectedBy, source, since, claims, outcome];
    void load();
  });
  const later = throttle(() => void load(), 1000);
  $effect(() => {
    const e = live.lastEvent;
    if (e && e.type.startsWith('mistake.')) later();
  });

  const repos = $derived((data?.stats.by_repo ?? []).map((c) => c.key).filter((k) => k !== 'unknown'));
  const sub = $derived(
    data
      ? `${data.stats.escaped} escaped · ${data.stats.caught_before_merge} caught before merge · ${data.stats.prevented} guard hits (on Learning) · observed and human${claims ? ' and agents’ claims' : ''}${!claims && data.stats.claims_left_out ? ` · ${data.stats.claims_left_out} agent claim(s) hidden` : ''}`
      : undefined,
  );
  const breakdown = $derived<[string, MistakeCount[]][]>(
    data
      ? [
          ['Kind', data.stats.by_kind],
          ['Instruction source', data.stats.by_source],
          ['Context size', data.stats.by_context],
          ['Caught by', data.stats.by_detected_by],
          ['Tool', data.stats.by_tool],
          ['Loaded', data.stats.by_loaded],
        ]
      : [],
  );

  function first(m: Mistake): string {
    const text = m.error_text ?? m.notes[0]?.text ?? '';
    return text.split('\n').find((l) => l.trim())?.trim() ?? '';
  }
  /** Hook records with the same signal and message are one pattern: the newest stands for the rest, with a count. */
  const groups = $derived.by(() => {
    const out: { m: Mistake; others: string[] }[] = [];
    const at: Record<string, number> = {};
    for (const m of data?.mistakes ?? []) {
      const key = m.signal ? `${m.signal}\u0000${m.kind}\u0000${first(m)}` : null;
      const i = key === null ? undefined : at[key];
      if (i === undefined) {
        if (key !== null) at[key] = out.length;
        out.push({ m, others: [] });
      } else {
        out[i].others.push(m.id);
      }
    }
    return out;
  });
  function label(l: string): string {
    if (l.startsWith('skill:')) return `skill ${l.slice(6)}`;
    return l.replace(/^instructions:/, '').split('/').slice(-2).join('/');
  }
  function toggle(id: string) {
    open = open === id ? null : id;
    note = { text: '', detected_by: '', fix: '', impact: '' };
    noteError = null;
  }
  async function save(m: Mistake) {
    const body: Record<string, string> = {};
    for (const [k, v] of Object.entries(note)) if (v.trim()) body[k] = v.trim();
    if (!Object.keys(body).length) return;
    try {
      await api.noteMistake(m.id, body);
      note = { text: '', detected_by: '', fix: '', impact: '' };
      noteError = null;
      await load();
    } catch (e) {
      noteError = (e as Error).message;
    }
  }
</script>

<main class="page" data-page="mistakes">
  <PageHeader title="Mistakes" icon="flag" {sub} />

  <div class="body">
    <form class="filters" aria-label="Filter mistakes" onsubmit={(e) => e.preventDefault()}>
      <label>Outcome <select bind:value={outcome} name="outcome"><option value="">Escaped and caught</option><option value="escaped">Escaped</option><option value="caught_before_merge">Caught before merge</option><option value="prevented">Guard hits</option></select></label>
      <label>Kind <select bind:value={kind} name="kind"><option value="">Any</option>{#each MISTAKE_KINDS as k (k)}<option value={k}>{k.replaceAll('_', ' ')}</option>{/each}</select></label>
      <label>Repo <select bind:value={repo} name="repo"><option value="">Any</option>{#each repos as r (r)}<option value={r}>{r}</option>{/each}</select></label>
      <label>Caught by <select bind:value={detectedBy} name="detected_by"><option value="">Anyone</option>{#each DETECTED_BY as d (d)}<option value={d}>{d}</option>{/each}</select></label>
      <label>Source <select bind:value={source} name="source"><option value="">Any</option>{#each MISTAKE_SOURCES as s (s)}<option value={s}>{s.replace('_md', '.md').replace('agents', 'AGENTS').replace('claude', 'CLAUDE')}</option>{/each}</select></label>
      <label>When <select bind:value={since} name="since">{#each SINCE as [v, t] (v)}<option value={v}>{t}</option>{/each}</select></label>
      <label class="check"><input type="checkbox" bind:checked={claims} name="claims" />Include agents’ claims (unverified)</label>
    </form>

    {#if error}
      <p class="err" role="alert">{error}</p>
    {:else if data}
      {#if data.stats.total}
        <section class="breakdown" aria-label="Breakdown">
          {#each breakdown as [title, counts] (title)}
            {#if counts.length}
              <div class="dim" data-dim={title}>
                <h3>{title}</h3>
                {#each counts.slice(0, 6) as c (c.key)}
                  <div class="row">
                    <span class="key">{c.key}</span>
                    <span class="bar"><span style="width: {(100 * c.n) / Math.max(...counts.map((x) => x.n))}%"></span></span>
                    <span class="n">{c.n}</span>
                  </div>
                {/each}
              </div>
            {/if}
          {/each}
        </section>
      {/if}

      <h2 class="section-title">Records{#if groups.length < data.mistakes.length} · {data.mistakes.length} in {groups.length} rows, repeats grouped{/if}</h2>
      <ol class="list">
        {#each groups as { m, others } (m.id)}
          <li data-mistake={m.id} class:claim={m.provenance === 'agent_claim'}>
            <button class="summary" aria-expanded={open === m.id} onclick={() => toggle(m.id)}>
              <span class="id">{m.id}</span>
              {#if others.length}<span class="chip count" title="The same {m.signal?.replaceAll('_', ' ')} also as {others.join(', ')}">×{others.length + 1}</span>{/if}
              <span class="when" title={m.at}>{ago(m.at, clock.now)}</span>
              <span class="chip outcome {m.outcome}">{m.outcome === 'caught_before_merge' ? 'caught' : m.outcome === 'prevented' ? 'guard hit' : 'escaped'}</span>
              <span class="chip">{m.kind.replaceAll('_', ' ')}</span>
              <span class="chip prov {m.provenance}">{m.provenance === 'agent_claim' ? 'agent’s claim (unverified)' : m.provenance}</span>
              <span class="where">{m.repo ?? ''}{m.tool ? ` · ${m.tool}` : ''}</span>
              <span class="text">{first(m)}</span>
            </button>
            {#if open === m.id}
              <div class="detail">
                {#if m.provenance === 'agent_claim'}
                  <p class="claim-note">Agent’s claim (unverified): an agent wrote this record; nothing in it was observed.</p>
                {/if}
                <dl>
                  {#if others.length}<dt>Same record</dt><dd>{others.length} more: {others.join(', ')}</dd>{/if}
                  {#if m.class_id}<dt>Class</dt><dd>{m.class_id}{m.leak ? ' · leaked: its check was in place' : ''}</dd>{/if}
                  {#if m.caused_by}<dt>Caused by</dt><dd>{m.caused_by}</dd>{/if}
                  {#if m.files.length}<dt>Files</dt><dd class="path">{m.files.join(', ')}</dd>{/if}
                  {#if m.signal}<dt>Signal</dt><dd>{m.signal.replaceAll('_', ' ')}</dd>{/if}
                  <dt>When</dt><dd>{m.at}</dd>
                  {#if m.cwd || m.git_branch}<dt>Where</dt><dd>{m.cwd ?? ''}{m.git_branch ? ` · ${m.git_branch}` : ''}{m.git_head ? ` @ ${m.git_head.slice(0, 10)}` : ''}</dd>{/if}
                  {#if m.session_id}<dt>Session</dt><dd>{m.session_id}{m.agent_id ? ` · agent ${m.agent_id}` : ''}</dd>{/if}
                  {#if m.work_id}<dt>Work</dt><dd><button class="chip link" onclick={() => ui.openPeek(m.work_id!)}>{m.work_id}</button></dd>{/if}
                  {#if m.tool}<dt>Tool</dt><dd>{m.tool}{m.exit_code !== null ? ` · exit ${m.exit_code}` : ''}{m.is_error ? ' · error' : ''}</dd>{/if}
                  {#if m.tool_input}<dt>Input</dt><dd><pre>{m.tool_input}</pre></dd>{/if}
                  {#if m.error_text}<dt>Result</dt><dd><pre>{m.error_text}</pre></dd>{/if}
                  {#if m.loaded.length}<dt>Loaded</dt><dd>{m.loaded.map(label).join(', ')}</dd>{/if}
                  {#if m.context_tokens !== null}<dt>Context</dt><dd>{tokens(m.context_tokens)} tokens</dd>{/if}
                  {#if m.transcript_path || m.transcript_ref}<dt>Transcript</dt><dd class="path">{[m.transcript_path, m.transcript_ref && `(${m.transcript_ref})`].filter(Boolean).join(' ')}</dd>{/if}
                  {#if m.detected_by}<dt>Caught by</dt><dd>{m.detected_by}</dd>{/if}
                  {#if m.fix_ref}<dt>Fix</dt><dd>{m.fix_ref}</dd>{/if}
                  {#if m.impact_ref}<dt>Impact</dt><dd>{m.impact_ref}</dd>{/if}
                </dl>
                {#if m.notes.some((n) => n.provenance === 'human')}
                  <h4>Notes</h4>
                  <ul class="notes">{#each m.notes.filter((n) => n.provenance === 'human') as n (n.n)}<li><span class="when">{n.actor_id} · {ago(n.at, clock.now)}</span> {n.text}</li>{/each}</ul>
                {/if}
                {#if m.notes.some((n) => n.provenance === 'agent_claim')}
                  <h4 class="claim-head">Agent’s claim (unverified)</h4>
                  <ul class="notes claim">{#each m.notes.filter((n) => n.provenance === 'agent_claim') as n (n.n)}<li><span class="when">{n.actor_id} · {ago(n.at, clock.now)}</span> {n.text}</li>{/each}</ul>
                {/if}
                <form class="note" onsubmit={(e) => { e.preventDefault(); void save(m); }}>
                  <textarea bind:value={note.text} rows="2" placeholder="Your note (stored as human)" aria-label="Note"></textarea>
                  <div class="fields">
                    <select bind:value={note.detected_by} aria-label="Caught by"><option value="">Caught by…</option>{#each DETECTED_BY as d (d)}<option value={d}>{d}</option>{/each}</select>
                    <input bind:value={note.fix} placeholder="Fix: commit, PR or file" aria-label="Fix" />
                    <input bind:value={note.impact} placeholder="Impact: run, PR, REL-n, URL" aria-label="Impact" />
                    <button class="btn small" type="submit">Save</button>
                  </div>
                  {#if noteError}<p class="err" role="alert">{noteError}</p>{/if}
                </form>
              </div>
            {/if}
          </li>
        {:else}
          <li class="empty">Nothing recorded for this filter. Hooks record guard blocks, denials and repeated tool failures; agents and reviewers add the rest with <code>loom mistake add</code>.</li>
        {/each}
      </ol>
    {/if}
  </div>
</main>

<style>
  .body {
    display: grid;
    gap: var(--s3);
    padding: var(--s4) var(--s6) var(--s8);
    min-width: 0;
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s3);
    align-items: center;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .filters label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .breakdown {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 220px), 1fr));
    gap: var(--s3);
  }
  .dim {
    display: grid;
    align-content: start;
    gap: 4px;
    padding: var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    min-width: 0;
  }
  h3,
  h4 {
    margin: 0 0 4px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-2);
  }
  .row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 64px 2.5rem;
    align-items: center;
    gap: var(--s2);
    font-size: var(--text-sm);
  }
  .key {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .bar {
    height: 6px;
    border-radius: 3px;
    background: var(--line);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--text-3);
  }
  .n {
    text-align: right;
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
  }
  .list > li {
    border-bottom: 1px solid var(--line);
  }
  .summary {
    display: grid;
    grid-template-columns: 4rem 6rem auto auto auto minmax(0, 12rem) minmax(0, 1fr);
    align-items: baseline;
    gap: var(--s2);
    width: 100%;
    padding: 6px;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    font-size: var(--text-sm);
    text-align: left;
    cursor: pointer;
  }
  .summary:hover {
    background: var(--surface);
  }
  .id,
  .when {
    color: var(--text-3);
    font-size: var(--text-xs);
  }
  .where,
  .text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .where {
    color: var(--text-2);
  }
  .outcome {
    justify-self: start;
  }
  .outcome.escaped {
    color: var(--red-ink);
  }
  .prov.agent_claim,
  .claim-head,
  .claim-note {
    color: var(--amber-ink);
  }
  .claim-note {
    margin: 0 0 var(--s2);
    font-size: var(--text-sm);
  }
  .detail {
    padding: var(--s2) var(--s3) var(--s3);
    display: grid;
    gap: var(--s2);
    min-width: 0;
  }
  dl {
    display: grid;
    grid-template-columns: 7rem minmax(0, 1fr);
    gap: 4px var(--s3);
    margin: 0;
    font-size: var(--text-sm);
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  pre {
    margin: 0;
    max-height: 16rem;
    overflow: auto;
    white-space: pre-wrap;
    font-size: var(--text-xs);
  }
  .notes {
    margin: 0;
    padding-left: var(--s4);
    font-size: var(--text-sm);
  }
  .note {
    display: grid;
    gap: var(--s2);
  }
  .note textarea {
    width: 100%;
    font: inherit;
    font-size: var(--text-sm);
  }
  .fields {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
  }
  .fields input {
    flex: 1 1 12rem;
    min-width: 0;
  }
  .chip.link {
    cursor: pointer;
  }
  .empty {
    padding: 6px;
    color: var(--text-3);
    font-size: var(--text-sm);
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s6);
    }
    .summary {
      grid-template-columns: auto auto minmax(0, 1fr);
    }
    .summary .where,
    .summary .text {
      grid-column: 1 / -1;
    }
    dl {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
