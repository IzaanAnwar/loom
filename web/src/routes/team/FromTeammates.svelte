<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { clock } from '../../lib/clock.svelte';
  import { ago } from '../../lib/format';
  import type { OpenedSecret, TeammateSend } from '../../lib/types';
  import Icon from '../../lib/icons/Icon.svelte';

  /** CER-632: secrets and files teammates sent you, end-to-end encrypted. Each opens once: the hub deletes every copy
   *  as it hands one out, and nothing of the value is kept here or given to an agent. */
  let sends = $state<TeammateSend[]>([]);
  let shown = $state<OpenedSecret | null>(null);
  let error = $state<string | null>(null);
  let busy = $state<string | null>(null);
  let copied = $state(false);

  async function load() {
    try {
      sends = await api.teammateSends();
    } catch {
      sends = [];
    }
  }
  onMount(() => void load());

  async function open(s: TeammateSend) {
    busy = s.id;
    error = null;
    try {
      if (s.kind === 'secret') {
        shown = await api.openSecret(s.id);
        copied = false;
      } else {
        const blob = await api.openFile(s.id);
        const a = document.createElement('a');
        a.href = URL.createObjectURL(blob);
        a.download = s.name ?? `${s.id}.bin`;
        a.click();
        setTimeout(() => URL.revokeObjectURL(a.href), 1000);
      }
    } catch (e) {
      error = (e as Error).message;
    } finally {
      busy = null;
      await load();
    }
  }

  async function copy() {
    if (!shown) return;
    await navigator.clipboard.writeText(shown.value);
    copied = true;
  }

  const size = (n: number) => (n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1048576).toFixed(1)} MB`);
</script>

{#if sends.length || shown || error}
  <section class="sends" aria-labelledby="sends-h" data-teammate-sends>
    <h2 id="sends-h" class="section-title">From teammates <span class="muted">end-to-end encrypted · each opens once</span></h2>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if shown}
      <div class="shown" role="status" data-shown-secret>
        <p><strong>{shown.label}</strong> <span class="muted">from {shown.from} · shown once, the hub no longer has it</span></p>
        <div class="value">
          <code>{shown.value}</code>
          <button class="btn small" onclick={copy}>{copied ? 'Copied' : 'Copy'}</button>
          <button class="btn ghost small" onclick={() => (shown = null)}>Hide</button>
        </div>
        <p class="muted note">To give it to a session: <code>loom room secret --for &lt;session&gt; "{shown.label}"</code>, then paste it there yourself.</p>
      </div>
    {/if}
    <ul>
      {#each sends as s (s.id)}
        <li data-send={s.id}>
          <Icon name={s.kind === 'secret' ? 'shield' : 'doc'} size={13} />
          <span class="label"><strong>{s.label}</strong>{#if s.name && s.name !== s.label}{' '}<span class="mono muted">{s.name}</span>{/if}</span>
          <span class="muted">{s.kind} from {s.from} · {size(s.size)} · {ago(s.at, clock.now)}</span>
          <button class="btn small" disabled={busy === s.id} onclick={() => open(s)}>{s.kind === 'secret' ? 'Show once' : 'Download once'}</button>
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  .sends {
    margin-bottom: var(--s5);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border-top: 1px solid var(--line);
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s1) var(--s3);
    padding: var(--s2) 0;
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .label {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  li .btn {
    margin-left: auto;
  }
  .shown {
    padding: var(--s3);
    margin-bottom: var(--s3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    font-size: var(--text-sm);
  }
  .shown p {
    margin: 0 0 var(--s2);
  }
  .value {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: center;
  }
  .value code {
    flex: 1 1 200px;
    min-width: 0;
    padding: var(--s1) var(--s2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    font-family: var(--mono);
    overflow-wrap: anywhere;
    user-select: all;
  }
  .note {
    margin: var(--s2) 0 0;
  }
  .muted {
    color: var(--text-3);
    font-weight: 400;
  }
  .mono,
  code {
    font-family: var(--mono);
    font-size: var(--text-xs);
  }
  .error {
    color: var(--critical-ink);
  }
</style>
