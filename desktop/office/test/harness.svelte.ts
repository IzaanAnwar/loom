// The test page: the office over a fake bridge, with a fixed room played in stage time. Query keys: `fixture=six|
// twenty`, `theme=dark|light`, `rm=1` (reduced motion) and `at=<secs>` (one frozen frame).
import { mount } from 'svelte';
import OfficeView from '../src/OfficeView.svelte';
import { bridgeTransport } from '../src/transport';
import { installFakeBridge } from './fake-bridge';
import { fixtureNamed, playerOf } from './fixture';

const q = new URLSearchParams(location.search);
const fixture = fixtureNamed(q.get('fixture') ?? 'six')!;
installFakeBridge(window, fixture.snapshot);
const at = q.get('at');

mount(OfficeView, {
  target: document.getElementById('room')!,
  props: {
    transport: bridgeTransport(),
    player: playerOf(fixture),
    // late afternoon, so every run draws the same light
    hour: 16.8,
    night: q.get('theme') === 'dark',
    reduced: q.get('rm') === '1',
    frozenAt: at === null ? undefined : Number(at),
    // the app would open the conversation; the test page records whose
    onopen: (m) => ((window as unknown as { opened?: string }).opened = m.handle),
  },
});
