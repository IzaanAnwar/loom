// The office in the app: the Mac app's Room view loads this page from its resources and talks to loom through its
// `room` message handler. Query keys: `theme=dark|light` and `rm=1` (reduced motion), the window's look at load.
import { mount } from 'svelte';
import OfficeView from './OfficeView.svelte';
import type { Mate } from './roster';
import { bridgeTransport } from './transport';

interface AppWindow {
  loomOffice?: { look(night: boolean, reduced: boolean): void };
}

const q = new URLSearchParams(location.search);
const target = document.getElementById('room')!;
const look = $state({
  night: q.has('theme') ? q.get('theme') === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches,
  reduced: q.get('rm') === '1' || matchMedia('(prefers-reduced-motion: reduce)').matches,
});

// the app follows the window's appearance and reduce-motion setting
(window as unknown as AppWindow).loomOffice = {
  look(night, reduced) {
    look.night = night;
    look.reduced = reduced;
  },
};

try {
  const transport = bridgeTransport();
  mount(OfficeView, {
    target,
    props: {
      transport,
      // "Open conversation" asks the app to show the session's chat
      onopen: (m: Mate) => transport.open(m.session),
      get night() {
        return look.night;
      },
      get reduced() {
        return look.reduced;
      },
    },
  });
} catch (e) {
  target.textContent = `The office runs inside the loom app: ${e instanceof Error ? e.message : String(e)}`;
}
