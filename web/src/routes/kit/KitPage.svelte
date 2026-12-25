<script lang="ts">
  import PageHeader from '../../shell/PageHeader.svelte';
  import Columns from '../../lib/charts/Columns.svelte';
  import Lines from '../../lib/charts/Lines.svelte';
  import Scatter from '../../lib/charts/Scatter.svelte';
  import Strip from '../../lib/charts/Strip.svelte';
  import Meter from '../../lib/charts/Meter.svelte';
  import DataTable from '../../lib/table/DataTable.svelte';
  import type { Column } from '../../lib/table/column';
  import IdRef from '../../lib/IdRef.svelte';
  import ListPanel from '../../lib/ListPanel.svelte';
  import { density, setDensity } from '../../lib/density.svelte';
  import { live } from '../../lib/live.svelte';

  /** LOOM-574: every UI primitive on one page with sample numbers (labelled as such), for review in light and dark
   *  and both densities. The items come from the board when it has some, so hover previews show real ones. */
  const weeks = ['6 Oct', '13 Oct', '20 Oct', '27 Oct', '3 Nov', '10 Nov', '17 Nov', '24 Nov'];
  const ids = $derived(live.cards().slice(0, 12).map((c) => ({ id: c.id, title: c.title })));
  const sample = $derived(
    ids.length ? ids : Array.from({ length: 8 }, (_, i) => ({ id: `ENG-${101 + i}`, title: `Sample item ${i + 1}` })),
  );
  let picked = $state<{ title: string; rows: { id: string; title: string; meta?: string }[] } | null>(null);

  type Row = { id: string; title: string; stage: string; age: number; prs: number };
  const rows = $derived<Row[]>(
    sample.map((s, i) => ({ id: s.id, title: s.title, stage: ['Building', 'In PR', 'Merged', 'On QA'][i % 4], age: (i * 17) % 90, prs: i % 3 })),
  );
</script>

{#snippet idCell(r: Row)}<IdRef id={r.id} title={r.title} />{/snippet}
{#snippet ageCell(r: Row)}{r.age} h{/snippet}

<main data-page="kit">
  <PageHeader title="UI kit" icon="view">
    <div class="density" role="radiogroup" aria-label="Density">
      {#each ['comfortable', 'compact'] as const as d (d)}
        <label class:on={density.mode === d}><input type="radio" name="density" checked={density.mode === d} onchange={() => setDensity(d)} />{d}</label>
      {/each}
    </div>
  </PageHeader>
  <div class="page">
    <p class="muted">Sample numbers, not your board's: each chart here shows how a page draws its data.</p>
    <div class="grid">
      <section>
        <Columns
          title="Weekly throughput"
          note="items per week"
          labels={weeks}
          series={[
            { key: 'merged', label: 'Merged', values: [6, 9, 7, 12, 10, 14, 11, 13] },
            { key: 'verified', label: 'QA verified', values: [4, 6, 6, 9, 8, 10, 9, 11] },
            { key: 'prod', label: 'In prod', values: [3, 5, 5, 7, 8, 8, 9, 10] },
          ]}
          onpick={(i) => (picked = { title: `Merged in the week of ${weeks[i]}`, rows: sample.slice(0, 4) })}
        />
      </section>
      <section>
        <Lines
          title="Plan burn-up"
          note="items"
          labels={weeks}
          series={[
            { key: 'scope', label: 'Scope', values: [20, 20, 24, 24, 26, 26, 27, 27], dashed: true },
            { key: 'done', label: 'Done', values: [2, 4, 7, 10, 13, 17, 19, 22] },
          ]}
          onpick={(i) => (picked = { title: `Done by ${weeks[i]}`, rows: sample.slice(0, 6) })}
        />
      </section>
      <section>
        <Scatter
          title="Cycle time"
          note="merge to prod, per item"
          points={sample.map((s, i) => ({ id: s.id, label: s.title, at: new Date(Date.UTC(2026, 9, 6 + i * 6)).toISOString(), hours: 6 + ((i * 37) % 140) }))}
          onpick={(id) => (picked = { title: id, rows: sample.filter((s) => s.id === id) })}
        />
      </section>
      <section>
        <Strip
          title="Aging work"
          note="open items by stage"
          p50={30}
          p85={70}
          rows={[
            { key: 'building', label: 'Building', items: sample.slice(0, 3).map((s, i) => ({ id: s.id, label: s.title, hours: 10 + i * 30 })) },
            { key: 'in_pr', label: 'In PR', items: sample.slice(3, 6).map((s, i) => ({ id: s.id, label: s.title, hours: 20 + i * 25 })) },
            { key: 'merged', label: 'Merged', items: sample.slice(6, 8).map((s, i) => ({ id: s.id, label: s.title, hours: 40 + i * 45 })) },
          ]}
        />
      </section>
    </div>
    <section class="meters">
      <Meter label="Builders" used={2} limit={3} full={false} />
      <Meter label="Heavy runs" used={1} limit={1} full />
      <Meter label="Memory used" used={38} limit={100} full={false} unit="%" />
    </section>
    <section>
      <h2>Table</h2>
      <DataTable
        label="Sample items"
        noun="items"
        {rows}
        rowKey={(r) => r.id}
        sort={{ key: 'age', desc: true }}
        changed={(r) => r.prs === 2}
        columns={[
          { key: 'id', label: 'Item', value: (r) => r.id, text: (r) => `${r.id} ${r.title}`, cell: idCell },
          { key: 'stage', label: 'Stage', value: (r) => r.stage, fit: true },
          { key: 'age', label: 'Age', value: (r) => r.age, align: 'right', cell: ageCell, fit: true },
          { key: 'prs', label: 'PRs', value: (r) => r.prs, align: 'right', fit: true },
        ] satisfies Column<Row>[]}
      />
    </section>
  </div>
</main>
{#if picked}<ListPanel title={picked.title} rows={picked.rows} onclose={() => (picked = null)} />{/if}

<style>
  .page {
    max-width: 1100px;
    padding: var(--s3) var(--s5) 48px;
    display: grid;
    gap: var(--s6);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(420px, 1fr));
    gap: var(--s6) var(--s8);
  }
  .meters {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: var(--s5);
  }
  h2 {
    margin: 0 0 var(--s2);
    font-size: var(--text-md);
  }
  .muted {
    margin: 0;
    color: var(--text-2);
    font-size: var(--text-sm);
  }
  .density {
    display: inline-flex;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    overflow: hidden;
  }
  .density label {
    padding: 2px 10px;
    font-size: var(--text-xs);
    color: var(--text-2);
    cursor: pointer;
    text-transform: capitalize;
  }
  .density label.on {
    background: var(--accent-soft);
    color: var(--accent-ink);
  }
  .density input {
    position: absolute;
    opacity: 0;
    pointer-events: none;
  }
  @media (max-width: 720px) {
    .grid {
      grid-template-columns: 1fr;
    }
    .page {
      padding: var(--s3) var(--s4) 48px;
    }
  }
</style>
