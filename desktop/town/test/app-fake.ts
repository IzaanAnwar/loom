// The app's own page (`src/main.ts`, as the Mac app loads it) over a fake bridge, for the budget checks: this
// module runs first, installs the GPU meter and the fake town, then the app's entry starts as it would in the
// app's web view. Query keys: `n=<residents>`, plus the app's own `theme` and `rm`.
import { bigTown } from '../src/town/fixture';
import { fixtureNamed } from './fixture';
import { installFakeTown } from './fake-town';
import { installGpuMeter } from './gpu-meter';

const q = new URLSearchParams(location.search);
const w = window as unknown as { gpuMeter: unknown };
w.gpuMeter = installGpuMeter(window);
installFakeTown(window, bigTown(Number(q.get('n') ?? 200)), fixtureNamed('six')!.snapshot);
