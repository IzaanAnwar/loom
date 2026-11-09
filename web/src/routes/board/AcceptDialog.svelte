<script lang="ts">
  import { live } from '../../lib/live.svelte';
  import { api } from '../../lib/api';
  import { STAGE_LABEL } from '../../lib/stages';
  import { ui } from '../../lib/ui.svelte';

  /** Done needs evidence. Without it the owner can still accept an item as done, and says why: the reason and the
   *  owner's name stay on the item's stage. */
  let dialog = $state<HTMLDialogElement>();
  let reason = $state('');
  let busy = $state(false);
  const item = $derived(ui.accept);

  $effect(() => {
    if (item && dialog && !dialog.open) {
      reason = '';
      dialog.showModal();
    }
  });

  function close() {
    if (dialog?.open) dialog.close();
    ui.accept = null;
  }

  async function accept(e: SubmitEvent) {
    e.preventDefault();
    if (!item || !reason.trim()) return;
    busy = true;
    const ok = await live.act(() => api.move(item.id, 'done', { reason: reason.trim(), accept: true }), item.id);
    busy = false;
    if (ok) close();
  }
</script>

<dialog bind:this={dialog} class="accept" onclose={() => (ui.accept = null)} aria-labelledby="accept-h">
  {#if item}
    <form onsubmit={accept}>
      <h2 id="accept-h">Accept {item.id} as done?</h2>
      <p class="muted">
        Its stage is <strong>{STAGE_LABEL[item.stage]}</strong>: loom has no QA verification or release for it. Accepting marks it done
        on your word, and the board shows who accepted it and why.
      </p>
      <p class="title">{item.title}</p>
      <label>
        <span>Why it is done</span>
        <!-- svelte-ignore a11y_autofocus -->
        <textarea class="input" rows="3" bind:value={reason} required autofocus placeholder="Checked on prod by hand, superseded by…"></textarea>
      </label>
      <footer>
        <button type="button" class="btn ghost small" onclick={close}>Cancel</button>
        <button type="submit" class="btn primary small" disabled={busy || !reason.trim()}>Accept as done</button>
      </footer>
    </form>
  {/if}
</dialog>

<style>
  .accept {
    margin: 14vh auto auto;
    width: min(460px, calc(100vw - 32px));
    padding: 0;
    border: 0;
    border-radius: var(--radius);
    background: var(--surface-raised);
    color: var(--text);
    box-shadow: var(--shadow-float);
  }
  .accept::backdrop {
    background: var(--scrim);
  }
  form {
    display: grid;
    gap: var(--s3);
    padding: var(--s4);
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  p {
    margin: 0;
    font-size: var(--text-sm);
  }
  .muted {
    color: var(--text-2);
  }
  .title {
    color: var(--text);
    font-weight: 500;
  }
  label {
    display: grid;
    gap: 4px;
    font-size: var(--text-sm);
    color: var(--text-2);
  }
  textarea {
    resize: vertical;
    font: inherit;
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: var(--s2);
  }
</style>
