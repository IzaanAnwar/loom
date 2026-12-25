import { describe, expect, it } from 'vitest';
import { smallTown } from './fixture';
import { TownModel } from './model';
import { skyLine, skyOf } from './sky';
import type { BlockView } from './types';

const ci = (id: string, district?: string): BlockView => ({ id, kind: 'ci', title: 'CI stopped', stops: [], since: '2026-12-24T09:00:00Z', root: id, severity: 'stops', blast: { residents: 0, stopped: 0, since: 0 }, district, facts: [], clears: [] });

describe('the sky the top bar names', () => {
  it('names the rain the sky draws, over the district whose CI stopped', () => {
    const m = new TownModel(smallTown());
    const sky = skyOf(m);
    expect(sky.rain.map((d) => d.id)).toEqual(['weft']);
    expect(skyLine(sky, 41)).toBe("Rain over Weft: GitHub won't start CI · disk 41 GB");
  });
  it('counts only the clouds it draws: a CI block outside the town brings no rain', () => {
    const t = smallTown();
    const m = new TownModel({ ...t, blocks: [...t.blocks, ci('ci:gone', 'gone'), ci('ci:loom', 'loom')] });
    expect(skyLine(skyOf(m))).toBe("Rain over 2 districts: GitHub won't start CI");
  });
  it('is clear with no trouble, and a storm covers everything', () => {
    const t = smallTown();
    expect(skyLine(skyOf(new TownModel({ ...t, blocks: [] })), 41)).toBe('Clear · disk 41 GB');
    const disk: BlockView = { ...ci('disk'), kind: 'disk' };
    const storm = skyOf(new TownModel({ ...t, blocks: [...t.blocks, disk] }));
    expect([skyLine(storm, 1.8), storm.rain.length]).toEqual(['Storm · disk 1.8 GB', 0]);
  });
});
