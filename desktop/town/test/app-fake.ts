// The app's own page (`src/main.ts`, as the Mac app loads it) over a fake bridge, for the budget checks: the GPU
// meter and the fake town go in first, then the app's entry is loaded and starts as it would in the app's web
// view. Query keys: `n=<residents>`, plus the app's own `theme` and `rm`.
import { bigTown } from '../src/town/fixture';
import { fixtureNamed } from './fixture';
import { installFakeTown } from './fake-town';
import { installGpuMeter } from './gpu-meter';

const q = new URLSearchParams(location.search);
const w = window as unknown as { gpuMeter: unknown };
w.gpuMeter = installGpuMeter(window);
installFakeTown(window, bigTown(Number(q.get('n') ?? 200)), fixtureNamed('six')!.snapshot);
// a static import would run the app before the fake bridge exists
void import('../src/main');
