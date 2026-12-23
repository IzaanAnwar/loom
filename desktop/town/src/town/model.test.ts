import { describe, expect, it } from 'vitest';
import { smallTown, bigTown } from './fixture';
import { layoutOf, seatAt } from './layout';
import { TownModel } from './model';
import { PickGrid } from './pick';
import { BAND, FAR_M, MAX_FULL, NEAR_M, diff, specOf, tierOf, type ViewState } from './spec';

const view = (x: number, y: number, z: number, selected: string | null = null): ViewState => ({ cam: { x, y, z }, selected, tiers: new Map() });
const cursor = (seq: number) => ({ epoch: 'fixture', seq, v: 1 });

describe('the town model follows loom op by op', () => {
  it('a resident arrives, changes and leaves', () => {
    const m = new TownModel(smallTown());
    const v = m.version;
    m.apply({ cursor: cursor(2), ops: [{ op: 'res+', r: { id: 's-kai/new', kind: 'helper', name: 'Noa', parent: 's-kai', district: 'beacon', seat: 3, status: 'busy' } }] });
    expect(m.helpersOf('s-kai').map((h) => h.name)).toEqual(['Dara', 'Fenn', 'Lio', 'Noa']);
    m.apply({ cursor: cursor(3), ops: [{ op: 'res~', id: 's-kai/new', f: { status: 'idle', id: 'hijack' } }] });
    expect(m.residents.get('s-kai/new')?.status).toBe('idle');
    expect(m.residents.has('hijack')).toBe(false);
    expect(m.residents.get('s-kai/new')?.id).toBe('s-kai/new');
    m.apply({ cursor: cursor(4), ops: [{ op: 'res-', id: 's-kai/new', why: 'parked' }] });
    expect(m.helpersOf('s-kai')).toHaveLength(3);
    expect(m.version).toBe(v + 3);
    expect(m.cursor.seq).toBe(4);
  });

  it('the headline numbers are loom\'s, never counted here', () => {
    const m = new TownModel(smallTown());
    m.apply({ cursor: cursor(2), ops: [{ op: 'res-', id: 's-kai', why: 'retired' }] });
    expect(m.summary.need_you).toBe(10);
    m.apply({ cursor: cursor(3), ops: [{ op: 'sum', s: { need_you: 3 } }] });
    expect(m.summary.need_you).toBe(3);
  });

  it('cues are acted out, not kept', () => {
    const m = new TownModel(smallTown());
    const v = m.version;
    const out = m.apply({ cursor: cursor(2), ops: [{ op: 'cue', c: { k: 'talk', from: 's-haru', to: 's-haru/bram', id: 'M-1', text: 'hi' } }] });
    expect(out).toEqual({ changed: false, cues: [{ k: 'talk', from: 's-haru', to: 's-haru/bram', id: 'M-1', text: 'hi' }], resynced: false });
    expect(m.version).toBe(v);
  });

  it('a resync replaces the whole town', () => {
    const m = new TownModel(smallTown());
    const out = m.apply({ cursor: cursor(9), ops: [], resync: bigTown(40) });
    expect(out.resynced).toBe(true);
    expect(m.residents.size).toBe(40);
    expect(m.find('s-kai')).toBeUndefined();
  });

  it('a name finds the living resident', () => {
    const m = new TownModel(smallTown());
    expect(m.find('bram')?.id).toBe('s-haru/bram');
    expect(m.find('s-kai')?.name).toBe('Kai');
  });
});

describe('level of detail', () => {
  it('tiers by distance, with a band so nothing pops', () => {
    expect(tierOf(undefined, NEAR_M - 1)).toBe(2);
    expect(tierOf(undefined, NEAR_M + 1)).toBe(1);
    expect(tierOf(undefined, FAR_M + 1)).toBe(0);
    // inside the band a tier holds
    expect(tierOf(2, NEAR_M * (1 + BAND / 2))).toBe(2);
    expect(tierOf(1, NEAR_M * (1 - BAND / 2))).toBe(1);
    expect(tierOf(0, FAR_M * (1 - BAND / 2))).toBe(0);
    expect(tierOf(1, FAR_M * (1 + BAND / 2))).toBe(1);
    // past it, it changes
    expect(tierOf(2, NEAR_M * (1 + BAND * 2))).toBe(1);
    expect(tierOf(0, FAR_M * (1 - BAND * 2))).toBe(1);
  });

  it('a big town seen from up close draws at most 24 full characters, the selected one among them', () => {
    const m = new TownModel(bigTown(200));
    const lay = layoutOf([...m.districts.values()]);
    const far = [...m.residents.values()].at(-1)!.id;
    const spec = specOf(m, lay.places, view(-96, 10, -14, far));
    const full = [...spec.residents.values()].filter((n) => n.lod === 2);
    expect(full.length).toBe(MAX_FULL);
    expect(full.some((n) => n.id === far)).toBe(true);
  });

  it('from the sky the whole town is windows', () => {
    const m = new TownModel(bigTown(200));
    const spec = specOf(m, layoutOf([...m.districts.values()]).places, view(0, 400, 200));
    expect([...spec.residents.values()].every((n) => n.lod === 0)).toBe(true);
    expect(spec.homes.size).toBe(32);
  });
});

describe('the scene from the model', () => {
  const town = () => new TownModel(smallTown());
  const places = () => layoutOf([...town().districts.values()]).places;

  it('a home lights a pane per resident: its session, then each helper by seat', () => {
    const spec = specOf(town(), places(), view(0, 200, 100));
    expect(spec.homes.get('home:s-haru')?.panes).toEqual(['blocked', 'busy', 'busy', 'busy', 'idle', 'idle', 'busy', 'busy', 'busy']);
    expect(spec.homes.get('home:s-kai')?.bang).toBe(true);
    // waiting on the owner outranks busy: its window shows it
    expect(spec.homes.get('home:s-kai')?.panes[0]).toBe('needs');
    expect(spec.homes.get('home:s-kaze')?.flag).toBe(true);
    expect(spec.homes.get('home:s-ren')?.panes).toEqual(['dark']);
  });

  it('who has questions waits at the owner\'s door; the dark stand nowhere', () => {
    const spec = specOf(town(), places(), view(0, 200, 100));
    expect(spec.residents.get('res:s-kai')?.pose).toBe('door');
    expect(spec.residents.get('res:s-sora')?.pose).toBe('type');
    expect(spec.residents.has('res:s-ren')).toBe(false);
    // a dark house sends nobody to the door, even with questions open
    const dark = town();
    dark.residents.get('s-ren')!.needs_you = 2;
    expect(specOf(dark, places(), view(0, 200, 100)).residents.has('res:s-ren')).toBe(false);
    const bram = spec.residents.get('res:s-haru/bram')!;
    expect({ x: bram.x, z: bram.z }).toEqual(seatAt(town().residents.get('s-haru')!.lot!, 0));
  });

  it('a roadblock stands at its district\'s gate', () => {
    const spec = specOf(town(), places(), view(0, 200, 100));
    expect([...spec.blocks.keys()].sort()).toEqual(['blk:ci', 'blk:slot']);
  });

  it('the diff adds, updates and removes by key', () => {
    const m = town();
    const a = specOf(m, places(), view(0, 200, 100));
    m.apply({ cursor: cursor(2), ops: [{ op: 'res~', id: 's-sora', f: { status: 'idle' } }, { op: 'res-', id: 's-sora/ilse', why: 'parked' }, { op: 'res+', r: { id: 's-shiro/eve', kind: 'helper', name: 'Eve', parent: 's-shiro', district: 'beacon', seat: 0, status: 'busy' } }] });
    const b = specOf(m, places(), view(0, 200, 100));
    const p = diff(a.residents, b.residents);
    expect(p.add.map((n) => n.key)).toEqual(['res:s-shiro/eve']);
    expect(p.update.map((n) => n.key)).toEqual(['res:s-sora']);
    expect(p.remove).toEqual(['res:s-sora/ilse']);
    expect(diff(b.residents, b.residents)).toEqual({ add: [], update: [], remove: [] });
    expect(diff(a.homes, b.homes).update.map((n) => n.key).sort()).toEqual(['home:s-shiro', 'home:s-sora']);
  });
});

describe('picking', () => {
  it('finds what is under the pointer, the higher rank first', () => {
    const g = new PickGrid([
      { key: 'home', x: 10, z: 10, r: 4, rank: 0 },
      { key: 'mika', x: 11, z: 10, r: 0.8, rank: 2 },
      { key: 'far', x: -50, z: 3, r: 1, rank: 1 },
    ]);
    expect(g.at(11.2, 10.1)?.key).toBe('mika');
    expect(g.at(8, 9)?.key).toBe('home');
    expect(g.at(-50.5, 3.2)?.key).toBe('far');
    expect(g.at(30, 30)).toBeNull();
    // across a cell edge, a disc still counts
    expect(g.at(13.9, 10)?.key).toBe('home');
  });
});
