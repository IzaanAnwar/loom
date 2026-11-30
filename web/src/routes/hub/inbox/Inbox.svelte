<script lang="ts">
  import { hub, type AuditRow } from '../hub.svelte';
  import PageHeader from '../../../shell/PageHeader.svelte';
  import Icon from '../../../lib/icons/Icon.svelte';

  /** Secrets and files sent to me or by me: labels and states only, never a value. */

  type State = { word: string; tone: 'ok' | 'active' | 'warning' | '' };
  const stateOf = (r: AuditRow): State =>
    r.taken_at
      ? { word: `Opened ${when(r.taken_at)}`, tone: 'ok' }
      : r.withdrawn_at
        ? { word: 'Withdrawn by its sender', tone: '' }
        : r.expired_at
          ? { word: 'Expired unopened', tone: 'warning' }
          : { word: 'Waiting', tone: 'active' };

  const when = (ts: string): string =>
    new Date(ts).toLocaleString('en', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false });
  const size = (n: number): string => (n >= 1_048_576 ? `${(n / 1_048_576).toFixed(1)} MB` : n >= 1024 ? `${Math.round(n / 1024)} KB` : `${n} B`);
  const isWaiting = (r: AuditRow): boolean => !r.taken_at && !r.withdrawn_at && !r.expired_at;

  const rows = $derived([...hub.audit].sort((a, b) => Date.parse(b.sent_at) - Date.parse(a.sent_at)));
  const forMe = $derived(rows.filter((r) => isWaiting(r) && r.to_person === hub.me?.id).length);
</script>

<div class="page" data-page="hub-inbox" data-hub-inbox>
  <PageHeader title="Inbox" icon="inbox" sub="secrets and files, labels only" />

  <div class="body">
    <p class="note">
      <Icon name="shield" size={14} />
      <span>
        End-to-end encrypted between laptops: the hub keeps only ciphertext, deletes it once opened or after 24 hours, and never
        sees a value. Open what was sent to you on your laptop with <code>loom room secret list</code>, or on your laptop board's
        Team page.
      </span>
    </p>

    {#if hub.error && !rows.length}
      <div class="problem" role="alert">
        <p>Couldn't load the inbox: {hub.error}</p>
        <button class="btn small" onclick={() => void hub.load()}>Try again</button>
      </div>
    {:else if !rows.length && !hub.auditLoaded}
      <div aria-busy="true" aria-label="Loading the inbox">
        {#each [0, 1, 2] as i (i)}<div class="skeleton" style:height="20px" style:margin="8px 0"></div>{/each}
      </div>
    {:else if rows.length}
      <section aria-labelledby="sent-h">
        <header>
          <h2 id="sent-h" class="section-title">Sent to you or by you <span class="count">{rows.length}</span></h2>
          {#if forMe}<span class="chip active">{forMe} waiting for you to open</span>{/if}
        </header>
        <ul class="rows">
          {#each rows as r (r.send_id)}
            {@const s = stateOf(r)}
            {@const mine = r.from_person === hub.me?.id}
            <li class="row" data-send={r.send_id} data-state={s.word}>
              <span class="kind" title={r.kind}><Icon name={r.kind === 'secret' ? 'shield' : 'doc'} size={14} label={r.kind} /></span>
              <span class="label">{r.label}</span>
              <span class="dir">{mine ? `To ${hub.name(r.to_person)}` : `From ${hub.name(r.from_person)}`}</span>
              <span class="size">{r.kind === 'secret' ? '' : size(r.size)}</span>
              <time class="sent" datetime={r.sent_at} title="Sent {r.sent_at}">{when(r.sent_at)}</time>
              <span class="state"><span class="chip {s.tone}">{s.word}</span></span>
            </li>
          {/each}
        </ul>
      </section>
    {:else}
      <div class="empty" data-empty>
        <h2>Nothing sent to you or by you yet</h2>
        <p>Send a secret or a file to a teammate from your laptop. It shows up here, label only, until it is opened or expires.</p>
        <pre><code>loom room secret send --to &lt;person&gt; "what it is"
loom room file send --to &lt;person&gt; ./file --label "what it is"</code></pre>
      </div>
    {/if}
  </div>
</div>

<style>
  .body {
    display: grid;
    gap: var(--s4);
    max-width: 1080px;
    padding: var(--s4) var(--s6) var(--s6);
    min-width: 0;
  }
  .note {
    display: flex;
    gap: var(--s2);
    align-items: baseline;
    margin: 0;
    max-width: 72ch;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .note :global(.icon) {
    flex: none;
    position: relative;
    top: 2px;
  }
  section {
    display: grid;
    gap: var(--s1);
    min-width: 0;
  }
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s2);
    padding-bottom: var(--s1);
    border-bottom: 1px solid var(--line);
  }
  header .chip {
    margin-left: auto;
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .row {
    display: grid;
    grid-template-columns: 20px minmax(0, 1fr) minmax(0, 160px) 64px 96px 200px;
    align-items: baseline;
    gap: var(--s3);
    min-height: var(--row);
    padding: 6px var(--s2);
    font-size: var(--text-sm);
  }
  .row + .row {
    border-top: 1px solid var(--line);
  }
  .kind {
    color: var(--text-2);
    position: relative;
    top: 2px;
  }
  .label {
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .dir {
    color: var(--text-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .size,
  .sent {
    color: var(--text-2);
    text-align: right;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .state {
    display: flex;
    justify-content: flex-end;
  }
  .empty {
    display: grid;
    justify-items: start;
    gap: var(--s2);
    max-width: 560px;
    padding: var(--s4) 0;
  }
  .empty h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .empty p {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  pre {
    max-width: 100%;
    margin: 0;
    padding: var(--s2) var(--s3);
    overflow-x: auto;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-sunken);
    font-size: var(--text-sm);
  }
  .problem {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s3);
    margin: 0;
    padding: var(--s2) var(--s3);
    border-radius: var(--radius);
    font-size: var(--text-sm);
    color: var(--critical-ink);
    background: var(--critical-soft);
  }
  .problem p {
    margin: 0;
  }
  @media (max-width: 860px) {
    .row {
      grid-template-columns: 20px minmax(0, 1fr) auto;
      row-gap: 2px;
    }
    .dir,
    .size,
    .sent {
      grid-column: 2 / -1;
      text-align: left;
    }
    .size:empty {
      display: none;
    }
    .state {
      grid-column: 3;
      grid-row: 1;
    }
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s5);
    }
  }
</style>
