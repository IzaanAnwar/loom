// A roommate's look comes from its name, so Kai always looks like Kai. Helpers wear their kind.
// Orange is kept for "needs you": no shirt or accent is orange.

export const HUES = ['#E15D6A', '#2FA7A0', '#4A80DD', '#8C67D6', '#5FAE4E', '#C25AA0', '#5468C9'];
const SKIN = ['#F2D2B6', '#E3B48E', '#C88E63', '#8F5B3F', '#F6DCC6'];
const HAIR = ['#2B211C', '#4A3326', '#1D1D22', '#7A5233', '#B48A5A', '#55555C'];
const ACCENTS = ['#F2C14E', '#E15D6A', '#2FA7A0', '#4A80DD', '#8C67D6', '#7FB8E8'];

export const HAIRSTYLES = ['cap', 'bun', 'bob', 'beanie', 'spiky', 'ponytail'] as const;
export const ACCESSORIES = ['none', 'glasses', 'headphones', 'scarf'] as const;

export type HairStyle = (typeof HAIRSTYLES)[number];
export type Accessory = (typeof ACCESSORIES)[number];
export type Hat = 'hardhat' | 'beret' | null;

export interface Look {
  style: HairStyle;
  accessory: Accessory;
  hat: Hat;
  skin: string;
  hair: string;
  accent: string;
  shirt: string;
}

/** A stable 32-bit hash of a name. */
export function hash(s: string): number {
  let h = 7;
  for (const c of s) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return h;
}

/** The session's colour: a stable hue from its name. */
export function hueOf(session: string): string {
  return HUES[hash(session) % HUES.length];
}

/** The helper's kind from its handle's last part: `Kai/builder-3` is a builder. */
export function kindOf(handle: string): string {
  const last = handle.split('/').pop() ?? handle;
  return last.replace(/-[\w]+$/, '').toLowerCase();
}

/** A shade of `hex` towards white by `t` (0 to 1). */
export function lighten(hex: string, t: number): string {
  const n = parseInt(hex.slice(1), 16);
  const ch = (shift: number) => Math.round(((n >> shift) & 255) + (255 - ((n >> shift) & 255)) * t);
  return `#${[16, 8, 0].map((s) => ch(s).toString(16).padStart(2, '0')).join('')}`.toUpperCase();
}

/** The look for a session (`kind` none) or a helper of `kind` in a session of colour `hue`. */
export function lookOf(handle: string, hue: string, kind?: string): Look {
  const h = hash(handle);
  const look: Look = {
    style: HAIRSTYLES[(h >> 7) % HAIRSTYLES.length],
    accessory: ACCESSORIES[(h >> 11) % ACCESSORIES.length],
    hat: null,
    skin: SKIN[h % SKIN.length],
    hair: HAIR[(h >> 3) % HAIR.length],
    accent: ACCENTS[(h >> 5) % ACCENTS.length],
    shirt: kind ? lighten(hue, 0.28) : hue,
  };
  if (kind) {
    look.accessory = 'none';
    if (kind === 'builder') look.hat = 'hardhat';
    if (kind === 'designer') look.hat = 'beret';
    if (kind === 'reviewer') look.accessory = 'glasses';
    if (kind === 'research' || kind === 'researcher') look.accessory = 'headphones';
  }
  return look;
}
