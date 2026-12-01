<script lang="ts">
  import type { ExecState, Stage, WorkState } from '../types';
  import { execTone, human } from '../format';

  /** A state as a shape plus a label for assistive tech; the shape, not only the colour, tells them apart. */
  let { state, label, stage }: { state: ExecState | WorkState; label?: string; stage?: Stage } = $props();
  /** In PR shares In review's work state but reads apart from On QA: its own hue (the PR chips' purple) and shape. */
  const pr = $derived(stage === 'in_pr');

  const WORK_TONE: Record<WorkState, string> = {
    backlog: 'quiet',
    todo: 'quiet',
    in_progress: 'progress',
    in_review: 'review',
    done: 'done',
    cancelled: 'quiet',
  };
  /** Waiting on the owner has its own hue, apart from building's amber. */
  const tone = $derived(
    pr ? 'pr' : state === 'awaiting_owner' ? 'waiting' : state in WORK_TONE ? WORK_TONE[state as WorkState] : execTone(state as ExecState),
  );
  const name = $derived(label ?? human(state));
</script>

<svg class="si {tone}" viewBox="0 0 16 16" width="14" height="14" role="img" aria-label={name}>
  <title>{name}</title>
  {#if pr}
    <circle cx="8" cy="8" r="6" class="ring" />
    <circle cx="8" cy="8" r="2.6" class="fill" />
  {:else if state === 'backlog' || state === 'queued'}
    <circle cx="8" cy="8" r="6" class="ring" stroke-dasharray="2.4 2.2" />
  {:else if state === 'todo'}
    <circle cx="8" cy="8" r="6" class="ring" />
  {:else if state === 'in_progress' || state === 'running'}
    <circle cx="8" cy="8" r="6" class="ring" />
    <path d="M8 4.5a3.5 3.5 0 0 1 0 7z" class="fill" />
  {:else if state === 'in_review' || state === 'validating'}
    <circle cx="8" cy="8" r="6" class="ring" />
    <path d="M8 4.5a3.5 3.5 0 1 1-3.5 3.5H8z" class="fill" />
  {:else if state === 'done' || state === 'completed'}
    <circle cx="8" cy="8" r="7" class="fill" />
    <path d="M5 8.2l2 2 4-4.2" class="mark" />
  {:else if state === 'awaiting_owner'}
    <circle cx="8" cy="8" r="6" class="ring" />
    <path d="M8 4.8v3.8" class="line" /><circle cx="8" cy="11" r="0.9" class="fill" />
  {:else if state === 'stalled'}
    <circle cx="8" cy="8" r="6" class="ring" />
    <path d="M6.5 5.5v5M9.5 5.5v5" class="line" />
  {:else if state === 'lost'}
    <circle cx="8" cy="8" r="6" class="ring" stroke-dasharray="2.4 2.2" />
    <path d="M6 6l4 4M10 6l-4 4" class="line" />
  {:else if state === 'failed'}
    <circle cx="8" cy="8" r="7" class="fill" />
    <path d="M5.8 5.8l4.4 4.4M10.2 5.8l-4.4 4.4" class="mark" />
  {:else if state === 'interrupted' || state === 'cancelled'}
    <circle cx="8" cy="8" r="6" class="ring" />
    <path d="M4.2 11.8l7.6-7.6" class="line" />
  {:else}
    <circle cx="8" cy="8" r="6" class="ring" />
    <rect x="5.8" y="5.8" width="4.4" height="4.4" rx="0.6" class="fill" />
  {/if}
</svg>

<style>
  .si {
    flex: none;
    color: var(--text-3);
    vertical-align: -2px;
  }
  .active {
    color: var(--accent);
  }
  .progress {
    color: var(--status-building);
  }
  .waiting {
    color: var(--status-waiting);
  }
  .pr {
    color: var(--status-pr);
  }
  .review {
    color: var(--green);
  }
  /* Done is teal: the accent marks only the primary action and the selected state. */
  .done {
    color: var(--teal);
  }
  .ok {
    color: var(--success);
  }
  .warning {
    color: var(--warning);
  }
  .critical {
    color: var(--critical);
  }
  .ring,
  .line {
    fill: none;
    stroke: currentColor;
    stroke-width: 1.6;
    stroke-linecap: round;
  }
  .fill {
    fill: currentColor;
  }
  .mark {
    fill: none;
    stroke: var(--surface);
    stroke-width: 1.7;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
</style>
