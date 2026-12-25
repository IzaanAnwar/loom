// What the sky shows, read from loom's roadblocks: a storm over the town while builders wait for disk, rain over each
// district whose CI stopped. The sky draws this list and the top bar names it, so the two never disagree.
import type { TownModel } from './model';
import type { BlockView, DistrictView } from './types';

export interface Sky {
  storm?: BlockView;
  /** Districts in the town with CI stopped; none while a storm covers everything. */
  rain: DistrictView[];
}

export function skyOf(model: TownModel): Sky {
  const blocks = [...model.blocks.values()];
  const storm = blocks.find((b) => b.kind === 'disk' && b.severity === 'stops');
  if (storm) return { storm, rain: [] };
  const rain = blocks.filter((b) => b.kind === 'ci' && b.district && model.districts.has(b.district)).map((b) => model.districts.get(b.district!)!);
  return { rain };
}

/** The top bar's words for the sky: "Storm · disk 1.8 GB", "Rain over Weft: GitHub won't start CI · disk 41 GB",
 *  "Clear". Loom rains only while GitHub still refuses to start jobs in that repo; a red check is no weather. */
export function skyLine(sky: Sky, diskGb?: number): string {
  const disk = diskGb === undefined ? '' : ` · disk ${diskGb} GB`;
  if (sky.storm) return `Storm${disk}`;
  if (sky.rain.length === 1) return `Rain over ${sky.rain[0].name}: GitHub won't start CI${disk}`;
  if (sky.rain.length > 1) return `Rain over ${sky.rain.length} districts: GitHub won't start CI${disk}`;
  return `Clear${disk}`;
}
