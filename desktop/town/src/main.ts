// The town in the app: the Mac app's Room view loads this page from its resources and talks to loom through its
// `room` message handler. Query keys: `theme=dark|light` and `rm=1` (reduced motion), the window's look at load;
// `hour` (local, 0 to 24), `power=battery|ac` and `lp=1` (Low Power Mode); the owner's settings `look`, `tier` and
// `ambient`, which the app keeps in its preferences and is asked to keep again when they change; `dock=1` when the
// app shows conversations beside the town.
import './office.css';
import './town/town.css';
import { OfficePage } from './page';
import { hourOf } from './town/clock';
import { TownPage } from './town/page';
import { prefsOf } from './town/prefs';
import { TownStage } from './town/stage';
import { townTransport } from './town/transport';
import { bridgeTransport } from './transport';

interface AppWindow {
  /** Room's dock shows a session's conversation: the town picks its resident. */
  loomTown?: { focus(session: string): void; act(kind: string, resident: string): void };
  loomOffice?: {
    look(night: boolean, reduced: boolean): void;
    /** The app's minute tick: the local hour and the power state. */
    clock(hour: number, battery: boolean, lowPower: boolean): void;
  };
}

const q = new URLSearchParams(location.search);
const target = document.getElementById('room')!;
const night = q.has('theme') ? q.get('theme') === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches;
const reduced = q.get('rm') === '1' || matchMedia('(prefers-reduced-motion: reduce)').matches;
// `dock=1`: the app shows conversations in a dock beside the town
const dock = q.get('dock') === '1';
const power = { battery: q.get('power') === 'battery', lowPower: q.get('lp') === '1' };
// the app loads the page stopped after its process died three times in ten minutes: the list, no WebGL
const stopped = q.get('stopped') === '1';

try {
  const bridge = bridgeTransport();
  let inside: OfficePage | null = null;
  const page = new TownPage(target, {
    // a resident's conversation opens in the app's dock
    transport: townTransport(bridge.call, (id) => bridge.open(id), bridge.subscribe),
    dock,
    escape: () => bridge.escape(),
    picked: (facts) => bridge.picked(facts),
    night,
    reduced,
    prefs: prefsOf(q),
    // the app keeps the owner's settings; the web view itself stores nothing between launches
    savePrefs: (p) => void bridge.call('town.prefs.set', { ...p }).catch(() => {}),
    hour: hourOf(q),
    power,
    stage: (host, hooks) => (stopped ? null : new TownStage(host, hooks)),
    reopen: stopped ? () => void bridge.call('town.reopen', {}).catch(() => {}) : undefined,
    // a home's inside is the office, drawn with the town's own WebGL context
    inside: (_r, host) => {
      const gl = page.stage?.lend(host);
      inside = new OfficePage(host, { transport: bridge, night: page.night, reduced: page.calm, gl, onopen: (m) => bridge.open(m.session) });
      return () => {
        inside?.destroy();
        inside = null;
        page.stage?.reclaim();
      };
    },
  });
  (window as unknown as AppWindow).loomTown = {
    focus: (session) => page.focus(String(session)),
    act: (kind, resident) => {
      if (kind === 'pick' || kind === 'inside' || kind === 'unpin') page.act(kind, String(resident));
    },
  };
  // the app follows the window's appearance and reduce-motion setting
  (window as unknown as AppWindow).loomOffice = {
    look: (n, r) => {
      page.setTheme(n, r);
      inside?.setLook(page.night, r);
    },
    clock: (hour, battery, lowPower) => page.setClock(hour, { battery, lowPower }),
  };
} catch (e) {
  target.textContent = `The town runs inside the loom app: ${e instanceof Error ? e.message : String(e)}`;
}
