import { describe, expect, it } from 'vitest';
import { FIXTURE_EPOCH, sixRoom } from '../test/fixture';
import { ASK_HOLD_MS, RESTING_MS, WAVE_MS, YOU, applyEvent, applyFeed, diff, fromSnapshot, mateOf, moveDesk, needsYouTotal, nextWallChange, poseOf, wantsCoffee, wantsDoor, type Room } from './roster';
import type { RoomEvent, Snapshot } from './types';

const NOW = FIXTURE_EPOCH;
const room = (edit?: (s: Snapshot) => void): Room => {
  const snap = sixRoom().snapshot;
  edit?.(snap);
  return fromSnapshot(snap, NOW);
};
let seq = 1000;
const ev = (e: Partial<RoomEvent> & { kind: RoomEvent['kind'] }): RoomEvent => ({ seq: ++seq, at: new Date(NOW).toISOString(), ...e });
const msg = (who: string, to: string, msg_kind: RoomEvent['msg_kind'], text = 'hi') => ev({ kind: 'msg.sent', who, to, msg_kind, text });

describe('fromSnapshot', () => {
  it('seats each session with its helpers and leaves helpers out of the roommates', () => {
    const r = room();
    expect(r.mates.map((m) => m.handle)).toEqual(['Kai', 'Haru', 'Shiro', 'Kaze', 'Sora', 'Ren']);
    const kai = mateOf(r, 'Kai')!;
    expect(kai.helpers.map((h) => h.seat)).toEqual([0, 1, 2, 3, 4, 5]);
    expect(kai.helpers[3]).toMatchObject({ name: 'reviewer-2', kind: 'reviewer', item: 'ITEM-941' });
    expect(kai.needsYou).toBe(11);
  });

  it('keeps a helper at its seat across reads', () => {
    const first = room();
    const kai = mateOf(first, 'Kai')!;
    kai.helpers = kai.helpers.filter((h) => h.name !== 'reviewer-3');
    kai.helpers.find((h) => h.name === 'builder-17')!.seat = 4;
    const again = mateOf(fromSnapshot(sixRoom().snapshot, NOW, first), 'Kai')!;
    const seat = (name: string) => again.helpers.find((h) => h.name === name)!.seat;
    expect(seat('builder-17')).toBe(4);
    // a helper new to this read takes the first free seat
    expect(seat('reviewer-3')).toBe(1);
  });

  it('leaves out a session quiet for a day and counts it away', () => {
    const r = room((s) => {
      const ren = s.members.find((m) => m.handle === 'Ren')!;
      ren.status = 'quiet';
      ren.last_seen_at = new Date(NOW - 25 * 3_600_000).toISOString();
    });
    expect(mateOf(r, 'Ren')).toBeUndefined();
    expect(r.away).toBe(1);
  });
});

describe('applyEvent: messages', () => {
  it('a request from a roommate walks it over with a bubble', () => {
    const r = room();
    expect(applyEvent(r, msg('Kai', 'Shiro', 'request', 'review please'), NOW)).toEqual([{ kind: 'talk', from: 'Kai', to: 'Shiro', text: 'review please' }]);
    expect(r.ticker[0]).toMatchObject({ from: 'Kai', to: 'Shiro', text: 'review please' });
  });

  it('a note (fyi) is said at the desk and flies as an envelope', () => {
    expect(applyEvent(room(), msg('Haru', 'Kai', 'fyi'), NOW)).toEqual([{ kind: 'say', from: 'Haru', to: 'Kai', text: 'hi' }]);
  });

  it("a helper's request is said, not walked", () => {
    expect(applyEvent(room(), msg('Kai/reviewer-2', 'Kai', 'request'), NOW)[0].kind).toBe('say');
  });

  it('a message to all rings out', () => {
    expect(applyEvent(room(), msg('Kai', 'all', 'fyi'), NOW)).toEqual([{ kind: 'broadcast', from: 'Kai', text: 'hi' }]);
  });

  it('a message to someone not drawn flies to the entrance', () => {
    expect(applyEvent(room(), msg('Kai', 'Mika', 'request'), NOW)).toEqual([{ kind: 'envelope', from: 'Kai', to: null }]);
  });

  it('a question for the owner raises the hand and sends the lead to the door', () => {
    const r = room();
    const ren = mateOf(r, 'Ren')!;
    expect(wantsDoor(ren, NOW)).toBe(false);
    // the walk is acted out at once; the count is loom's, read again from the snapshot
    expect(applyEvent(r, msg('Ren', 'owner', 'request', 'may I?'), NOW)).toEqual([{ kind: 'ask', from: 'Ren', text: 'may I?' }, { kind: 'reload' }]);
    expect(ren.needsYou).toBe(0);
    expect(r.ticker[0]).toMatchObject({ to: YOU, toOwner: true });
    expect(wantsDoor(ren, NOW + 1000)).toBe(true);
    // busy again after the ask: it stays at the door only for the hold, then goes back
    ren.status = 'busy';
    expect(wantsDoor(ren, NOW + ASK_HOLD_MS + 1)).toBe(false);
  });

  it('a busy roommate that just told the owner something steps to the door for a moment', () => {
    const r = room();
    const sora = mateOf(r, 'Sora')!;
    applyEvent(r, msg('Sora', 'owner', 'fyi', 'merged'), NOW);
    expect(sora.needsYou).toBe(0);
    expect(wantsDoor(sora, NOW + 1000)).toBe(true);
    expect(wantsDoor(sora, NOW + ASK_HOLD_MS + 1)).toBe(false);
  });

  it("a helper's question raises its session's hand", () => {
    const r = room();
    expect(applyEvent(r, msg('Kai/builder-4', 'owner', 'request'), NOW)).toEqual([{ kind: 'ask', from: 'Kai', text: 'hi' }, { kind: 'reload' }]);
    expect(mateOf(r, 'Kai')!.needsYou).toBe(11);
  });

  it("the owner's message flies from the owner's desk", () => {
    expect(applyEvent(room(), msg('owner', 'Kaze', 'request'), NOW)).toEqual([{ kind: 'envelope', from: YOU, to: 'Kaze', owner: true }, { kind: 'reload' }]);
  });
});

describe('the raised hand follows loom, not the feed', () => {
  const kai = (needs: number) => {
    const snap = sixRoom().snapshot;
    return { ...snap, members: snap.members.map((m) => (m.handle === 'Kai' ? { ...m, status: 'idle', needs_you: needs || undefined } : m)) };
  };

  it("the owner's reply re-reads the snapshot, and an answered question lowers the hand", () => {
    const r = fromSnapshot(kai(1), NOW);
    expect(wantsDoor(mateOf(r, 'Kai')!, NOW + ASK_HOLD_MS + 1)).toBe(true);
    const cues = applyEvent(r, msg('owner', 'Kai', 'reply', 'yes'), NOW);
    expect(cues).toContainEqual({ kind: 'reload' });
    const after = fromSnapshot(kai(0), NOW, r);
    expect(needsYouTotal(after)).toBe(needsYouTotal(r) - 1);
    expect(wantsDoor(mateOf(after, 'Kai')!, NOW + ASK_HOLD_MS + 1)).toBe(false);
  });

  it('a question opened or answered off the feed (a decision) re-reads the snapshot', () => {
    const r = fromSnapshot(kai(2), NOW);
    expect(applyEvent(r, ev({ kind: 'needs_you', who: 'Kai' }), NOW)).toEqual([{ kind: 'reload' }]);
    expect(mateOf(fromSnapshot(kai(0), NOW, r), 'Kai')!.needsYou).toBe(0);
  });

  it('an hour of quiet keeps the count loom last said, never more', () => {
    const r = fromSnapshot(kai(1), NOW);
    applyEvent(r, msg('Kai', 'owner', 'request', 'and this?'), NOW);
    applyFeed(r, { events: [], next_seq: r.seq, presence: [{ handle: 'Kai', status: 'idle', since: '' }] }, NOW + 3_600_000);
    expect(mateOf(r, 'Kai')!.needsYou).toBe(1);
  });
});

describe('applyEvent: helpers and status', () => {
  it('a new run walks in to the first free seat, then the room is read again', () => {
    const r = room();
    expect(applyEvent(r, ev({ kind: 'run.started', who: 'Kaze/designer-20' }), NOW)).toEqual([{ kind: 'arrive', helper: 'Kaze/designer-20' }, { kind: 'reload' }]);
    expect(mateOf(r, 'Kaze')!.helpers).toMatchObject([{ name: 'designer-20', kind: 'designer', seat: 0, status: 'busy' }]);
  });

  it('a seventh helper has no seat and is not drawn', () => {
    const r = room();
    expect(applyEvent(r, ev({ kind: 'run.started', who: 'Kai/builder-99' }), NOW)).toEqual([{ kind: 'reload' }]);
    expect(mateOf(r, 'Kai')!.helpers).toHaveLength(6);
  });

  it('an ended run waves goodbye and frees its seat', () => {
    const r = room();
    expect(applyEvent(r, ev({ kind: 'run.ended', who: 'Haru/reviewer-49' }), NOW)).toEqual([{ kind: 'leave', helper: 'Haru/reviewer-49' }]);
    expect(mateOf(r, 'Haru')!.helpers.map((h) => h.name)).toEqual(['builder-18']);
  });

  it('presence turns a roommate busy, and a helper with nothing running goes for coffee', () => {
    const r = room();
    const cues = applyFeed(r, { events: [], next_seq: r.seq, presence: [{ handle: 'Kaze', status: 'busy' }, { handle: 'Haru/builder-18', status: 'idle' }] }, NOW);
    expect(cues).toEqual([{ kind: 'status', who: 'Kaze' }, { kind: 'status', who: 'Haru/builder-18' }]);
    expect(mateOf(r, 'Kaze')!.status).toBe('busy');
    expect(wantsCoffee(mateOf(r, 'Haru')!.helpers[0])).toBe(true);
  });

  it('busy types, idle leans, long idle and quiet doze', () => {
    const at = (min: number) => new Date(NOW - min * 60_000).toISOString();
    expect(poseOf('busy', at(90), NOW)).toBe('type');
    expect(poseOf('idle', at(5), NOW)).toBe('lean');
    expect(poseOf('idle', at(45), NOW)).toBe('sleep');
    expect(poseOf('quiet', at(1), NOW)).toBe('sleep');
  });
});

describe('applyFeed', () => {
  it('skips events the room already has and moves its seq on', () => {
    const r = room();
    const old = msg('Kai', 'Shiro', 'request');
    old.seq = r.seq;
    const fresh = msg('Kai', 'Shiro', 'request');
    expect(applyFeed(r, { events: [old, fresh], next_seq: fresh.seq + 1, presence: [] }, NOW)).toHaveLength(1);
    expect(r.seq).toBe(fresh.seq + 1);
  });

  it('a reset reads the snapshot again', () => {
    expect(applyFeed(room(), { events: [], next_seq: 0, presence: [], reset: true }, NOW)).toEqual([{ kind: 'reload' }]);
  });
});

describe('desks', () => {
  it('a pin onto a taken desk swaps the two', () => {
    const r = room();
    const kai = { ...mateOf(r, 'Kai')!.desk };
    const shiro = { ...mateOf(r, 'Shiro')!.desk };
    const cues = moveDesk(r, 'Kai', { ...shiro, pinned: true });
    expect(mateOf(r, 'Kai')!.desk).toEqual({ ...shiro, pinned: true });
    expect(mateOf(r, 'Shiro')!.desk).toEqual({ ...kai, pinned: false });
    expect(cues.map((c) => c.kind === 'desk' && c.who)).toEqual(['Kai', 'Shiro']);
  });

  it("the swap goes where loom's event says", () => {
    const r = room();
    const shiro = { ...mateOf(r, 'Shiro')!.desk };
    const away = { x: 99, z: 99, pinned: false };
    applyEvent(r, ev({ kind: 'room.desk_pinned', who: 'Kai', desk: { ...shiro, pinned: true }, swapped: { handle: 'Shiro', desk: away } }), NOW);
    expect(mateOf(r, 'Shiro')!.desk).toEqual(away);
  });

  it('the desk loom names makes way, not the one nearest the pin', () => {
    const r = room();
    const shiro = { ...mateOf(r, 'Shiro')!.desk };
    const ren = { ...mateOf(r, 'Ren')!.desk };
    applyEvent(r, ev({ kind: 'room.desk_pinned', who: 'Kai', desk: { ...shiro, pinned: true }, swapped: { handle: 'Ren', desk: { x: 0, z: 0, pinned: false } } }), NOW);
    expect(mateOf(r, 'Ren')!.desk).toEqual({ x: 0, z: 0, pinned: false });
    expect(mateOf(r, 'Shiro')!.desk).toEqual(shiro);
    expect(ren).not.toEqual(mateOf(r, 'Ren')!.desk);
  });

  it('a pin to a free desk moves only that roommate', () => {
    const r = room();
    const before = r.mates.map((m) => ({ ...m.desk }));
    expect(moveDesk(r, 'Ren', { x: 0, z: 0, pinned: true })).toHaveLength(1);
    expect(r.mates.slice(0, 5).map((m) => m.desk)).toEqual(before.slice(0, 5));
  });

  it('an echo of a pin already drawn changes nothing', () => {
    const r = room();
    const d = { ...mateOf(r, 'Kai')!.desk };
    expect(moveDesk(r, 'Kai', d)).toEqual([]);
  });

  it("unpinning keeps the desk where it is; a lapsed pin frees an away session's lot", () => {
    const r = room((s) => (s.away = [{ handle: 'Gone', desk: { x: 0, z: 13.2, pinned: true } }]));
    moveDesk(r, 'Kai', { ...mateOf(r, 'Kai')!.desk, pinned: true });
    applyEvent(r, ev({ kind: 'room.desk_unpinned', who: 'Kai' }), NOW);
    expect(mateOf(r, 'Kai')!.desk.pinned).toBe(false);
    expect(r.held).toHaveLength(1);
    applyEvent(r, ev({ kind: 'room.desk_unpinned', who: 'Gone', why: 'lapsed' }), NOW);
    expect(r.held).toHaveLength(0);
  });

  it('diff names moved desks and helpers that came or went', () => {
    const a = room();
    const b = room();
    moveDesk(b, 'Ren', { x: 0, z: 0, pinned: true });
    mateOf(b, 'Haru')!.helpers.pop();
    const kinds = diff(a, b).map((c) => c.kind);
    expect(kinds).toContain('desk');
    expect(kinds).toContain('leave');
  });
});

describe('nextWallChange', () => {
  it('is when an ask stops waving, then when its wait at the door ends', () => {
    const r = room();
    for (const m of r.mates) m.status = 'busy';
    mateOf(r, 'Kai')!.askedAt = NOW;
    expect(nextWallChange(r, NOW)).toBe(NOW + WAVE_MS);
    expect(nextWallChange(r, NOW + WAVE_MS)).toBe(NOW + ASK_HOLD_MS);
    expect(nextWallChange(r, NOW + ASK_HOLD_MS)).toBe(Infinity);
  });

  it('is when an idle roommate dozes off', () => {
    const r = room();
    for (const m of r.mates) m.status = 'busy';
    const kaze = mateOf(r, 'Kaze')!;
    kaze.status = 'idle';
    kaze.since = new Date(NOW).toISOString();
    expect(nextWallChange(r, NOW)).toBe(NOW + RESTING_MS);
  });
});
