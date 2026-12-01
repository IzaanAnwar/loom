<script lang="ts" module>
  /** 16px stroke glyphs on one grid: 1.5px strokes, round caps. */
  export const PATHS = {
    home: 'M2.5 7.2 8 2.8l5.5 4.4V13a.5.5 0 0 1-.5.5H9.5V10h-3v3.5H3a.5.5 0 0 1-.5-.5z',
    me: 'M8 8a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5ZM3 13.5c.6-2.3 2.6-3.5 5-3.5s4.4 1.2 5 3.5',
    team: 'M6 7.5a2.2 2.2 0 1 0 0-4.4 2.2 2.2 0 0 0 0 4.4ZM1.8 13c.5-2 2.1-3 4.2-3s3.7 1 4.2 3M10.6 3.3a2.2 2.2 0 0 1 0 4.1M12 10.2c1.1.4 1.9 1.4 2.2 2.8',
    board: 'M2.5 3h3v10h-3zM6.5 3h3v7h-3zM10.5 3h3v5h-3z',
    list: 'M5.5 4h8M5.5 8h8M5.5 12h8M2.5 4h.01M2.5 8h.01M2.5 12h.01',
    release: 'M8.6 2.5h4.9v4.9l-6.2 6.1-4.8-4.8zM11 5h.01',
    insights: 'M2.5 13.5h11M4 11V8M7 11V4.5M10 11V6.5M13 11V9',
    inbox: 'M2.5 9.5l1.6-5h7.8l1.6 5v3h-11zM2.5 9.5h3.2l.8 1.5h3l.8-1.5h3.2',
    agent: 'M3.5 6h9v6.5a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1zM8 6V3.5M6.2 9.2h.01M9.8 9.2h.01M5 3.5h6',
    search: 'M7 12a5 5 0 1 0 0-10 5 5 0 0 0 0 10ZM10.7 10.7 14 14',
    plus: 'M8 3v10M3 8h10',
    filter: 'M2.5 4h11M4.5 8h7M6.5 12h3',
    group: 'M8 2.5 13.5 5 8 7.5 2.5 5zM2.5 8 8 10.5 13.5 8M2.5 11 8 13.5 13.5 11',
    github: 'M8 1.8a6.2 6.2 0 0 0-2 12.1c.3 0 .4-.1.4-.3v-1.1c-1.7.4-2.1-.8-2.1-.8-.3-.7-.7-.9-.7-.9-.6-.4 0-.4 0-.4.6 0 .9.6.9.6.6 1 1.5.7 1.9.5 0-.4.2-.7.4-.9-1.4-.2-2.8-.7-2.8-3 0-.7.2-1.2.6-1.6 0-.2-.3-.8 0-1.6 0 0 .5-.2 1.7.6a5.8 5.8 0 0 1 3.1 0c1.2-.8 1.7-.6 1.7-.6.3.8.1 1.4 0 1.6.4.4.6 1 .6 1.6 0 2.3-1.4 2.8-2.8 3 .2.2.4.6.4 1.2v1.7c0 .2.1.4.4.3A6.2 6.2 0 0 0 8 1.8Z',
    pr: 'M4.5 5.5v5M4.5 5.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3ZM4.5 13.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3ZM11.5 13.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3ZM11.5 10.5V6a1.5 1.5 0 0 0-1.5-1.5H7.5M9 3 7.5 4.5 9 6',
    merged: 'M4.5 5.5v8M4.5 5.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3ZM11.5 11.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3ZM4.5 5.5c0 3 2.5 4.5 5.5 4.5',
    commit: 'M8 10.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5ZM1.5 8h4M10.5 8h4',
    issue: 'M8 13.5a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11ZM8 9a1 1 0 1 0 0-2 1 1 0 0 0 0 2Z',
    ci: 'M8 13.5a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11ZM5.5 8.2l1.7 1.7 3.3-3.6',
    check: 'M3.5 8.5 6.5 11.5 12.5 4.5',
    x: 'M4.5 4.5l7 7M11.5 4.5l-7 7',
    clock: 'M8 13.5a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11ZM8 5v3.2l2 1.3',
    comment: 'M2.5 4a1 1 0 0 1 1-1h9a1 1 0 0 1 1 1v6.5a1 1 0 0 1-1 1H7L4 14v-2.5h-.5a1 1 0 0 1-1-1z',
    loom: 'M3 3.5h10M3 8h10M3 12.5h10M5.5 2v12M10.5 2v12',
    link: 'M6.8 9.2a2.6 2.6 0 0 0 3.7 0l2-2a2.6 2.6 0 0 0-3.7-3.7l-.6.6M9.2 6.8a2.6 2.6 0 0 0-3.7 0l-2 2a2.6 2.6 0 0 0 3.7 3.7l.6-.6',
    external: 'M9.5 2.5h4v4M13.5 2.5 7.5 8.5M11.5 9.5v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3',
    right: 'M6 3.5 10.5 8 6 12.5',
    back: 'M13 8H3.5M7.5 3.5 3 8l4.5 4.5',
    down: 'M3.5 6 8 10.5 12.5 6',
    close: 'M4 4l8 8M12 4l-8 8',
    more: 'M3.5 8h.01M8 8h.01M12.5 8h.01',
    sun: 'M8 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1 1M11.6 11.6l1 1M3.4 12.6l1-1M11.6 4.4l1-1',
    moon: 'M13 9.5A5.5 5.5 0 0 1 6.5 3a5.5 5.5 0 1 0 6.5 6.5Z',
    view: 'M2.5 3.5h11v9h-11zM2.5 6.5h11M6 6.5v6',
    branch: 'M4.5 2.5v8M4.5 13.5a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3ZM11.5 6a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3ZM11.5 6c0 3-3 3-7 4.5',
    tag: 'M8.6 2.5h4.9v4.9l-6.2 6.1-4.8-4.8zM11 5h.01',
    ticket: 'M2.5 4.5h11v2a1.5 1.5 0 0 0 0 3v2h-11v-2a1.5 1.5 0 0 0 0-3zM10 4.5v1.2M10 7.4v1.2M10 10.3v1.2',
    rocket: 'M9.5 2.5c2 0 4 2 4 4L9 11 5 7zM5 7 3 7.5l-1 2 2.5.5M9 11l-.5 2-2 1-.5-2.5M10.5 5.5h.01',
    review: 'M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8s-2.4 4.5-6.5 4.5S1.5 8 1.5 8ZM8 10a2 2 0 1 0 0-4 2 2 0 0 0 0 4Z',
    edit: 'M10.5 2.5l3 3L6 13H3v-3zM9 4l3 3',
    trash: 'M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 9h5.8l.6-9',
    at: 'M10.5 8a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0Zm0 0v1a1.8 1.8 0 0 0 3.5 0V8a6 6 0 1 0-2.4 4.8',
    block: 'M8 13.5a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11ZM4.1 11.9l7.8-7.8',
    flag: 'M3.5 14V2.5M3.5 3h8l-1.5 3 1.5 3h-8',
    sidebar: 'M2.5 3h11v10h-11zM6 3v10',
    lightning: 'M9 1.5 3.5 9H8l-1 5.5L12.5 7H8z',
    deploy: 'M8 2.5v8M4.5 7 8 10.5 11.5 7M3 13.5h10',
    doc: 'M4 2h5l3 3v9H4zM9 2v3h3M6 8.5h4M6 11h4',
    shield: 'M8 2 13 4v4c0 3-2.2 5.3-5 6-2.8-.7-5-3-5-6V4z',
  } as const;
  export type IconName = keyof typeof PATHS;
</script>

<script lang="ts">
  let { name, size = 16, label }: { name: IconName; size?: number; label?: string } = $props();
  const filled = $derived(name === 'github');
</script>

<svg
  class="icon"
  class:filled
  viewBox="0 0 16 16"
  width={size}
  height={size}
  role={label ? 'img' : undefined}
  aria-label={label}
  aria-hidden={label ? undefined : 'true'}
>
  {#if label}<title>{label}</title>{/if}
  <path d={PATHS[name]} />
</svg>

<style>
  .icon {
    flex: none;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.5;
    stroke-linecap: round;
    stroke-linejoin: round;
    vertical-align: -3px;
  }
  .filled {
    fill: currentColor;
    stroke: none;
  }
</style>
