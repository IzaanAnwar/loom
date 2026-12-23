<script lang="ts">
  import PageHeader from '../../shell/PageHeader.svelte';
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { clock } from '../../lib/clock.svelte';
  import { agoText, clockTime, prName, safeUrl } from '../../lib/format';
  import { link, sessionPath, workPath } from '../../lib/router.svelte';
  import { throttle } from '../../lib/throttle';
  import type { ReleaseRow, ReleasesView, ServiceStatus } from '../../lib/types';
  import StatusIcon from '../../lib/icons/StatusIcon.svelte';
  import SyncedAt from '../shared/SyncedAt.svelte';

  let view = $state<ReleasesView | null>(null);
  let error = $state<string | null>(null);
  let req = 0;

  async function load() {
    const mine = ++req;
    try {
      const v = await api.releases();
      if (mine !== req) return;
      view = v;
      error = null;
    } catch (e) {
      if (mine === req) error = (e as Error).message;
    }
  }
  const later = throttle(() => void load(), 500);

  onMount(() => void load());

  $effect(() => {
    const t = live.lastEvent?.type;
    if (t?.startsWith('release.') || t?.startsWith('pr.') || t?.startsWith('lock.')) later();
  });

  /** Released services first, then the ones loom has no prod tag for. */
  const services = $derived([...(view?.services ?? [])].sort((a, b) => Number(!a.tag) - Number(!b.tag) || a.key.localeCompare(b.key)));
  const leaseOf = (key: string) => view?.leases.find((l) => l.service === key);
  const pending = $derived(services.filter((s) => Object.keys(s.merged_since).length));

  /** Release-flow branches first; anything else (main, older rows without a base) after. */
  const FLOW = ['release', 'patch-release'];
  const BRANCH_LABEL: Record<string, string> = { release: 'On release', 'patch-release': 'On patch-release', unknown: 'Base not synced yet' };
  const branches = (s: ServiceStatus) =>
    Object.entries(s.merged_since).sort(([a], [b]) => (FLOW.indexOf(a) + 1 || 99) - (FLOW.indexOf(b) + 1 || 99) || a.localeCompare(b));
  const count = (s: ServiceStatus, base: string) => s.merged_since[base]?.length ?? 0;
  /** LOOM-224: each released service's way back, from the newest release that tagged it. */
  const rollbacks = $derived(
    services.flatMap((s) => {
      const r = view?.releases.find((x) => x.tags[s.key]);
      const b = r?.rollback?.[s.key];
      return r && s.tag ? [{ key: s.key, tag: s.tag, release: r.id, prev: b?.prev ?? s.before, steps: b?.steps ?? [] }] : [];
    }),
  );
  const unverified = $derived(view?.releases.filter((r) => r.checks_missing) ?? []);
  /** D-642: its own checks, a later release's that cover it, overdue (12h), or not yet run. */
  const checks = (r: ReleaseRow | undefined) =>
    !r ? null
    : r.verified_at ? { tone: 'ok', text: 'verified' }
    : r.checked ? { tone: 'ok', text: 'covered by a later check' }
    : r.checks_missing ? { tone: 'warning', text: 'prod checks missing' }
    : { tone: 'warning', text: 'not verified' };
  const others = (s: ServiceStatus) =>
    Object.entries(s.merged_since).reduce((n, [b, prs]) => (FLOW.includes(b) ? n : n + prs.length), 0);
</script>

<main data-page="releases">
  <PageHeader title="Releases" icon="release">{#if view}<SyncedAt at={view.synced_at} />{/if}</PageHeader>
  <div class="page">
  <p class="muted lead">What runs in prod per service, what merged since, and the work each release shipped. Read-only: the sync records a release once a new tag's prod deploy passes, and <code>loom release record</code> writes one by hand. A prod tag is cut under its release lease: <code>loom lock run release:&lt;service&gt; -- &lt;cmd&gt;</code>.</p>

  {#if view}
    {#if unverified.length}
      <p class="nag" role="status" data-unverified={unverified.length}>
        <span class="chip warning">prod checks missing</span> <strong>{unverified.length} of {view.releases.length} releases have no prod checks after 12 hours.</strong>
        After the prod checks, fill <code>templates/release.md</code> and run <code>loom release verify {unverified[0].id} -f release.md</code>{unverified.length > 1 ? ' for each' : ''}.
      </p>
    {/if}
    <section aria-labelledby="prod-h">
      <h2 id="prod-h">Services</h2>
      <table class="services">
        <thead><tr><th>Service</th><th>In prod</th><th>Released</th><th>Verified</th><th>Before</th><th>On release</th><th>On patch-release</th><th>Other</th></tr></thead>
        <tbody>
          {#each services as s (s.key)}
            <tr data-service={s.key} class:none={!s.tag}>
              <td class="strong" title={s.repo ?? ''}>
                {s.key}
                {#if leaseOf(s.key)}
                  {@const l = leaseOf(s.key)!}
                  <a class="chip warning lease" href={l.session_id ? sessionPath(l.session_id) : undefined} onclick={link}
                    title="release:{s.key} is held{l.command ? `: ${l.command}` : ''}">releasing · {l.session_name ?? l.session_id?.slice(0, 8) ?? `pid ${l.pid}`}</a
                  >
                {/if}
              </td>
              {#if s.tag && s.recorded_at}
                <td class="mono">{s.tag}</td>
                <td title={s.recorded_at}>{agoText(s.recorded_at, clock.now)} <span class="muted">· {s.release_id}</span></td>
                <td>
                  {#if s.verified_at}
                    <span class="chip ok" title={s.verified_at}>verified</span>
                  {:else if checks(view.releases.find((r) => r.id === s.release_id))}
                    {@const c = checks(view.releases.find((r) => r.id === s.release_id))!}
                    <span class="chip {c.tone}">{c.text}</span>
                  {:else}
                    <span class="chip warning">not verified</span>
                  {/if}
                </td>
                <td class="mono muted">{s.before ?? '—'}</td>
              {:else if s.installed}
                <td class="mono" colspan="4">installed {s.installed.sha.slice(0, 10)} <span class="muted">· {agoText(s.installed.at, clock.now)}</span></td>
              {:else}
                <td class="muted" colspan="4">no release recorded</td>
              {/if}
              {#each [count(s, 'release'), count(s, 'patch-release'), others(s)] as n, i (i)}
                <td data-col={['release', 'patch-release', 'other'][i]}>
                  {#if n}<a href="#merged-{s.key}">{n} PR{n === 1 ? '' : 's'}</a>{:else}<span class="muted">—</span>{/if}
                </td>
              {/each}
            </tr>
          {:else}
            <tr><td class="muted" colspan="8">No services in loom.toml [gh.repos] and no release recorded.</td></tr>
          {/each}
        </tbody>
      </table>
    </section>

    <section aria-labelledby="rollback-h">
      <h2 id="rollback-h">Rollback</h2>
      <p class="muted note">The way back to the tag each service replaced, recorded with its release. loom never runs these; a person does, with the owner's go for prod.</p>
      <ul class="plain rollbacks">
        {#each rollbacks as b (b.key)}
          <li data-rollback={b.key}>
            <details>
              <summary><span class="strong">{b.key}</span> <span class="mono">{b.tag}</span> → <span class="mono">{b.prev ?? '?'}</span>
                <span class="muted">· {b.steps.length ? `${b.steps.length} step${b.steps.length === 1 ? '' : 's'} · ${b.release}` : `no steps recorded · add [rollback] ${b.key} to loom.toml`}</span></summary>
              {#if b.steps.length}<ol>{#each b.steps as step, i (i)}<li>{step}</li>{/each}</ol>{/if}
            </details>
          </li>
        {:else}
          <li class="muted">No release recorded yet.</li>
        {/each}
      </ul>
    </section>

    <section aria-labelledby="merged-h">
      <h2 id="merged-h">Merged since prod</h2>
      {#each pending as s (s.key)}
        <div class="repo" id="merged-{s.key}" data-merged={s.key}>
          <h3>
            {s.key} <span class="muted">since {s.release_id ? `${s.release_id}, ${clockTime(s.recorded_at!)}` : 'loom started syncing'}</span>
          </h3>
          {#each branches(s) as [base, prs] (base)}
            <h4 data-branch={base}>{BRANCH_LABEL[base] ?? `Merged to ${base}`} <span class="muted">{prs.length}</span></h4>
            <ul class="plain" data-branch-list={base}>
              {#each prs as p (p.url)}
                <li>
                  <a class="mono" href={safeUrl(p.url)} target="_blank" rel="noopener noreferrer">{prName(p.url)}</a>
                  <span class="title">{p.title ?? p.branch ?? ''}</span>
                  {#if p.work_id}<a class="mono work" href={workPath(p.work_id)} onclick={link}>{p.work_id}</a>{/if}
                  <span class="muted when" title={p.merged_at ?? ''}>{p.merged_at ? `merged ${agoText(p.merged_at, clock.now)}` : ''}</span>
                </li>
              {/each}
            </ul>
          {/each}
        </div>
      {:else}
        <p class="muted empty">Nothing merged since each service's last release.</p>
      {/each}
    </section>

    <section aria-labelledby="history-h">
      <h2 id="history-h">History <span class="muted sub">{view.releases.length}</span></h2>
      {#each view.releases as r (r.id)}
        <article class="release" data-release={r.id}>
          <header>
            <strong class="mono">{r.id}</strong>
            {#each Object.entries(r.tags) as [k, t] (k)}<span class="tag"><span class="muted">{k}</span> <span class="mono">{t}</span></span>{/each}
            <span class="spacer"></span>
            {#if r.detected}<span class="chip" title="Recorded by the sync when the tag's prod deploy passed">detected</span>{/if}
            <span class="chip {checks(r)!.tone}" title={r.verified_at ? r.verified_at : `loom release verify ${r.id} -f release.md`}>{checks(r)!.text}</span>
            <span class="muted" title={r.recorded_at}>{agoText(r.recorded_at, clock.now)}</span>
          </header>
          {#if r.work.length}
            <ul class="plain shipped">
              {#each r.work as w (w.id)}
                <li>
                  <a href={workPath(w.id)} onclick={link}><StatusIcon state={w.state} /><span class="mono">{w.id}</span> {w.title}</a>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="muted empty">No work items linked from its commits.</p>
          {/if}
          {#if r.rollback && Object.keys(r.rollback).length}
            <p class="muted rollback">Rollback: {Object.entries(r.rollback).map(([k, b]) => `${k} back to ${b.prev}, ${b.steps.length} step${b.steps.length === 1 ? '' : 's'}`).join(' · ')}</p>
          {/if}
        </article>
      {:else}
        <p class="muted empty">Releases appear here once <code>loom release record --tag app=…</code> runs after a prod deploy.</p>
      {/each}
    </section>
  {:else if error}
    <p class="missing" role="alert">Releases: {error}</p>
  {:else}
    <div class="skeleton" aria-busy="true" aria-label="Loading releases"></div>
  {/if}
  </div>
</main>

<style>
  .rollback {
    margin-top: var(--s2);
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .nag {
    margin: 0;
    padding: var(--s2) var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  .rollbacks > li {
    padding: var(--s2) 0;
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .rollbacks summary {
    cursor: pointer;
    overflow-wrap: anywhere;
  }
  .rollbacks ol {
    margin: var(--s2) 0 0;
    padding-left: 20px;
  }
  .rollbacks ol li {
    overflow-wrap: anywhere;
  }
  .note {
    margin: 0 0 var(--s2);
    font-size: var(--text-sm);
  }
  .page {
    max-width: 960px;
    padding: 16px 24px 48px;
    display: grid;
    gap: 20px;
    grid-template-columns: minmax(0, 1fr);
  }
  .lead {
    margin: -12px 0 0;
    font-size: var(--text-md);
  }
  .spacer {
    flex: 1;
  }
  h2 {
    display: flex;
    align-items: baseline;
    gap: 8px;
    margin: 0 0 8px;
    font-size: var(--text-md);
    font-weight: 600;
  }
  h3 {
    margin: 0 0 2px;
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .sub {
    font-size: var(--text-sm);
    font-weight: 500;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th {
    text-align: left;
    font-weight: 600;
    color: var(--muted);
    padding: 4px 12px 4px 0;
    border-bottom: 1px solid var(--divider);
  }
  td {
    padding: 6px 12px 6px 0;
    border-bottom: 1px solid var(--divider);
    vertical-align: middle;
  }
  .strong {
    font-weight: 600;
  }
  tr.none td {
    color: var(--muted);
  }
  .plain {
    margin: 0;
    padding: 0;
    list-style: none;
    display: grid;
    gap: 2px;
    font-size: var(--text-sm);
  }
  .plain li {
    display: flex;
    gap: 8px;
    align-items: baseline;
    min-width: 0;
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .work {
    color: var(--muted);
  }
  .when {
    white-space: nowrap;
  }
  .repo + .repo {
    margin-top: 8px;
  }
  h4 {
    margin: 6px 0 2px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--muted);
  }
  .release {
    padding: 8px 0;
    border-top: 1px solid var(--divider);
  }
  .release header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    font-size: var(--text-sm);
    margin-bottom: 4px;
  }
  .tag {
    padding: 0 6px;
    border: 1px solid var(--divider);
    border-radius: 6px;
    font-size: var(--text-xs);
  }
  .shipped a {
    display: inline-flex;
    gap: 6px;
    align-items: center;
    color: inherit;
  }
  .shipped a:hover {
    color: var(--primary);
    text-decoration: none;
  }
  .empty {
    margin: 0;
    font-size: var(--text-sm);
  }
  .missing {
    margin: 0;
    padding: 8px 12px;
    border-radius: var(--radius);
    color: var(--critical-ink);
    background: var(--critical-soft);
  }
  .skeleton {
    height: 160px;
    border-radius: var(--radius);
    background: var(--control-bg);
  }
  @media (max-width: 640px) {
    .page {
      padding: 16px 16px 32px;
    }
    .services {
      display: block;
      overflow-x: auto;
    }
    .plain li {
      flex-wrap: wrap;
    }
  }
  .lease {
    margin-left: var(--s2);
    font-weight: 500;
  }
</style>
