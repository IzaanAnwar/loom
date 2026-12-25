<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { live } from '../../lib/live.svelte';
  import { setTheme, theme, type ThemeMode } from '../../lib/theme.svelte';
  import { density, setDensity } from '../../lib/density.svelte';
  import type { RuntimeSetting, Settings } from '../../lib/types';
  import PageHeader from '../../shell/PageHeader.svelte';
  import PerfPanel from './PerfPanel.svelte';

  /** LOOM-202: the theme, and what loom runs with: its config file and the heavy-run limits, read-only (the owner
   *  changes them in the config). */
  let data = $state<Settings | null>(null);
  let error = $state<string | null>(null);
  onMount(async () => {
    try {
      data = await api.settings();
    } catch (e) {
      error = (e as Error).message;
    }
  });
  let runtime = $state<RuntimeSetting[] | null>(null);
  let edits = $state<Record<string, string>>({});
  onMount(() => void api.runtimeSettings().then((r) => (runtime = r), () => (runtime = [])));
  async function saveSetting(key: string, value: string | null) {
    await live.act(async () => {
      // Who merges changes only once the owner confirmed the exact repos it names.
      const confirmation = await api.settingConfirmation(key, value);
      if (confirmation && !window.confirm(confirmation.words)) return;
      const s = await api.setSetting(key, value, undefined, confirmation ?? undefined);
      runtime = (runtime ?? []).map((x) => (x.key === key ? s : x));
      delete edits[key];
    });
  }
  /** LOOM-632: the team room's switches, each on unless the owner turns it off. */
  const teamFlags = $derived((runtime ?? []).filter((r) => r.kind === 'flag' && r.key.startsWith('team.')));
  const policies = $derived((runtime ?? []).filter((r) => !(r.kind === 'flag' && r.key.startsWith('team.'))));
  const TEAM_NAMES: Record<string, string> = {
    'team.asks': 'Asks from teammates',
    'team.handoffs': 'Hand-overs and assignments',
    'team.secrets': 'Secrets from teammates',
    'team.files': 'Files from teammates',
  };
  let builders = $state<number | null>(null);
  let heavy = $state(0);
  let poolName = $state('');
  let poolSessions = $state('');
  let poolBuilders = $state(4);
  let poolExempt = $state('');
  $effect(() => {
    if (data) {
      builders = data.capacity.builders;
      heavy = data.capacity.heavy;
    }
  });
  const list = (s: string) => s.split(',').map((x) => x.trim()).filter(Boolean);
  async function change(body: Parameters<typeof api.setCapacity>[0]) {
    await live.act(async () => {
      const capacity = await api.setCapacity(body);
      if (data) data = { ...data, capacity };
    });
  }
  const THEMES: { mode: ThemeMode; label: string }[] = [
    { mode: 'system', label: 'Match the system' },
    { mode: 'light', label: 'Light' },
    { mode: 'dark', label: 'Dark' },
  ];
</script>

<main data-page="settings">
  <PageHeader title="Settings" icon="view" />
  <div class="page">
    <section aria-labelledby="theme-h">
      <h2 id="theme-h">Theme</h2>
      <div class="choices" role="radiogroup" aria-labelledby="theme-h">
        {#each THEMES as t (t.mode)}
          <label class="choice" class:on={theme.mode === t.mode}>
            <input type="radio" name="theme" value={t.mode} checked={theme.mode === t.mode} onchange={() => setTheme(t.mode)} />
            {t.label}
          </label>
        {/each}
      </div>
      <p class="muted note">Kept in this browser. The sidebar's theme button and the command menu (<kbd>⌘K</kbd>) switch it too.</p>
    </section>

    <section aria-labelledby="density-h">
      <h2 id="density-h">Density</h2>
      <div class="choices" role="radiogroup" aria-labelledby="density-h">
        {#each [{ mode: 'comfortable', label: 'Comfortable' }, { mode: 'compact', label: 'Compact' }] as const as d (d.mode)}
          <label class="choice" class:on={density.mode === d.mode}>
            <input type="radio" name="density" value={d.mode} checked={density.mode === d.mode} onchange={() => setDensity(d.mode)} />
            {d.label}
          </label>
        {/each}
      </div>
      <p class="muted note">Compact fits more rows in tables and lists. Kept in this browser.</p>
    </section>

    {#if error}
      <p class="error" role="alert">Couldn't load settings: {error}</p>
    {:else if !data}
      <p class="muted">Loading…</p>
    {:else}
      <section aria-labelledby="config-h">
        <h2 id="config-h">Config</h2>
        <dl>
          <dt>In use</dt>
          <dd class="mono" data-config>{data.config}</dd>
          {#if data.user_config}
            <dt>Your file</dt>
            <dd><span class="mono">{data.user_config}</span> <span class="muted">replaces the built-in config when it exists; <code>LOOM_CONFIG</code> wins over both.</span></dd>
          {/if}
          <dt>Version</dt>
          <dd class="mono">loom {data.version}</dd>
        </dl>
      </section>

      <section aria-labelledby="cap-h" data-capacity>
        <h2 id="cap-h">Capacity <span class="muted sub">in force at the next start · every change is recorded</span></h2>
        <form class="limits" onsubmit={(e) => (e.preventDefault(), void change({ builders: builders ?? undefined, heavy }))}>
          <label>Builders at once <input type="number" min="1" max="32" placeholder="machine" bind:value={builders} /> <span class="muted">{data.capacity.builders === null ? 'no ceiling: builders follow the machine' : 'a ceiling on what the machine has room for'}{data.capacity.builders_default === null ? '' : ` · loom.toml sets ${data.capacity.builders_default}`}</span></label>
          <label>Heavy runs at once <input type="number" min="1" max="8" bind:value={heavy} /> <span class="muted">default {data.capacity.heavy_default}</span></label>
          <button class="btn small" type="submit">Save limits</button>
          {#if data.capacity.builders !== null && data.capacity.builders !== data.capacity.builders_default}
            <button class="btn small" type="button" onclick={() => void change({ clear_builders: true })}>Follow the machine</button>
          {/if}
        </form>
        <h3 class="sub-h">Pools <span class="muted sub">sessions on another account count against their own limit</span></h3>
        <ul class="pools">
          {#each Object.entries(data.capacity.pools) as [name, p] (name)}
            <li data-pool={name}>
              <span class="mono">{name}</span>
              <span>{p.sessions.join(', ')} · {p.builders} builders{p.exempt.length ? ` · never queued: ${p.exempt.join(', ')}` : ''}</span>
              <button class="btn ghost small" onclick={() => void change({ remove_pool: name })}>Remove</button>
            </li>
          {:else}
            <li class="muted">No pools: every session shares the builder limit.</li>
          {/each}
        </ul>
        <form class="pool-form" onsubmit={(e) => (e.preventDefault(), void change({ pool: { name: poolName, sessions: list(poolSessions), builders: poolBuilders, exempt: list(poolExempt) } }))}>
          <label>Pool <input bind:value={poolName} placeholder="second-account" /></label>
          <label>Sessions <input bind:value={poolSessions} placeholder="Yuki, Natsu" /></label>
          <label>Builders <input type="number" min="1" max="32" bind:value={poolBuilders} /></label>
          <label>Never queued <input bind:value={poolExempt} placeholder="Natsu" /></label>
          <button class="btn small" type="submit" disabled={!poolName.trim() || !list(poolSessions).length}>Save pool</button>
        </form>
      </section>

      {#if teamFlags.length}
        <section aria-labelledby="team-h" data-team-switches>
          <h2 id="team-h">Team room <span class="muted sub">each on by default · off refuses with a clear message · every change is recorded</span></h2>
          <ul class="switches">
            {#each teamFlags as r (r.key)}
              <li>
                <label class="switch" for="sw-{r.key}">
                  <input
                    id="sw-{r.key}"
                    type="checkbox"
                    role="switch"
                    checked={r.value !== 'off'}
                    aria-checked={r.value !== 'off'}
                    onchange={(e) => saveSetting(r.key, e.currentTarget.checked ? 'on' : 'off')}
                  />
                  <span class="track" aria-hidden="true"></span>
                  <span class="text">
                    <span class="name">{TEAM_NAMES[r.key] ?? r.key}</span>
                    <span class="muted about">{r.about}</span>
                    <code>{r.key}</code>{#if r.from === 'set'}<span class="muted prov"> · set by {r.set_by}</span>{/if}
                  </span>
                </label>
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      <section aria-labelledby="rt-h" data-runtime>
        <h2 id="rt-h">Policies <span class="muted sub">in force at once · each change says who and why</span></h2>
        {#if runtime}
          <ul class="rt">
            {#each policies as r (r.key)}
              <li>
                <label for="rt-{r.key}"><span class="key">{r.about}</span> <code>{r.key}</code></label>
                <span class="val">
                  <input id="rt-{r.key}" value={edits[r.key] ?? r.value} oninput={(e) => (edits[r.key] = e.currentTarget.value)} />
                  {#if edits[r.key] !== undefined && edits[r.key] !== r.value}<button class="btn small" onclick={() => saveSetting(r.key, edits[r.key])}>Save</button>{/if}
                  {#if r.from === 'set'}<button class="btn small ghost" onclick={() => saveSetting(r.key, null)}>Back to {r.default}</button>{/if}
                </span>
                <span class="muted prov">{r.from === 'set' ? `set by ${r.set_by}${r.why ? `: ${r.why}` : ''}` : 'default'}</span>
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <section aria-labelledby="guard-h">
        <h2 id="guard-h">Heavy-run limits <span class="muted sub">read-only · <code>[guard]</code></span></h2>
        <p class="muted note">A <code>loom lock run heavy</code> waits while the machine is past one of these, up to {data.guard.wait}.</p>
        <dl data-guard>
          <dt>Free memory</dt>
          <dd>at least {data.guard.min_free_memory_pct}%</dd>
          <dt>Swap used</dt>
          <dd>at most {data.guard.max_swap_gb} GB</dd>
          <dt>Free disk</dt>
          <dd>at least {data.guard.min_disk_gb} GB</dd>
          <dt>1-min load</dt>
          <dd>at most {data.guard.max_load_1m}</dd>
        </dl>
      </section>
    {/if}
    <PerfPanel />
  </div>
</main>

<style>
  .page {
    max-width: 720px;
    padding: var(--s3) var(--s5) 48px;
  }
  section {
    margin-bottom: var(--s6);
  }
  h2 {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: baseline;
    margin: 0 0 var(--s2);
    font-size: var(--text-md);
    font-weight: 600;
  }
  .sub {
    font-weight: 400;
    font-size: var(--text-sm);
  }
  .choices {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
  }
  .choice {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
    min-height: 44px;
    padding: 0 var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .choice.on {
    border-color: var(--text-2);
    font-weight: 600;
  }
  dl {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: var(--s2) var(--s4);
    margin: 0;
    font-size: var(--text-sm);
  }
  dt {
    color: var(--text-2);
  }
  dd {
    margin: 0;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .limits,
  .pool-form {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    align-items: end;
    font-size: var(--text-sm);
  }
  .limits label,
  .pool-form label {
    display: grid;
    gap: var(--s1);
    color: var(--text-2);
  }
  .limits input,
  .pool-form input {
    min-height: 36px;
    padding: 0 var(--s2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    min-width: 0;
  }
  .limits input[type='number'],
  .pool-form input[type='number'] {
    width: 72px;
  }
  .sub-h {
    margin: var(--s4) 0 var(--s2);
    font-size: var(--text-sm);
    font-weight: 600;
  }
  .pools {
    list-style: none;
    margin: 0 0 var(--s3);
    padding: 0;
    border-top: 1px solid var(--line);
  }
  .pools li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s3);
    align-items: center;
    padding: var(--s2) 0;
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  .note {
    margin: var(--s2) 0;
    font-size: var(--text-sm);
  }
  .muted {
    color: var(--text-3);
  }
  code,
  kbd {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .error {
    color: var(--critical-ink);
  }
  @media (max-width: 600px) {
    .page {
      padding: var(--s2) var(--s4) 40px;
    }
    dl {
      grid-template-columns: minmax(0, 1fr);
      gap: 2px;
    }
    dd {
      margin-bottom: var(--s2);
    }
  }
  .switches {
    list-style: none;
    margin: 0;
    padding: 0;
    border-top: 1px solid var(--line);
  }
  .switches li {
    border-bottom: 1px solid var(--line);
  }
  .switch {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--s3);
    align-items: start;
    padding: var(--s3) 0;
    cursor: pointer;
    font-size: var(--text-sm);
  }
  .switch input {
    position: absolute;
    opacity: 0;
    width: 1px;
    height: 1px;
  }
  .track {
    position: relative;
    width: 32px;
    height: 18px;
    margin-top: 2px;
    border-radius: 9px;
    background: var(--line);
    transition: background 120ms ease;
  }
  .track::after {
    content: '';
    position: absolute;
    top: 2px;
    left: 2px;
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: var(--surface);
    transition: transform 120ms ease;
  }
  .switch input:checked + .track {
    background: var(--text-2);
  }
  .switch input:checked + .track::after {
    transform: translateX(14px);
  }
  .switch input:focus-visible + .track {
    outline: 2px solid var(--text-2);
    outline-offset: 2px;
  }
  .switch .text {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .switch .name {
    font-weight: 600;
  }
  .switch .about {
    overflow-wrap: anywhere;
  }
  @media (prefers-reduced-motion: reduce) {
    .track,
    .track::after {
      transition: none;
    }
  }
  .rt {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 10px;
  }
  .rt li {
    display: grid;
    gap: 4px;
    min-width: 0;
  }
  .rt .val {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .rt input {
    min-width: 0;
    max-width: 320px;
    flex: 1;
  }
  .rt code,
  .prov {
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
</style>
