import type { Event } from './types';

interface Handlers {
  onEvent(e: Event): void;
  /** `resumed` is true when a dropped stream came back, so the caller can refetch what it missed. */
  onState(up: boolean, resumed: boolean): void;
  /** The cookie is gone or wrong; the stream stops instead of retrying. */
  onSignedOut(): void;
}

/**
 * Reads `/api/stream` with fetch rather than EventSource: EventSource only delivers named events to
 * listeners registered per name, and every loom event type is a name. Reconnects from the last seq.
 */
export function openStream(after: number, h: Handlers) {
  let last = after;
  let retry = 2000;
  let connects = 0;

  const handle = (block: string) => {
    let data = '';
    for (const line of block.split('\n')) {
      if (line.startsWith('data:')) data += (data ? '\n' : '') + line.slice(5).trimStart();
      else if (line.startsWith('retry:')) retry = Number(line.slice(6)) || retry;
    }
    if (!data) return;
    const e = JSON.parse(data) as Event;
    if (e.seq > last) {
      last = e.seq;
      h.onEvent(e);
    }
  };

  const connect = async () => {
    try {
      const res = await fetch(`/api/stream?after=${last}`, { headers: { accept: 'text/event-stream' } });
      if (res.status === 401) {
        h.onState(false, false);
        h.onSignedOut();
        return;
      }
      if (!res.ok || !res.body) throw new Error(`stream ${res.status}`);
      h.onState(true, connects++ > 0);
      const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
      let buf = '';
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += value.replaceAll('\r\n', '\n');
        let i: number;
        while ((i = buf.indexOf('\n\n')) >= 0) {
          handle(buf.slice(0, i));
          buf = buf.slice(i + 2);
        }
      }
    } catch {
      // reconnect below
    }
    h.onState(false, false);
    setTimeout(connect, retry);
  };
  void connect();
}
