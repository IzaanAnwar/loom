// The test page: the town (or, with `page=office`, the office) over a fake bridge. Query keys: `town=small|big|owner`,
// `n=<residents>` (big town), `view=city|district:<id>|home:<resident id>`, `select=<resident id>`,
// `theme=dark|light`, `rm=1` (reduced motion), `nogl=1` (no WebGL), `old=1` (a loom without the town feed),
// `hour=<0-24>` (10:30 by default, so every run draws the same light), and the app's settings `look`, `tier`,
// `ambient`. A setting changed in ⌘K is kept in session storage, standing in for the app's preferences.
// Office keys: see `office-page.ts`.
import '../src/office.css';
import '../src/town/town.css';
import { OfficePage } from '../src/page';
import { bigTown, ownerNeeds, ownerTown, smallTown } from '../src/town/fixture';
import { TownPage } from '../src/town/page';
import { hourOf } from '../src/town/clock';
import { prefsOf, type Prefs } from '../src/town/prefs';
import { TownStage } from '../src/town/stage';
import { paintAtlas, TILE } from '../src/town/voxel/atlas';
import { townTransport } from '../src/town/transport';
import { bridgeTransport } from '../src/transport';
import { installFakeTown } from './fake-town';
import { fixtureNamed, playerOf } from './fixture';
import { officeHarness } from './office-page';

const q = new URLSearchParams(location.search);
const night = q.get('theme') === 'dark';
const reduced = q.get('rm') === '1';
const old = q.get('old') === '1';
// a view without WebGL: every context request fails, as on a GPU the browser refuses
if (q.get('nogl') === '1') HTMLCanvasElement.prototype.getContext = () => null;
const target = document.getElementById('room')!;
const w = window as unknown as { officePage?: OfficePage; townPage?: TownPage; opened?: string; reopened?: number; escaped?: number; picked?: unknown; clockHour?: number };

if (q.get('page') === 'office') {
  officeHarness(q, target);
} else {
  // `atlas=1`: the block look's atlas alone, to check that every cell holds its own tile
  if (q.get('atlas') === '1') {
    const c = paintAtlas().image as HTMLCanvasElement;
    c.id = 'atlas';
    document.body.append(c);
    (w as unknown as { atlasTile: typeof TILE }).atlasTile = TILE;
  }
  const PREFS = 'town.prefs';
  const kept = sessionStorage.getItem(PREFS);
  const prefs: Prefs = { ...prefsOf(q), ...(kept ? (JSON.parse(kept) as Partial<Prefs>) : {}) };
  for (const k of ['look', 'tier', 'ambient'] as const) if (q.has(k)) Object.assign(prefs, { [k]: prefsOf(q)[k] });
  const which = q.get('town');
  const town = which === 'big' ? bigTown(Number(q.get('n') ?? 200)) : which === 'owner' ? ownerTown() : smallTown();
  const fake = installFakeTown(window, town, fixtureNamed('six')!.snapshot, { oldLoom: old });
  if (which === 'owner') fake.needs = ownerNeeds();
  const bridge = bridgeTransport();
  const page = new TownPage(target, {
    transport: townTransport(bridge.call, (id) => (w.opened = id), bridge.subscribe),
    // `dock=1`: the app's Room, a resident's conversation opening beside the town
    dock: q.get('dock') === '1',
    // an Esc the town left to the app
    escape: () => (w.escaped = (w.escaped ?? 0) + 1),
    picked: (facts) => (w.picked = facts),
    night,
    reduced,
    capture: true,
    prefs,
    savePrefs: (p) => sessionStorage.setItem(PREFS, JSON.stringify(p)),
    hour: hourOf(q, 10.5),
    // `release=<ms>`: how long hidden before the town lets go of its context
    releaseAfterMs: q.has('release') ? Number(q.get('release')) : undefined,
    // a fixed day at the page's hour, so every shot shows the same clock
    now: () => {
      // `clockHour`: a test moves the device clock with the app's minute tick
      const hour = w.clockHour ?? hourOf(q, 10.5);
      return new Date(2026, 11, 24, Math.floor(hour), Math.round((hour % 1) * 60));
    },
    // `stopped=1`: the app's page after repeated crashes, the list with a Reopen
    stage: (host, hooks) => (q.get('stopped') === '1' ? null : new TownStage(host, { ...hooks, capture: true })),
    reopen: q.get('stopped') === '1' ? () => (w.reopened = (w.reopened ?? 0) + 1) : undefined,
    inside: (_r, host) => {
      // the office's six-roommate room, frozen at 8 s like the office's own screenshots
      const six = fixtureNamed('six')!;
      const gl = page.stage?.lend(host);
      const office = new OfficePage(host, { transport: bridge, player: playerOf(six), frozenAt: 8, night, reduced, hour: 16.8, capture: true, gl });
      return () => {
        office.destroy();
        page.stage?.reclaim();
      };
    },
  });
  w.townPage = page;
  const view = q.get('view');
  const select = q.get('select');
  // the camera goes to the asked view once the town has loaded
  const ready = () => {
    if (!page.model) return void requestAnimationFrame(ready);
    if (select) page.select({ kind: 'resident', id: select }, true);
    if (view?.startsWith('district:')) page.stage?.go({ kind: 'district', id: view.slice(9) }, true);
    else if (view?.startsWith('home:')) page.stage?.go({ kind: 'home', id: view.slice(5) }, true);
    else if (view === 'city') page.stage?.go({ kind: 'city' }, true);
  };
  ready();
}
