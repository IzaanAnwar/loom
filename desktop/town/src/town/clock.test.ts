import { describe, expect, it } from 'vitest';
import { clockLine, hourOf, isNightHour, phaseOf, skyMark } from './clock';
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

describe('the owner’s settings', () => {
  it('takes known values from the address and falls back on anything else', () => {
    expect(prefsOf(new URLSearchParams('look=smooth&tier=low&ambient=off'))).toEqual({ look: 'smooth', tier: 'low', ambient: 'off' });
    expect(prefsOf(new URLSearchParams('look=neon&tier=ultra&ambient=loud'))).toEqual(DEFAULT_PREFS);
  });

  it('cycles ambient motion through its three settings', () => {
    expect([nextAmbient('attended'), nextAmbient('always'), nextAmbient('off')]).toEqual(['always', 'off', 'attended']);
  });
});
