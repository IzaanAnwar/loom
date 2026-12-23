import { describe, expect, it } from 'vitest';
import { dropHint, dropOn, hearsFirst, nearestPod, stepPod } from './drag';
import { FIXTURE_EPOCH, sixRoom } from '../test/fixture';
import { floorOf, lotAt, podsOf } from './layout';
import { fromSnapshot, mateOf, moveDesk } from './roster';

const setup = () => {
  const room = fromSnapshot(sixRoom().snapshot, FIXTURE_EPOCH);
  const floor = floorOf(room.spots, room.mates.map((m) => m.desk));
  const pods = podsOf(floor, room.mates.map((m) => lotAt(floor, m.desk)), true);
  return { room, floor, pods, lot: (h: string) => lotAt(floor, mateOf(room, h)!.desk) };
};

describe('dropping a roommate', () => {
  it('on a free pod pins it there', () => {
    const { room, floor, pods, lot } = setup();
    const free = [...pods].find((i) => !room.mates.some((m) => lot(m.handle) === i))!;
    expect(dropOn(room, floor, 'Ren', free)).toEqual({ who: 'Ren', lot: free, to: { ...floor.lots[free], pinned: true }, swap: undefined });
  });

  it("on another roommate's desk swaps the two", () => {
    const { room, floor, lot } = setup();
    const drop = dropOn(room, floor, 'Kai', lot('Shiro'))!;
    expect(drop.swap).toBe('Shiro');
    const kaiWas = lot('Kai');
    moveDesk(room, drop.who, drop.to);
    expect(lot('Kai')).toBe(drop.lot);
    expect(lot('Shiro')).toBe(kaiWas);
    expect(mateOf(room, 'Kai')!.desk.pinned).toBe(true);
  });

  it('on its own desk does nothing', () => {
    const { room, floor, lot } = setup();
    expect(dropOn(room, floor, 'Kai', lot('Kai'))).toBeNull();
    expect(dropHint(room, floor, 'Kai', lot('Kai'))).toMatch(/^Kai stays put and hears \w+ first$/);
  });

  it('the hint says who it hears first after the drop and who makes way', () => {
    const { room, floor, lot } = setup();
    const hint = dropHint(room, floor, 'Kai', lot('Shiro'));
    expect(hint).toMatch(/^Drop here and Kai hears /);
    expect(hint).toMatch(/; Shiro takes Kai's desk$/);
    const after = hearsFirst(room, 'Kai', dropOn(room, floor, 'Kai', lot('Shiro')));
    expect(hint).toContain(`hears ${after[0]} first`);
  });
});

describe('keyboard moves', () => {
  it('an arrow steps to the nearest pod that way, and stays at the edge', () => {
    const { floor, pods, lot } = setup();
    const from = lot('Kai');
    const right = stepPod(floor, pods, from, 'ArrowRight');
    expect(floor.lots[right].x).toBeGreaterThan(floor.lots[from].x);
    expect(Math.abs(floor.lots[right].z - floor.lots[from].z)).toBeLessThan(0.01);
    let at = from;
    for (let i = 0; i < 10; i++) at = stepPod(floor, pods, at, 'ArrowLeft');
    expect(stepPod(floor, pods, at, 'ArrowLeft')).toBe(at);
  });

  it('the pointer snaps to the nearest pod', () => {
    const { floor, pods, lot } = setup();
    const p = floor.lots[lot('Haru')];
    expect(nearestPod(floor, pods, { x: p.x + 1, z: p.z + 1.2 })).toBe(lot('Haru'));
  });
});
