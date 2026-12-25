import { describe, expect, it } from 'vitest';
import { smallTown, bigTown } from './fixture';
import { coffeeAt, porchAt, seatAt } from './layout';
import { TownModel } from './model';
import { PickGrid } from './pick';
import type { ResidentView } from './types';
import { BAND, FAR_M, MAX_FULL, NEAR_M, diff, specOf, tierOf, type ViewState } from './spec';

const view = (x: number, y: number, z: number, selected: string | null = null): ViewState => ({ cam: { x, y, z }, selected, tiers: new Map() });
const cursor = (seq: number) => ({ epoch: 'fixture', seq, tick: seq, v: 1 });
/** A new helper as loom sends it. */
const helper = (id: string, name: string, parent: string, district: string, seat: number): ResidentView => ({ id, kind: 'helper', name, full_name: name, handle: `${parent}/${name}`, parent, district, seat, status: 'busy', look_seed: 1 });

describe('the town model follows loom op by op', () => {
  it('a resident arrives, changes and leaves', () => {
    const m = new TownModel(smallTown());
    const v = m.version;
    m.apply({ cursor: cursor(2), ops: [{ op: 'res+', r: helper('s-kai/new', 'Noa', 's-kai', 'beacon', 3) }] });
    expect(m.helpersOf('s-kai').map((h) => h.name)).toEqual(['Dara', 'Fenn', 'Lio', 'Noa']);
    m.apply({ cursor: cursor(3), ops: [{ op: 'res~', id: 's-kai/new', f: { status: 'idle', id: 'hijack' } }] });
    expect(m.residents.get('s-kai/new')?.status).toBe('idle');
    expect(m.residents.has('hijack')).toBe(false);
    expect(m.residents.get('s-kai/new')?.id).toBe('s-kai/new');
    m.apply({ cursor: cursor(4), ops: [{ op: 'res-', id: 's-kai/new', why: 'gone' }] });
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
    const out = m.apply({ cursor: cursor(2), ops: [{ op: 'cue', c: { k: 'talk', from: 's-haru', to: 's-haru/bram', id: 'M-1', kind: 'request', text: 'hi' } }] });
    expect(out).toEqual({ changed: false, cues: [{ k: 'talk', from: 's-haru', to: 's-haru/bram', id: 'M-1', kind: 'request', text: 'hi' }], resynced: false });
    expect(m.version).toBe(v);
  });

  it('a repo that leaves takes its district and its street with it', () => {
    const m = new TownModel(smallTown());
    const out = m.apply({ cursor: cursor(2), ops: [{ op: 'dist-', id: 'weft' }] });
    expect(out.changed).toBe(true);
    expect(m.districts.has('weft')).toBe(false);
    expect(m.find('s-kaze')).toBeUndefined();
    expect(m.apply({ cursor: cursor(3), ops: [{ op: 'dist-', id: 'weft' }] }).changed).toBe(false);
  });

  it('a home with no lot leaves the street instead of moving to the origin', () => {
    const m = new TownModel(smallTown());
    m.apply({ cursor: cursor(2), ops: [{ op: 'lot', id: 's-kai', district: 'beacon', x: null, z: null, pinned: false }] });
    expect(m.residents.get('s-kai')?.lot).toBeUndefined();
    expect(m.homesIn('beacon').map((r) => r.id)).not.toContain('s-kai');
  });

  it('a patch with null takes the field away, as the core sends a dropped one', () => {
    const m = new TownModel(smallTown());
    m.apply({ cursor: cursor(2), ops: [{ op: 'res~', id: 's-kai', f: { action: null, needs_you: null, status: 'idle' } }, { op: 'sum', s: { disk_free_gb: null } }] });
    const kai = m.residents.get('s-kai')!;
    expect(['action' in kai, 'needs_you' in kai, kai.status, kai.id]).toEqual([false, false, 'idle', 's-kai']);
    expect('disk_free_gb' in m.summary).toBe(false);
  });

  it('removals delete what they name', () => {
    const m = new TownModel({ ...smallTown(), yard: [], letters: [] });
    const letter = { id: 'M-1', to: 's-kai', from: 'owner', state: 'offered' as const, at: '10:31', text: 'hi' };
    m.apply({ cursor: cursor(2), ops: [{ op: 'mail', m: letter }, { op: 'yard', p: { id: 'Y-1', repo: 'loom', branch: 'yard/ada/x', by: 'Ada', opened_at: '09:00', expires_at: '09:00', state: 'open' } }] });
    expect([m.letters.size, m.yard.size]).toEqual([1, 1]);
    const out = m.apply({ cursor: cursor(3), ops: [{ op: 'mail-', id: 'M-1', to: 's-kai' }, { op: 'yard-', id: 'Y-1' }, { op: 'plaque-', id: 'p-ash' }] });
    expect([m.letters.size, m.yard.size, m.plaques.has('p-ash')]).toEqual([0, 0, false]);
    expect(out.changed).toBe(true);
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
    const far = [...m.residents.values()].at(-1)!.id;
    // low over the avenue between two facing streets, so more than the cap stand near
    const d = [...m.districts.values()][0];
    const spec = specOf(m, view(d.x, 10, 0, far));
    const full = [...spec.residents.values()].filter((n) => n.lod === 2);
    expect(full.length).toBe(MAX_FULL);
    expect(full.some((n) => n.id === far)).toBe(true);
  });

  it('from the sky the whole town is windows', () => {
    const m = new TownModel(bigTown(200));
    const spec = specOf(m, view(0, 600, 300));
    expect([...spec.residents.values()].every((n) => n.lod === 0)).toBe(true);
    expect(spec.homes.size).toBe(32);
  });
});

describe('the scene from the model', () => {
  const town = () => new TownModel(smallTown());

  it('a home lights a pane per resident: its session, then each helper by seat', () => {
    const spec = specOf(town(), view(0, 200, 100));
    expect(spec.homes.get('home:s-haru')?.panes).toEqual(['blocked', 'busy', 'busy', 'busy', 'idle', 'idle', 'busy', 'busy', 'busy']);
    expect(spec.homes.get('home:s-kai')?.bang).toBe(true);
    // waiting on the owner outranks busy: its window shows it
    expect(spec.homes.get('home:s-kai')?.panes[0]).toBe('needs');
    expect(spec.homes.get('home:s-kaze')?.flag).toBe(true);
    expect(spec.homes.get('home:s-ren')?.panes).toEqual(['dark']);
  });

  it('who has questions and has stopped waits with a hand up; one still at work keeps working; the dark stand nowhere', () => {
    const spec = specOf(town(), view(0, 200, 100));
    // Kai is busy with 7 questions open: it types, and its tag and window carry the hand
    expect(spec.residents.get('res:s-kai')!.pose).toBe('type');
    expect(spec.homes.get('home:s-kai')?.bang).toBe(true);
    const stopped = town();
    stopped.residents.get('s-kai')!.status = 'idle';
    const kai = specOf(stopped, view(0, 200, 100)).residents.get('res:s-kai')!;
    expect(kai.pose).toBe('raise');
    expect({ x: kai.x, z: kai.z }).toEqual(porchAt(town().residents.get('s-kai')!.lot!));
    expect(spec.residents.get('res:s-sora')?.pose).toBe('type');
    expect(spec.residents.has('res:s-ren')).toBe(false);
    // a dark house sends nobody to the door, even with questions open
    const dark = town();
    dark.residents.get('s-ren')!.needs_you = 2;
    expect(specOf(dark, view(0, 200, 100)).residents.has('res:s-ren')).toBe(false);
    const bram = spec.residents.get('res:s-haru/bram')!;
    expect({ x: bram.x, z: bram.z }).toEqual(seatAt(town().residents.get('s-haru')!.lot!, 0));
  });

  it('an idle helper has a coffee in its home\'s corner; a busy one types at its stall', () => {
    const m = town();
    const haru = m.residents.get('s-haru')!;
    const idle = m.helpersOf('s-haru').filter((h) => !h.block && (h.status === 'idle' || h.status === 'waiting') && !h.needs_you);
    expect(idle.length).toBeGreaterThan(0);
    const spec = specOf(m, view(0, 200, 100));
    idle.forEach((h, i) => {
      const n = spec.residents.get(`res:${h.id}`)!;
      expect(n.pose).toBe('coffee');
      expect({ x: n.x, z: n.z, yaw: n.yaw }).toEqual(coffeeAt(haru.lot!, i));
    });
    const busy = m.helpersOf('s-haru').find((h) => h.status === 'busy' && !h.block)!;
    expect(spec.residents.get(`res:${busy.id}`)?.pose).toBe('type');
  });

  it('someone talking stands by the one it talks to', () => {
    const m = town();
    const kai = m.residents.get('s-kai')!;
    const visits = new Map([['s-sora', { x: kai.lot!.x + 1, z: kai.lot!.z, yaw: -Math.PI / 2 }]]);
    const n = specOf(m, { ...view(0, 200, 100), visits }).residents.get('res:s-sora')!;
    expect({ x: n.x, z: n.z, pose: n.pose }).toEqual({ x: kai.lot!.x + 1, z: kai.lot!.z, pose: 'talk' });
  });

  it('a roadblock stands at its district\'s gate', () => {
    const spec = specOf(town(), view(0, 200, 100));
    expect([...spec.blocks.keys()].sort()).toEqual(['blk:ci', 'blk:slot']);
  });

  it('the diff adds, updates and removes by key', () => {
    const m = town();
    const a = specOf(m, view(0, 200, 100));
    m.apply({ cursor: cursor(2), ops: [{ op: 'res~', id: 's-sora', f: { status: 'idle' } }, { op: 'res-', id: 's-sora/ilse', why: 'gone' }, { op: 'res+', r: helper('s-shiro/eve', 'Eve', 's-shiro', 'beacon', 0) }] });
    const b = specOf(m, view(0, 200, 100));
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
