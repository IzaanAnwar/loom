<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '../../lib/icons/Icon.svelte';
  import { theme, cycleTheme } from '../../lib/theme.svelte';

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

  interface AuditRow {
    send_id: string; kind: string; label: string; from_person: string; to_person: string; size: number;
    sent_at: string; taken_at: string | null; expired_at: string | null; withdrawn_at?: string | null;
  }
  interface Directory { people: { id: string; name: string | null }[]; repos: string[] }
  type Page = 'board' | 'inbox' | 'insights' | 'tokens';
  const PAGES: { id: Page; label: string; icon: 'board' | 'inbox' | 'insights' | 'link' }[] = [
    { id: 'board', label: 'Team board', icon: 'board' },
    { id: 'inbox', label: 'Inbox', icon: 'inbox' },
    { id: 'insights', label: 'Insights', icon: 'insights' },
    { id: 'tokens', label: 'Laptop tokens', icon: 'link' },
  ];
  const pageOf = (h: string): Page => (PAGES.find((p) => `#${p.id}` === h)?.id ?? 'board');
  let page = $state<Page>(pageOf(location.hash));
  let directory = $state<Directory>({ people: [], repos: [] });
  let audit = $state<AuditRow[]>([]);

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
      [board, insights, daily, tokens, directory, audit] = await Promise.all([
        get<Board>('/hub/api/board'),
        get<Insights>('/hub/api/insights?days=30'),
        get<Daily>('/hub/api/report'),
        get<Token[]>('/hub/api/tokens'),
        get<Directory>('/hub/api/directory'),
        get<AuditRow[]>('/hub/api/sealed'),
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

  const personName = (id: string | null) => (id ? (directory.people.find((p) => p.id === id)?.name ?? id) : 'unassigned');
  const auditState = (r: AuditRow) =>
    r.taken_at ? `opened ${r.taken_at.slice(0, 16).replace('T', ' ')}` : r.withdrawn_at ? 'withdrawn by its sender' : r.expired_at ? 'expired unopened' : 'waiting';
  function go(p: Page) {
    page = p;
    history.replaceState(null, '', `#${p}`);
  }

  onMount(() => {
    const onHash = () => (page = pageOf(location.hash));
    window.addEventListener('hashchange', onHash);
    void load();
    const t = setInterval(load, 30_000);
    return () => {
      clearInterval(t);
      window.removeEventListener('hashchange', onHash);
    };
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

<div class="app">
  <aside class="side" aria-label="Navigation">
    <div class="top">
      <span class="brand"><span class="mark" aria-hidden="true"><Icon name="loom" size={14} /></span><span class="word">loom</span></span>
      <span class="hub-tag">team hub</span>
    </div>
    <nav aria-label="Team pages">
      {#each PAGES as p (p.id)}
        <a href="#{p.id}" class:on={page === p.id} aria-current={page === p.id ? 'page' : undefined} onclick={(e) => (e.preventDefault(), go(p.id))}>
          <Icon name={p.icon} size={15} /><span class="label">{p.label}</span>
          {#if p.id === 'inbox' && audit.some((r) => !r.taken_at && !r.expired_at && !r.withdrawn_at && r.to_person === me?.id)}<span class="badge">{audit.filter((r) => !r.taken_at && !r.expired_at && !r.withdrawn_at && r.to_person === me?.id).length}</span>{/if}
        </a>
      {/each}
    </nav>
    <div class="foot">
      {#if me}<span class="who" title={me.id}><Icon name="me" size={14} /><span class="label">{me.name ?? me.id}</span></span>{/if}
      <button class="btn ghost small foot-btn" onclick={cycleTheme} aria-label="Theme: {theme.mode}">
        <Icon name={theme.mode === 'dark' ? 'moon' : 'sun'} size={14} /><span class="label">{theme.mode === 'system' ? 'System theme' : theme.mode === 'dark' ? 'Dark' : 'Light'}</span>
      </button>
    </div>
  </aside>

  <main class="hub" data-hub-page={page}>
    <header class="head">
      <h1>{PAGES.find((p) => p.id === page)?.label}</h1>
    </header>

    {#if signedOut}
      <p class="lead">Sign in to see the team board. <a class="btn" href="/hub/login">Sign in</a></p>
    {:else if error}
      <p class="error" role="alert">{error}</p>
    {/if}

    {#if page === 'board'}
      {#if daily}<p class="daily" data-daily>{daily.text}</p>{/if}
      {#if board}
        <section aria-labelledby="outcomes">
          <h2 id="outcomes">Outcomes <span class="count">{board.outcomes.length}</span></h2>
          <form class="assign" onsubmit={assign}>
            <input aria-label="Outcome" placeholder="An outcome to assign" bind:value={title} required maxlength="300" />
            <select aria-label="Assignee" bind:value={assignee} data-assignee>
              <option value="">Unassigned</option>
              {#each directory.people as p (p.id)}<option value={p.id}>{p.name ?? p.id}</option>{/each}
            </select>
            <select aria-label="Repo" bind:value={repo} data-repo>
              <option value="">No repo</option>
              {#each directory.repos as r (r)}<option value={r}>{r}</option>{/each}
            </select>
            <button class="btn" type="submit">Assign</button>
          </form>
          <div class="scroll">
            <table>
              <thead><tr><th>Id</th><th>Outcome</th><th>Who</th><th>Stage (from facts)</th><th>Items</th><th>Waiting on owner</th><th>Jira</th></tr></thead>
              <tbody>
                {#each board.outcomes as o (o.id)}
                  <tr data-stage={o.stage} class:closed={!!o.closed_at}>
                    <td class="mono">{o.id}</td>
                    <td>{o.title}{#if o.repo}{' '}<span class="muted">· {o.repo}</span>{/if}</td>
                    <td>{personName(o.assignee_id)}</td>
                    <td><span class="chip">{STAGE[o.stage]}</span>{o.closed_at ? ' · closed' : ''}</td>
                    <td>{o.children.filter((c) => c.stage === 'in_prod').length}/{o.children.length} in prod</td>
                    <td>{o.waiting_on_owner || ''}</td>
                    <td class="mono">{o.jira_key ?? ''}</td>
                  </tr>
                {:else}
                  <tr><td colspan="7" class="muted">No outcomes yet: assign one above.</td></tr>
                {/each}
              </tbody>
            </table>
          </div>
        </section>

        <section aria-labelledby="lanes">
          <h2 id="lanes">People</h2>
          <div class="lanes">
            {#each board.lanes as l (l.person_id)}
              <div class="lane">
                <h3>{personName(l.person_id)}</h3>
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
    {:else if page === 'inbox'}
      <section aria-labelledby="inbox-h" data-hub-inbox>
        <h2 id="inbox-h">Secrets and files <span class="count">sent to you or by you · labels only</span></h2>
        <p class="muted note">End-to-end encrypted between laptops: the hub keeps ciphertext only, deletes it once opened or after 24 hours, and
          never sees a value. Open what was sent to you on your laptop: <code>loom room secret list</code> or the board's Team page.</p>
        <ul class="rows">
          {#each audit as r (r.send_id)}
            <li>
              <Icon name={r.kind === 'secret' ? 'shield' : 'doc'} size={13} />
              <strong>{r.label}</strong>
              <span class="muted">{r.kind} · {r.from_person === me?.id ? `to ${personName(r.to_person)}` : `from ${personName(r.from_person)}`} · {r.sent_at.slice(0, 16).replace('T', ' ')} · {auditState(r)}</span>
            </li>
          {:else}
            <li class="muted">Nothing sent to you or by you yet.</li>
          {/each}
        </ul>
      </section>
    {:else if page === 'insights'}
      {#if insights}
        <section aria-labelledby="insights">
          <h2 id="insights">Last 30 days</h2>
          <div class="scroll">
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
          </div>
        </section>
      {/if}
    {:else if page === 'tokens' && me}
      <section aria-labelledby="tokens">
        <h2 id="tokens">Your laptops</h2>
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
</div>

<style>
  .app {
    display: grid;
    grid-template-columns: 220px minmax(0, 1fr);
    min-height: 100vh;
    background: var(--surface);
    color: var(--text);
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: var(--s4);
    padding: var(--s2);
    background: var(--surface-side);
    border-right: 1px solid var(--line);
  }
  .top {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 2px 0 0 4px;
  }
  .brand {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
    font-weight: 600;
    font-size: var(--text-md);
  }
  .mark {
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: var(--radius-sm);
    background: var(--accent);
    color: var(--on-accent);
  }
  .hub-tag {
    font-size: var(--text-xs);
    color: var(--text-3);
  }
  nav {
    display: grid;
    gap: 1px;
  }
  nav a {
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 28px;
    padding: 0 var(--s2);
    border-radius: var(--radius);
    color: var(--text-2);
    font-weight: 500;
    font-size: var(--text-sm);
  }
  nav a:hover {
    text-decoration: none;
    background: var(--surface-hover);
    color: var(--text);
  }
  nav a.on {
    background: var(--surface-hover);
    color: var(--text);
  }
  .badge {
    margin-left: auto;
    min-width: 18px;
    padding: 0 5px;
    border-radius: 9px;
    background: var(--control-bg, var(--line));
    font-size: var(--text-xs);
    text-align: center;
  }
  .foot {
    margin-top: auto;
    display: grid;
    gap: 1px;
  }
  .who {
    display: flex;
    align-items: center;
    gap: var(--s2);
    height: 28px;
    padding: 0 var(--s2);
    font-size: var(--text-sm);
    color: var(--text-2);
    overflow: hidden;
  }
  .foot-btn {
    justify-content: flex-start;
    gap: var(--s2);
    height: 28px;
    padding: 0 var(--s2);
  }
  .hub {
    min-width: 0;
    max-width: 1200px;
    padding: var(--s3) var(--s5) 64px;
  }
  .head h1 {
    font-size: var(--text-lg, 18px);
    font-weight: 600;
    margin: var(--s2) 0 var(--s3);
  }
  h2 {
    font-size: var(--text-md);
    font-weight: 600;
    margin: var(--s5) 0 var(--s2);
  }
  h3 {
    font-size: var(--text-sm);
    margin: var(--s3) 0 var(--s1);
  }
  .muted,
  .count {
    color: var(--text-3);
    font-weight: 400;
  }
  .count {
    font-size: var(--text-sm);
  }
  .note {
    font-size: var(--text-sm);
    margin: 0 0 var(--s3);
  }
  .daily {
    padding: var(--s2) var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    font-size: var(--text-sm);
  }
  .scroll {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th,
  td {
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--line);
    vertical-align: top;
  }
  th {
    color: var(--text-2);
    font-weight: 500;
  }
  tr.closed {
    color: var(--text-3);
  }
  .chip {
    display: inline-block;
    padding: 0 6px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
  }
  .mono,
  code {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .lanes {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: var(--s3);
  }
  .lane {
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: var(--s2) var(--s3);
    font-size: var(--text-sm);
  }
  .lane p {
    margin: 4px 0;
  }
  .lane strong {
    font-weight: 500;
    color: var(--text-2);
  }
  .rows {
    list-style: none;
    padding: 0;
    margin: 0;
    font-size: var(--text-sm);
    border-top: 1px solid var(--line);
  }
  .rows li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s1) var(--s2);
    padding: var(--s2) 0;
    border-bottom: 1px solid var(--line);
  }
  .assign {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    margin-bottom: var(--s2);
  }
  .assign input,
  .assign select {
    min-height: 32px;
    padding: 0 var(--s2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: var(--text-sm);
    min-width: 0;
  }
  .assign input {
    flex: 2 1 220px;
  }
  .assign select {
    flex: 1 1 140px;
  }
  .error {
    color: var(--critical-ink);
  }
  @media (max-width: 720px) {
    .app {
      grid-template-columns: 1fr;
      grid-template-rows: auto 1fr;
    }
    .side {
      flex-direction: row;
      flex-wrap: wrap;
      align-items: center;
      border-right: 0;
      border-bottom: 1px solid var(--line);
    }
    nav {
      display: flex;
      flex-wrap: wrap;
    }
    .foot {
      display: none;
    }
    .hub {
      padding: var(--s2) var(--s4) 40px;
    }
  }
</style>
