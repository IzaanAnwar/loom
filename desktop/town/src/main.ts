// The town in the app: the Mac app's Room view loads this page from its resources and talks to loom through its
// `room` message handler. Query keys: `theme=dark|light` and `rm=1` (reduced motion), the window's look at load.
import './office.css';
import './town/town.css';
import { OfficePage } from './page';
import { TownPage } from './town/page';
import { TownStage } from './town/stage';
import { townTransport } from './town/transport';
import { bridgeTransport } from './transport';

interface AppWindow {
  loomOffice?: { look(night: boolean, reduced: boolean): void };
}

const q = new URLSearchParams(location.search);
const target = document.getElementById('room')!;
const night = q.has('theme') ? q.get('theme') === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches;
const reduced = q.get('rm') === '1' || matchMedia('(prefers-reduced-motion: reduce)').matches;

try {
  const bridge = bridgeTransport();
  let inside: OfficePage | null = null;
  const page = new TownPage(target, {
    // "Talk to" asks the app to show the resident's conversation
    transport: townTransport(bridge.call, (id) => bridge.open(id)),
    night,
    reduced,
    stage: (host, hooks) => new TownStage(host, { ...hooks, night, reduced }),
    // a home's inside is the office
    inside: (_r, host) => {
      inside = new OfficePage(host, { transport: bridge, night: page.night, reduced: page.calm, onopen: (m) => bridge.open(m.session) });
      return () => {
        inside?.destroy();
        inside = null;
      };
    },
  });
  // the app follows the window's appearance and reduce-motion setting
  (window as unknown as AppWindow).loomOffice = {
    look: (n, r) => {
      page.setLook(n, r);
      inside?.setLook(n, r);
    },
  };
} catch (e) {
  target.textContent = `The town runs inside the loom app: ${e instanceof Error ? e.message : String(e)}`;
}
