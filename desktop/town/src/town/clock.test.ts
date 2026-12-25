import { describe, expect, it } from 'vitest';
import { ago, clockLine, day, hourOf, ISO_TIME, isNightHour, phaseOf, residentMinutes, skyMark, when } from './clock';
import { DEFAULT_PREFS, nextAmbient, prefsOf } from './prefs';

describe('the hour', () => {
  it('the clock comes from the device, in the owner’s locale', () => {
    const d = new Date(2026, 11, 24, 10, 30);
    expect(clockLine(d, 'en-GB')).toBe('Thu 24 Dec · 10:30');
    expect(clockLine(d, 'en-US')).toBe('Thu Dec 24 · 10:30 AM');
  });

  it('shows the moon after dusk, not the sun', () => {
    expect(skyMark({ storm: false, clouds: 0, night: false, hour: 21.5 })).toBe('moon');
    expect(skyMark({ storm: false, clouds: 0, night: true, hour: 12 })).toBe('moon');
    expect(skyMark({ storm: false, clouds: 0, night: false, hour: 12 })).toBe('sun');
    expect(skyMark({ storm: false, clouds: 0, night: false, hour: 18.8 })).toBe('sunset');
    // trouble shows first, day or night
    expect(skyMark({ storm: true, clouds: 2, night: true, hour: 22 })).toBe('storm');
    expect(skyMark({ storm: false, clouds: 1, night: true, hour: 22 })).toBe('cloud');
  });

  it('night falls at dusk and lifts at dawn', () => {
    expect([5.9, 6, 19.7, 19.75, 23].map(isNightHour)).toEqual([true, false, false, true, true]);
  });

  it('has five light phases, and minutes inside one are the same light', () => {
    expect([5, 7, 12, 17.5, 19, 21].map(phaseOf)).toEqual(['night', 'dawn', 'day', 'golden', 'dusk', 'night']);
    expect(phaseOf(10.5)).toBe(phaseOf(10.5 + 1 / 60));
    expect(phaseOf(8.49)).not.toBe(phaseOf(8.5));
    expect(phaseOf(24 + 12)).toBe('day');
  });

  it('reads the hour from the address, else now', () => {
    expect(hourOf(new URLSearchParams('hour=21.5'), 9)).toBe(21.5);
    expect(hourOf(new URLSearchParams('hour=25'), 9)).toBe(9);
    expect(hourOf(new URLSearchParams('hour=x'), 9)).toBe(9);
    expect(hourOf(new URLSearchParams(''), 9)).toBe(9);
  });
});

describe('times the core sends as epoch seconds', () => {
  const now = Date.UTC(2026, 11, 24, 10, 30);
  const at = (mins: number) => now / 1000 - mins * 60;

  it('ages an action from the device clock', () => {
    expect([ago(at(0), now), ago(at(0.9), now), ago(at(1), now), ago(at(59), now)]).toEqual(['just now', 'just now', '1 min ago', '59 min ago']);
    expect([ago(at(60), now), ago(at(23 * 60 + 59), now), ago(at(48 * 60), now)]).toEqual(['1 h ago', '23 h ago', '2 d ago']);
    // a device clock behind the core's never reads as the future
    expect(ago(at(-5), now)).toBe('just now');
  });

  it('works out a block’s resident-minutes from its stops and their mean start', () => {
    expect(residentMinutes({ stopped: 3, since: at(20) }, now)).toBe(60);
    expect(residentMinutes({ stopped: 1, since: at(26) }, now)).toBe(26);
    expect(residentMinutes({ stopped: 0, since: at(26) }, now)).toBe(0);
    expect(residentMinutes({ stopped: 2, since: at(-3) }, now)).toBe(0);
  });
});

describe('the owner’s settings', () => {
  it('takes known values from the address and falls back on anything else', () => {
    expect(prefsOf(new URLSearchParams('look=smooth&tier=low&ambient=off'))).toEqual({ look: 'smooth', tier: 'low', ambient: 'off' });
    expect(prefsOf(new URLSearchParams('look=neon&tier=ultra&ambient=loud'))).toEqual(DEFAULT_PREFS);
  });

  it('cycles ambient motion through its three settings', () => {
    expect([nextAmbient('attended'), nextAmbient('always'), nextAmbient('off')]).toEqual(['always', 'off', 'attended']);
  });
});

describe('loom times on a card', () => {
  const now = new Date(2026, 11, 24, 10, 30);
  const iso = (d: Date) => d.toISOString();
  it('shows the time today, the day and time this year, the date before', () => {
    expect(when(iso(new Date(2026, 11, 24, 9, 58)), now, 'en-GB')).toBe('09:58');
    expect(when(iso(new Date(2026, 11, 22, 10, 14)), now, 'en-GB')).toBe('22 Dec 10:14');
    expect(when(iso(new Date(2025, 10, 2, 8, 0)), now, 'en-GB')).toBe('2 Nov 2025');
    expect(day(iso(new Date(2026, 11, 19, 8, 0)), now, 'en-GB')).toBe('19 Dec');
  });
  it('never shows ISO text, and leaves words alone', () => {
    expect(ISO_TIME.test(when('2026-12-24T10:38:49.885Z', now))).toBe(false);
    expect(when('yesterday', now)).toBe('yesterday');
    expect(when(undefined, now)).toBe('');
  });
});
