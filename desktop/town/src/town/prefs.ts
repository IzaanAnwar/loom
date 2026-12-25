// The town's settings the owner picks in ⌘K: the look, the quality tier and ambient motion. The app keeps them in
// its own preferences (the web view stores nothing between launches) and hands them back in the page's address.
import type { LookName } from './look';
import { isTier } from './pipeline';
import type { Ambient, TierChoice } from './stage';

export interface Prefs {
  look: LookName;
  tier: TierChoice;
  ambient: Ambient;
}

export const DEFAULT_PREFS: Prefs = { look: 'blocks', tier: 'auto', ambient: 'attended' };

const isLook = (v: unknown): v is LookName => v === 'blocks' || v === 'smooth';
const isTierChoice = (v: unknown): v is TierChoice => v === 'auto' || isTier(v);
const isAmbient = (v: unknown): v is Ambient => v === 'attended' || v === 'always' || v === 'off';

/** The settings in a page address (`look`, `tier`, `ambient`); anything unknown falls back to the default. */
export function prefsOf(q: URLSearchParams): Prefs {
  const look = q.get('look'),
    tier = q.get('tier'),
    ambient = q.get('ambient');
  return {
    look: isLook(look) ? look : DEFAULT_PREFS.look,
    tier: isTierChoice(tier) ? tier : DEFAULT_PREFS.tier,
    ambient: isAmbient(ambient) ? ambient : DEFAULT_PREFS.ambient,
  };
}

/** The next ambient setting in ⌘K's cycle. */
export const nextAmbient = (a: Ambient): Ambient => (a === 'attended' ? 'always' : a === 'always' ? 'off' : 'attended');
