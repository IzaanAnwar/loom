<script lang="ts">
  import { dropHint, stepPod, type Arrow } from './drag';
  import { floorOf, lotAt, podsOf } from './layout';
  import { needsYouTotal, type Mate, type Room } from './roster';

  /** The room as a list, with the same data as the map: one row per roommate. A row's arrow keys pick another
   *  desk for it and Enter pins it there, the keyboard's drag. */
  let {
    room,
    selected,
    onselect,
    onmove,
    onunpin,
  }: {
    room: Room;
    selected: string | null;
    onselect: (handle: string) => void;
    onmove: (handle: string, lot: number) => void;
    onunpin: (handle: string) => void;
  } = $props();

  const floor = $derived(floorOf(room.spots, [...room.mates.map((m) => m.desk), ...room.held.map((d) => d.desk)]));
  const pods = $derived(podsOf(floor, [...room.mates.map((m) => lotAt(floor, m.desk)), ...room.held.map((d) => lotAt(floor, d.desk))]));
  /** The desk a row's arrows picked, before Enter pins it. */
  let target = $state<{ who: string; lot: number } | null>(null);
  const cols = $derived([...new Set(floor.lots.map((l) => Math.round(l.x * 10)))].sort((a, b) => a - b));
  const rows = $derived([...new Set(floor.lots.map((l) => Math.round(l.z * 10)))].sort((a, b) => a - b));
  const where = (lot: number) => {
    const l = floor.lots[lot];
    return l ? `column ${cols.indexOf(Math.round(l.x * 10)) + 1}, row ${rows.indexOf(Math.round(l.z * 10)) + 1}` : 'off the grid';
  };
  const lotOf = (m: Mate) => lotAt(floor, m.desk);
  const hint = $derived(target ? dropHint(room, floor, target.who, target.lot) : '');

  function key(e: KeyboardEvent, who: string) {
    const from = target?.who === who ? target.lot : lotAt(floor, room.mates.find((m) => m.handle === who)!.desk);
    if (e.key.startsWith('Arrow')) {
      e.preventDefault();
      target = { who, lot: stepPod(floor, pods, from, e.key as Arrow) };
    } else if (e.key === 'Enter' && target?.who === who) {
      e.preventDefault();
      onmove(who, target.lot);
      target = null;
    } else if (e.key === 'Escape') target = null;
  }
</script>

<section class="list" aria-label="Roommates">
  <p class="sum">
    {room.mates.length} roommates · {room.mates.reduce((n, m) => n + m.helpers.length, 0)} helpers{room.away ? ` · ${room.away} away` : ''}
    · {needsYouTotal(room)} need you
  </p>
  <p class="help" id="office-list-help">Select a roommate, then use the arrow keys to pick another desk and Enter to move it there.</p>
  <table>
    <thead>
      <tr><th scope="col">Roommate</th><th scope="col">Status</th><th scope="col">Doing</th><th scope="col">Helpers</th><th scope="col">Needs you</th><th scope="col">Desk</th><th scope="col">Hears first</th></tr>
    </thead>
    <tbody>
      {#each room.mates as m (m.handle)}
        <tr class={{ on: selected === m.handle }}>
          <th scope="row">
            <button
              aria-describedby="office-list-help"
              aria-pressed={selected === m.handle}
              onclick={() => onselect(m.handle)}
              onkeydown={(e) => key(e, m.handle)}
            >
              <span class="swatch" style:background={m.hue}></span>{m.handle}
            </button>
          </th>
          <td>{m.status}</td>
          <td>{m.action ?? ''}</td>
          <td>{m.helpers.map((h) => h.name).join(', ') || '—'}</td>
          <td class={{ ask: m.needsYou > 0 }}>{m.needsYou || '—'}</td>
          <td>
            {where(lotOf(m))}{m.desk.pinned ? ' · pinned' : ''}
            {#if target?.who === m.handle && target.lot !== lotOf(m)}<span class="to"> → {where(target.lot)}</span>{/if}
            {#if m.desk.pinned}<button class="link" onclick={() => onunpin(m.handle)}>Let loom place it</button>{/if}
          </td>
          <td>{m.near.slice(0, 3).join(', ') || '—'}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  <p class="live" aria-live="polite">{hint}</p>
</section>

<style>
  .list {
    position: absolute;
    inset: 70px 16px 16px 16px;
    z-index: 6;
    overflow: auto;
    padding: 14px 16px;
    background: var(--o-glass);
    backdrop-filter: blur(18px);
    -webkit-backdrop-filter: blur(18px);
    border-radius: 14px;
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.14), 0 0 0 1px var(--o-line);
  }
  .sum {
    margin: 0 0 4px;
    font-weight: 600;
  }
  .help,
  .live {
    margin: 0 0 10px;
    color: var(--o-secondary);
    font-size: 12px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th,
  td {
    text-align: left;
    padding: 6px 8px;
    border-top: 1px solid var(--o-line);
    vertical-align: top;
  }
  thead th {
    border-top: 0;
    font: 600 11px var(--o-font);
    color: var(--o-tertiary);
  }
  tr.on {
    background: rgba(77, 163, 255, 0.12);
  }
  td.ask {
    color: var(--o-ask);
    font-weight: 700;
  }
  .swatch {
    display: inline-block;
    width: 9px;
    height: 9px;
    border-radius: 50%;
    margin-right: 6px;
  }
  button {
    border: 0;
    background: none;
    color: var(--o-label);
    font: 600 13px var(--o-font);
    padding: 2px 4px;
    border-radius: 6px;
  }
  button:focus-visible {
    outline: 2px solid var(--o-accent);
    outline-offset: 1px;
  }
  .link {
    color: var(--o-accent);
    font-weight: 500;
    margin-left: 6px;
  }
  .to {
    color: var(--o-accent);
  }
</style>
