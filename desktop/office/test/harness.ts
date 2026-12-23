// The test page: the office over a fake bridge, with a fixed room played in stage time. Query keys: `fixture=six|
// twenty`, `theme=dark|light`, `rm=1` (reduced motion), `at=<secs>` (one frozen frame), `nogl=1` (no WebGL),
// `live=1` (the bridge's feed, no fixed play) and `old=1` (a loom without the room map).
import '../src/office.css';
import { OfficePage } from '../src/page';
import { bridgeTransport } from '../src/transport';
import { installFakeBridge } from './fake-bridge';
import { fixtureNamed, playerOf } from './fixture';

const q = new URLSearchParams(location.search);
const fixture = fixtureNamed(q.get('fixture') ?? 'six')!;
installFakeBridge(window, fixture.snapshot, q.get('old') === '1');
// a view without WebGL: every context request fails, as on a GPU the browser refuses
if (q.get('nogl') === '1') HTMLCanvasElement.prototype.getContext = () => null;
const at = q.get('at');
const live = q.get('live') === '1';

const page = new OfficePage(document.getElementById('room')!, {
  transport: bridgeTransport(),
  player: live ? undefined : playerOf(fixture),
  // late afternoon, so every run draws the same light
  hour: 16.8,
  night: q.get('theme') === 'dark',
  reduced: q.get('rm') === '1',
  frozenAt: at === null ? undefined : Number(at),
  capture: true,
  // the app would open the conversation; the test page records whose
  onopen: (m) => ((window as unknown as { opened?: string }).opened = m.handle),
});
(window as unknown as { officePage?: OfficePage }).officePage = page;
