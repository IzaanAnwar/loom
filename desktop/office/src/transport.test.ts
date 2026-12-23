import { describe, expect, it } from 'vitest';
import { NEEDS_ROOM_MAP, bridgeTransport, explain, type BridgeReply } from './transport';

/** A window with the app's `room` handler: it records each call and lets the test answer it. */
function app() {
  const posted: { id: number; op: string; args: Record<string, unknown> }[] = [];
  const win = { webkit: { messageHandlers: { room: { postMessage: (m: (typeof posted)[number]) => posted.push(m) } } } } as unknown as Window & {
    loomRoom: { reply(r: BridgeReply): void; wake(): void };
  };
  return { win, posted };
}

describe('the app bridge', () => {
  it('sends each call with its own id and settles it by that id', async () => {
    const { win, posted } = app();
    const t = bridgeTransport(win);
    const a = t.events(7);
    const b = t.snapshot();
    expect(posted.map((p) => [p.op, p.args])).toEqual([
      ['room.events', { since_seq: 7 }],
      ['room.snapshot', {}],
    ]);
    win.loomRoom.reply({ id: posted[1].id, ok: true, value: { seq: 3 } });
    win.loomRoom.reply({ id: posted[0].id, ok: false, error: 'loom is not open yet' });
    await expect(b).resolves.toEqual({ seq: 3 });
    await expect(a).rejects.toThrow('loom is not open yet');
  });

  it("keeps a hold within loom's 1 to 600 seconds", () => {
    const { win, posted } = app();
    const t = bridgeTransport(win);
    void t.hold(3600);
    void t.hold(0);
    expect(posted.map((p) => p.args.secs)).toEqual([600, 1]);
  });

  it('wakes every reader when the app says loom changed, until it unsubscribes', () => {
    const { win } = app();
    const t = bridgeTransport(win);
    let woke = 0;
    const stop = t.subscribe(() => woke++);
    win.loomRoom.wake();
    stop();
    win.loomRoom.wake();
    expect(woke).toBe(1);
  });

  it('asks the app to open a conversation without waiting for an answer', () => {
    const { win, posted } = app();
    bridgeTransport(win).open('s-1');
    expect(posted).toEqual([{ id: 0, op: 'room.open', args: { session: 's-1' } }]);
  });

  it('refuses to start outside the app', () => {
    expect(() => bridgeTransport({} as Window)).toThrow('the room bridge is not available');
  });
});

describe('a failed call in words for the owner', () => {
  it('a loom without the room map is an update to make, not an error', () => {
    expect(explain(new Error('unknown desktop operation: room.snapshot'))).toBe(NEEDS_ROOM_MAP);
    expect(explain(new Error('no desk for Ren'))).toBe('no desk for Ren');
  });
});
