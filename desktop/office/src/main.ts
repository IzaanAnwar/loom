// The office in the app: the Mac app's Room view loads this page from its resources and talks to loom through its
// `room` message handler. Query keys: `theme=dark|light` and `rm=1` (reduced motion), the window's look at load.
import './office.css';
import { OfficePage } from './page';
import { bridgeTransport } from './transport';

interface AppWindow {
  loomOffice?: { look(night: boolean, reduced: boolean): void };
}

const q = new URLSearchParams(location.search);
const target = document.getElementById('room')!;
const night = q.has('theme') ? q.get('theme') === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches;
const reduced = q.get('rm') === '1' || matchMedia('(prefers-reduced-motion: reduce)').matches;

try {
  const transport = bridgeTransport();
  const page = new OfficePage(target, {
    transport,
    night,
    reduced,
    // "Open conversation" asks the app to show the session's chat
    onopen: (m) => transport.open(m.session),
  });
  // the app follows the window's appearance and reduce-motion setting
  (window as unknown as AppWindow).loomOffice = { look: (n, r) => page.setLook(n, r) };
} catch (e) {
  target.textContent = `The office runs inside the loom app: ${e instanceof Error ? e.message : String(e)}`;
}
