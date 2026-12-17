<script lang="ts">
  import { hub, hubApi, type Token, day } from '../hub.svelte';
  import PageHeader from '../../../shell/PageHeader.svelte';
  import Icon from '../../../lib/icons/Icon.svelte';

  /** Setup for the hub: laptop tokens, what leaves a laptop, and how to keep work private. */

  const origin = location.origin;
  const setupLink = `${location.origin}${location.pathname}#settings`;
  const PRIVATE_TOML = `[link.private]
repos = ["tools"]    # repo name or owner/name
areas = ["internal"] # an area and everything under it`;

  const SENT: { what: string; fields: string }[] = [
    { what: 'Items under a card', fields: 'ID, repo, stage and since when, PR links, whether prod checks pass. Never the title.' },
    { what: 'Items under no card (other work)', fields: "The top item's title (credentials masked), repo and stage." },
    { what: 'PRs, mistakes, flaky tests, prod releases', fields: 'The PR link, review rounds, revert or not; escaped or caught; the repo; the tag.' },
    {
      what: 'Owner questions',
      fields: "The short question (masked, at most 300 characters), its repo, when it was asked and answered; for a no on a gate or approval, the reason. Never an answer's value.",
    },
    { what: 'Per card, as the laptop sees it now', fields: 'The finish range with its sample size, waits on teammates and outside, its PRs and their CI while open.' },
    { what: 'Per laptop', fields: 'Live agent sessions and reviews owed.' },
    { what: 'Per repo', fields: "The newest merge's CI on its target branch, the oldest run still queued or running, a merge that went red after it." },
    { what: 'Per day and model', fields: 'Tokens and an estimated cost at list prices.' },
  ];
  const NEVER = [
    'Code, chats and transcripts',
    'Prompts and commands',
    "The titles of agents' items under a card",
    "The value of an owner's answer",
    'Anything in a private repo or area (below)',
    'Secrets and files: end-to-end encrypted, the hub holds only ciphertext it cannot open',
  ];

  let creating = $state(false);
  let tokenName = $state('');
  let formError = $state<string | null>(null);
  let busy = $state(false);
  let shown = $state<string | null>(null);
  let confirmId = $state<string | null>(null);
  let revoking = $state(false);
  let rowError = $state<string | null>(null);
  let copied = $state<string | null>(null);

  const joinCommand = `loom link join ${origin}`;
  const tokens = $derived(
    [...hub.tokens].sort((a, b) => Number(!!a.revoked_at) - Number(!!b.revoked_at) || Date.parse(b.created_at) - Date.parse(a.created_at)),
  );
  const date = (ts: string): string => day(ts);
  const used = (t: Token): string => (t.revoked_at ? `Revoked ${date(t.revoked_at)}` : t.last_used_at ? `Used ${date(t.last_used_at)}` : 'Not used yet');

  async function copy(key: string, text: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(text);
      copied = key;
      setTimeout(() => {
        if (copied === key) copied = null;
      }, 1500);
    } catch {
      copied = `${key}:failed`;
    }
  }

  async function create(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    const name = tokenName.trim();
    if (!name) {
      formError = "Name the token, such as the laptop's name.";
      return;
    }
    busy = true;
    formError = null;
    try {
      shown = (await hubApi.newToken(name)).token;
      creating = false;
      tokenName = '';
      await hub.load();
    } catch (err) {
      formError = `Couldn't make the token: ${(err as Error).message}`;
    } finally {
      busy = false;
    }
  }

  async function revoke(id: string): Promise<void> {
    revoking = true;
    rowError = null;
    try {
      await hubApi.revokeToken(id);
      confirmId = null;
      await hub.load();
    } catch (err) {
      rowError = `Couldn't revoke the token: ${(err as Error).message}`;
    } finally {
      revoking = false;
    }
  }

  const focus = (node: HTMLElement): void => node.focus();
</script>

{#snippet copyButton(key: string, text: string, label: string)}
  <button class="btn small" onclick={() => void copy(key, text)} aria-live="polite">
    <Icon name={copied === key ? 'check' : 'link'} size={13} />{copied === key ? 'Copied' : label}
  </button>
  {#if copied === `${key}:failed`}<span class="faint small">Couldn't copy: select the text instead.</span>{/if}
{/snippet}

<div class="page" data-page="hub-settings">
  <PageHeader title="Settings" icon="link" />

  <div class="body">
    <section aria-labelledby="tokens-h" data-tokens>
      <header>
        <h2 id="tokens-h">Laptop tokens</h2>
        {#if !creating && !shown}
          <button class="btn small primary" onclick={() => ((creating = true), (formError = null))}><Icon name="plus" size={13} />New laptop token</button>
        {/if}
      </header>
      <p class="lead">
        One token per laptop. A teammate signs in here, makes a token and runs the command it shows on their laptop.
      </p>
      <div class="share">
        <span class="mono">{setupLink}</span>
        {@render copyButton('setup', setupLink, 'Copy setup link')}
      </div>

      {#if creating}
        <form class="new" onsubmit={create} novalidate>
          <label class="field">
            Laptop name
            <input bind:value={tokenName} use:focus maxlength="80" placeholder="Work laptop" aria-invalid={!!formError} aria-describedby={formError ? 'token-err' : undefined} />
          </label>
          <div class="actions">
            <button class="btn primary" type="submit" disabled={busy}>{busy ? 'Making token…' : 'Make token'}</button>
            <button class="btn ghost" type="button" onclick={() => ((creating = false), (formError = null))}>Cancel</button>
          </div>
          {#if formError}<p class="error" id="token-err" role="alert">{formError}</p>{/if}
        </form>
      {/if}

      {#if shown}
        <div class="once" role="status" data-new-token>
          <p><strong>Copy the token now: it is shown once.</strong> Run the command in a terminal on the laptop and paste the token when it asks.</p>
          <pre><code>{joinCommand}</code></pre>
          <pre><code>{shown}</code></pre>
          <div class="actions">
            {@render copyButton('join', joinCommand, 'Copy command')}
            {@render copyButton('token', shown, 'Copy token')}
            <button class="btn small ghost" onclick={() => (shown = null)}>Done</button>
          </div>
        </div>
      {/if}

      {#if tokens.length}
        <ul class="rows">
          {#each tokens as t (t.id)}
            <li class="row" class:revoked={!!t.revoked_at} data-token={t.id}>
              <Icon name="link" size={14} />
              <span class="name">{t.name}</span>
              <span class="when">Made {date(t.created_at)}</span>
              <span class="when">{used(t)}</span>
              <span class="act">
                {#if !t.revoked_at && confirmId !== t.id}
                  <button class="btn small ghost danger" onclick={() => ((confirmId = t.id), (rowError = null))}>Revoke</button>
                {/if}
              </span>
              {#if confirmId === t.id}
                <div class="confirm" role="group" aria-label="Revoke {t.name}">
                  <span>Revoke {t.name}? That laptop stops syncing until it joins again with a new token.</span>
                  <button class="btn small" use:focus onclick={() => (confirmId = null)}>Keep token</button>
                  <button class="btn small danger" disabled={revoking} onclick={() => void revoke(t.id)}>{revoking ? 'Revoking…' : 'Revoke token'}</button>
                  {#if rowError}<p class="error" role="alert">{rowError}</p>{/if}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
      {:else if !creating && !shown}
        <p class="quiet">No laptop is linked with your account yet. Make a token, then run the command it shows on your laptop.</p>
      {/if}
    </section>

    <section aria-labelledby="leaves-h" data-leaves>
      <header><h2 id="leaves-h">What leaves a laptop</h2></header>
      <p class="lead">Each laptop stays the source of truth and sends only shared facts. On each pass it sends:</p>
      <dl class="sent">
        {#each SENT as s (s.what)}
          <div><dt>{s.what}</dt><dd>{s.fields}</dd></div>
        {/each}
      </dl>
      <h3 class="section-title">Never sent</h3>
      <ul class="never">
        {#each NEVER as n (n)}<li><Icon name="block" size={13} />{n}</li>{/each}
      </ul>
    </section>

    <section aria-labelledby="private-h" data-private>
      <header><h2 id="private-h">Keeping work private</h2></header>
      <p class="lead">
        Set on each laptop, not here. Add this to <code>loom.toml</code> on the laptop. Anything in those repos or areas, or
        under an item that is, never leaves the laptop.
      </p>
      <pre><code>{PRIVATE_TOML}</code></pre>
      <div class="actions">{@render copyButton('private', PRIVATE_TOML, 'Copy config')}</div>
    </section>
  </div>
</div>

<style>
  .body {
    display: grid;
    gap: var(--s6);
    max-width: 780px;
    padding: var(--s4) var(--s6) var(--s6);
    min-width: 0;
  }
  section {
    display: grid;
    gap: var(--s3);
    min-width: 0;
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 28px;
    padding-bottom: var(--s1);
    border-bottom: 1px solid var(--line);
  }
  header .btn {
    margin-left: auto;
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .lead {
    margin: 0;
    max-width: 68ch;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .share {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
    min-width: 0;
  }
  .share .mono {
    min-width: 0;
    overflow-wrap: anywhere;
    color: var(--text-2);
  }
  .small {
    font-size: var(--text-sm);
  }
  .new {
    display: grid;
    gap: var(--s2);
    max-width: 360px;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
  }
  .once {
    display: grid;
    gap: var(--s2);
    padding: var(--s3);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
  }
  .once p {
    margin: 0;
    font-size: var(--text-sm);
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
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .row {
    display: grid;
    grid-template-columns: 16px minmax(0, 1fr) auto auto 80px;
    align-items: center;
    gap: var(--s1) var(--s3);
    min-height: var(--row);
    padding: 6px var(--s2);
    font-size: var(--text-sm);
  }
  .row + .row {
    border-top: 1px solid var(--line);
  }
  .row :global(.icon) {
    color: var(--text-2);
  }
  .name {
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .when {
    color: var(--text-2);
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .act {
    display: flex;
    justify-content: flex-end;
  }
  .revoked .name,
  .revoked .when {
    color: var(--text-3);
  }
  .confirm {
    grid-column: 2 / -1;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
    padding: var(--s2) 0 var(--s1);
  }
  .confirm span {
    flex: 1 1 260px;
    color: var(--text-2);
  }
  .btn.danger:not(.ghost) {
    border-color: var(--red-ink);
  }
  .error {
    margin: 0;
    width: 100%;
    font-size: var(--text-sm);
    color: var(--critical-ink);
  }
  .quiet {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  .sent {
    margin: 0;
    font-size: var(--text-sm);
  }
  .sent div {
    display: grid;
    grid-template-columns: 220px minmax(0, 1fr);
    gap: var(--s3);
    padding: 6px 0;
  }
  .sent div + div {
    border-top: 1px solid var(--line);
  }
  .sent dt {
    font-weight: 500;
  }
  .sent dd {
    margin: 0;
    color: var(--text-2);
  }
  .never {
    display: grid;
    gap: var(--s1);
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-sm);
  }
  .never li {
    display: flex;
    align-items: baseline;
    gap: var(--s2);
  }
  .never :global(.icon) {
    flex: none;
    position: relative;
    top: 2px;
    color: var(--text-2);
  }
  @media (max-width: 720px) {
    .body {
      padding: var(--s3) var(--s4) var(--s5);
    }
    .row {
      grid-template-columns: 16px minmax(0, 1fr) auto;
    }
    .when {
      grid-column: 2;
    }
    .act {
      grid-column: 3;
      grid-row: 1;
    }
    .sent div {
      grid-template-columns: minmax(0, 1fr);
      gap: 2px;
    }
  }
</style>
