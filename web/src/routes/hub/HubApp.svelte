<script lang="ts">
  import { onMount } from 'svelte';

  /** The team board (CER-561), served by `loom hub serve` under /hub: outcomes people assign to people, their stage
   *  rolled up from each laptop's facts, per-person lanes, the QA queue with its age, what merged and isn't in prod
   *  per repo, team-wide reservations, insights per team, repo and person, and the day's report. */

  type Stage = 'planned' | 'building' | 'in_pr' | 'merged' | 'on_qa' | 'qa_verified' | 'in_prod' | 'cancelled';
  interface Child { person_id: string; work_id: string; repo: string | null; stage: Stage; since: string; prs?: string[] }
  interface OutcomeView {
    id: string; title: string; repo: string | null; assignee_id: string | null; created_at: string;
    assigned_at: string | null; jira_key: string | null; closed_at: string | null;
    stage: Stage; children: Child[]; waiting_on_owner: number;
  }
  interface QaWait { outcome_id: string; person_id: string; work_id: string; repo: string | null; stage: Stage; age_secs: number }
  interface Lane { person_id: string; building: string[]; qa_queue: string[]; waiting_on_owner: string[] }
  interface Reservation { kind: string; repo: string; key: string; person_id: string; branch: string | null; at: string }
  interface Board {
    at: string; outcomes: OutcomeView[]; lanes: Lane[]; qa_queue: QaWait[];
    releases: { repo: string; waiting: QaWait[] }[]; reservations: Reservation[];
  }
  interface Numbers {
    merged: number; released: number; assigned_to_released_h: number | null; review_rounds_avg: number | null;
    reverts: number; mistakes_escaped: number; mistakes_caught: number; flaky_tests: number;
    tokens_per_merge: number | null; waiting_on_people_h: number;
  }
  interface Insights { team: Numbers; repos: Record<string, Numbers>; people: Record<string, Numbers> }
  interface Daily { day: string; text: string }
  interface Token { id: string; name: string; created_at: string; last_used_at: string | null; revoked_at: string | null }

  let me = $state<{ id: string; name: string | null } | null>(null);
  let signedOut = $state(false);
  let board = $state<Board | null>(null);
  let insights = $state<Insights | null>(null);
  let daily = $state<Daily | null>(null);
  let tokens = $state<Token[]>([]);
  let newToken = $state<string | null>(null);
  let error = $state<string | null>(null);
  let title = $state('');
  let assignee = $state('');
  let repo = $state('');

  async function get<T>(path: string): Promise<T> {
    const r = await fetch(path, { credentials: 'same-origin' });
    if (r.status === 401) {
      signedOut = true;
      throw new Error('not signed in');
    }
    if (!r.ok) throw new Error(((await r.json().catch(() => ({}))) as { error?: { message?: string } }).error?.message ?? r.statusText);
    return (await r.json()) as T;
  }

  async function post<T>(path: string, body: unknown): Promise<T> {
    const r = await fetch(path, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    if (!r.ok) throw new Error(((await r.json().catch(() => ({}))) as { error?: { message?: string } }).error?.message ?? r.statusText);
    return (await r.json()) as T;
  }

  async function load() {
    try {
      me = await get('/hub/api/me');
      [board, insights, daily, tokens] = await Promise.all([
        get<Board>('/hub/api/board'),
        get<Insights>('/hub/api/insights?days=30'),
        get<Daily>('/hub/api/report'),
        get<Token[]>('/hub/api/tokens'),
      ]);
      error = null;
    } catch (e) {
      if (!signedOut) error = (e as Error).message;
    }
  }

  async function assign(e: SubmitEvent) {
    e.preventDefault();
    try {
      await post('/hub/api/outcomes', { title, assignee: assignee || null, repo: repo || null });
      title = '';
      await load();
    } catch (err) {
      error = (err as Error).message;
    }
  }

  async function makeToken() {
    const name = prompt('A name for this laptop token');
    if (!name) return;
    try {
      newToken = (await post<{ token: string }>('/hub/api/tokens', { name })).token;
      await load();
    } catch (err) {
      error = (err as Error).message;
    }
  }

  async function revoke(id: string) {
    await post(`/hub/api/tokens/${encodeURIComponent(id)}/revoke`, {}).catch((err) => (error = (err as Error).message));
    await load();
  }

  const STAGE: Record<Stage, string> = {
    planned: 'Planned', building: 'Building', in_pr: 'In PR', merged: 'Merged', on_qa: 'On QA',
    qa_verified: 'QA verified', in_prod: 'In prod', cancelled: 'Cancelled',
  };
  const age = (secs: number) => (secs < 3600 ? `${Math.round(secs / 60)}m` : secs < 172800 ? `${Math.round(secs / 3600)}h` : `${Math.round(secs / 86400)}d`);
  const hours = (h: number | null) => (h === null ? '–' : h < 48 ? `${h.toFixed(1)}h` : `${(h / 24).toFixed(1)}d`);
  const num = (n: number | null, d = 1) => (n === null ? '–' : n.toFixed(d));

  onMount(() => {
    void load();
    const t = setInterval(load, 30_000);
    return () => clearInterval(t);
  });
</script>

{#snippet numbers(name: string, n: Numbers)}
  <tr>
    <th scope="row">{name}</th>
    <td>{n.merged}</td>
    <td>{n.released}</td>
    <td>{hours(n.assigned_to_released_h)}</td>
    <td>{num(n.review_rounds_avg)}</td>
    <td>{n.reverts}</td>
    <td>{n.mistakes_escaped} / {n.mistakes_caught}</td>
    <td>{n.flaky_tests}</td>
    <td>{n.tokens_per_merge === null ? '–' : Math.round(n.tokens_per_merge).toLocaleString()}</td>
    <td>{hours(n.waiting_on_people_h)}</td>
  </tr>
{/snippet}

<main class="hub">
  <header>
    <h1>Team board</h1>
    {#if me}<span class="muted">signed in as {me.name ?? me.id}</span>{/if}
  </header>

  {#if signedOut}
    <p class="lead">Sign in to see the team board. <a class="btn" href="/hub/login">Sign in</a></p>
  {:else if error}
    <p class="error" role="alert">{error}</p>
  {/if}

  {#if daily}<p class="daily" data-daily>{daily.text}</p>{/if}

  {#if board}
    <section aria-labelledby="outcomes">
      <h2 id="outcomes">Outcomes <span class="count">{board.outcomes.length}</span></h2>
      <form class="assign" onsubmit={assign}>
        <input aria-label="Outcome" placeholder="An outcome to assign" bind:value={title} required maxlength="300" />
        <input aria-label="Assignee" placeholder="Person id" bind:value={assignee} />
        <input aria-label="Repo" placeholder="Repo" bind:value={repo} />
        <button class="btn" type="submit">Assign</button>
      </form>
      <table>
        <thead><tr><th>Id</th><th>Outcome</th><th>Who</th><th>Stage (from facts)</th><th>Items</th><th>Waiting on owner</th><th>Jira</th></tr></thead>
        <tbody>
          {#each board.outcomes as o (o.id)}
            <tr data-stage={o.stage} class:closed={!!o.closed_at}>
              <td class="mono">{o.id}</td>
              <td>{o.title}</td>
              <td>{o.assignee_id ?? 'unassigned'}</td>
              <td>{STAGE[o.stage]}{o.closed_at ? ' · closed' : ''}</td>
              <td>{o.children.filter((c) => c.stage === 'in_prod').length}/{o.children.length} in prod</td>
              <td>{o.waiting_on_owner || ''}</td>
              <td class="mono">{o.jira_key ?? ''}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </section>

    <section aria-labelledby="lanes">
      <h2 id="lanes">People</h2>
      <div class="lanes">
        {#each board.lanes as l (l.person_id)}
          <div class="lane">
            <h3>{l.person_id}</h3>
            <p><strong>Building</strong> {l.building.length ? l.building.join(', ') : '–'}</p>
            <p><strong>In the QA queue</strong> {l.qa_queue.length ? l.qa_queue.join(', ') : '–'}</p>
            <p><strong>Waiting on the owner</strong> {l.waiting_on_owner.length ? l.waiting_on_owner.join(', ') : '–'}</p>
          </div>
        {/each}
      </div>
    </section>

    <section aria-labelledby="qa">
      <h2 id="qa">QA queue <span class="count">{board.qa_queue.length}</span></h2>
      <ul class="rows">
        {#each board.qa_queue as q (`${q.outcome_id}/${q.person_id}/${q.work_id}`)}
          <li><span class="mono">{q.outcome_id}</span> {q.person_id}/{q.work_id} · {STAGE[q.stage]} · waiting {age(q.age_secs)}</li>
        {:else}
          <li class="muted">Nothing waits on QA.</li>
        {/each}
      </ul>
    </section>

    <section aria-labelledby="release">
      <h2 id="release">Merged, not in prod</h2>
      {#each board.releases as r (r.repo)}
        <h3>{r.repo}</h3>
        <ul class="rows">
          {#each r.waiting as w (`${w.outcome_id}/${w.person_id}/${w.work_id}`)}
            <li><span class="mono">{w.outcome_id}</span> {w.person_id}/{w.work_id} · {STAGE[w.stage]} · {age(w.age_secs)}</li>
          {/each}
        </ul>
      {:else}
        <p class="muted">Everything merged is in prod.</p>
      {/each}
    </section>

    <section aria-labelledby="reservations">
      <h2 id="reservations">Reservations</h2>
      <ul class="rows">
        {#each board.reservations as r (`${r.kind}/${r.repo}/${r.key}`)}
          <li>{r.kind} <span class="mono">{r.repo} {r.key}</span> · {r.person_id}{r.branch ? ` on ${r.branch}` : ''}</li>
        {:else}
          <li class="muted">No migration number or area is reserved.</li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if insights}
    <section aria-labelledby="insights">
      <h2 id="insights">Insights, last 30 days</h2>
      <table>
        <thead>
          <tr><th></th><th>Merged</th><th>Released</th><th>Assigned to released</th><th>Review rounds</th><th>Reverts</th><th>Mistakes escaped / caught</th><th>Flaky tests</th><th>Tokens per merge</th><th>Waiting on people</th></tr>
        </thead>
        <tbody>
          {@render numbers('Team', insights.team)}
          {#each Object.entries(insights.repos) as [name, n] (name)}{@render numbers(name, n)}{/each}
          {#each Object.entries(insights.people) as [name, n] (name)}{@render numbers(name, n)}{/each}
        </tbody>
      </table>
    </section>
  {/if}

  {#if me}
    <section aria-labelledby="tokens">
      <h2 id="tokens">Laptop tokens</h2>
      {#if newToken}
        <p class="lead" role="status">Shown once. On the laptop: <code>echo '{newToken}' | loom link join {location.origin}</code></p>
      {/if}
      <button class="btn" onclick={makeToken}>New laptop token</button>
      <ul class="rows">
        {#each tokens as t (t.id)}
          <li>{t.name} · {t.revoked_at ? 'revoked' : t.last_used_at ? `used ${t.last_used_at}` : 'not used yet'}
            {#if !t.revoked_at}<button class="btn small" onclick={() => revoke(t.id)}>Revoke</button>{/if}
          </li>
        {/each}
      </ul>
    </section>
  {/if}
</main>

<style>
  .hub {
    max-width: 1200px;
    margin: 0 auto;
    padding: 24px 16px 64px;
    color: var(--fg);
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 12px;
  }
  h1 {
    font-size: 20px;
    margin: 0 0 8px;
  }
  h2 {
    font-size: 15px;
    margin: 28px 0 8px;
  }
  h3 {
    font-size: 13px;
    margin: 12px 0 4px;
  }
  .muted,
  .count {
    color: var(--muted);
  }
  .daily {
    padding: 8px 12px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 13px;
  }
  th,
  td {
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }
  tr.closed {
    color: var(--muted);
  }
  .mono {
    font-family: var(--font-mono, ui-monospace, monospace);
  }
  .lanes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: 12px;
  }
  .lane {
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 8px 12px;
    font-size: 13px;
  }
  .lane p {
    margin: 4px 0;
  }
  .rows {
    list-style: none;
    padding: 0;
    margin: 0;
    font-size: 13px;
  }
  .rows li {
    padding: 4px 0;
    border-bottom: 1px solid var(--border);
  }
  .assign {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-bottom: 8px;
  }
  .assign input {
    flex: 1 1 160px;
    min-width: 0;
  }
  .error {
    color: var(--danger, #b42318);
  }
</style>
