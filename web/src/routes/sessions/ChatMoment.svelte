<script lang="ts">
  import { api } from '../../lib/api';
  import { copyText } from '../../lib/copy';
  import Markdown from '../../lib/Markdown.svelte';
  import type { ChatView } from '../../lib/types';

  /** LOOM-655: a search hit lands in its conversation: the messages around it, the hit marked and in view, and how to
   *  pick the chat up again in a terminal. */
  let { session, at }: { session: string; at: number } = $props();

  let chat = $state<ChatView | null>(null);
  let error = $state('');
  let focus = $state<HTMLElement | null>(null);
  let copied = $state(false);
  const hhmm = (at: string) => new Date(at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  async function copy() {
    if (!chat) return;
    await copyText(chat.resume, 'the command');
    copied = true;
    setTimeout(() => (copied = false), 2000);
  }

  $effect(() => {
    chat = null;
    error = '';
    api.searchChat(session, at).then(
      (c) => (chat = c),
      (e) => (error = (e as Error).message || 'The conversation could not be read.'),
    );
  });
  $effect(() => {
    focus?.scrollIntoView({ block: 'center' });
  });
</script>

<section class="moment" aria-label="The conversation around this message" data-chat-moment>
  <header>
    <h2>Conversation</h2>
    {#if chat}
      <span class="where">{#if chat.account}Account: {chat.account}{/if}</span>
      <button class="btn small" onclick={copy} title={chat.resume} data-resume>{copied ? 'Copied' : 'Copy command to continue'}</button>
    {/if}
  </header>
  {#if error}<p class="err" role="alert">{error}</p>{/if}
  {#if chat}
    <code class="cmd">{chat.resume}</code>
    <ol class="lines">
      {#each chat.lines as l, i (l.line)}
        {#if i === chat.focus}
          <li class="msg {l.who} hit" bind:this={focus} aria-current="true" data-line={l.line}>
            <span class="who">{l.who === 'you' ? 'You' : 'Agent'} · {hhmm(l.at)}</span>
            <div class="body"><Markdown text={l.text} cut={1200} /></div>
          </li>
        {:else}
          <li class="msg {l.who}" data-line={l.line}>
            <span class="who">{l.who === 'you' ? 'You' : 'Agent'} · {hhmm(l.at)}</span>
            <div class="body"><Markdown text={l.text} cut={600} /></div>
          </li>
        {/if}
      {/each}
    </ol>
  {:else if !error}
    <p class="muted">Reading the conversation…</p>
  {/if}
</section>

<style>
  .moment {
    display: grid;
    gap: 8px;
    margin: 16px 24px;
    padding: 12px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    font-weight: 600;
  }
  .where {
    flex: 1;
    min-width: 0;
    color: var(--text-2);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .cmd {
    display: block;
    padding: 6px 8px;
    border-radius: var(--radius);
    background: var(--bg);
    border: 1px solid var(--divider, var(--border));
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .lines {
    display: grid;
    gap: 6px;
    margin: 0;
    padding: 0;
    list-style: none;
    max-height: 60vh;
    overflow: auto;
  }
  .msg {
    padding: 8px 10px;
    border-radius: var(--radius);
    border: 1px solid var(--divider, var(--border));
  }
  .msg.you {
    background: var(--accent-soft);
  }
  .msg.hit {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .who {
    display: block;
    color: var(--text-2);
    font-size: var(--text-xs);
    margin-bottom: 2px;
  }
  .body {
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  .err {
    margin: 0;
    color: var(--danger-ink, var(--text));
  }
  .muted {
    margin: 0;
    color: var(--text-2);
  }
</style>
