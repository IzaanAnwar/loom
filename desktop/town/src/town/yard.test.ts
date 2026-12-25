import { describe, expect, it } from 'vitest';
import { yardLine } from './yard';

describe('the workshop yard', () => {
  const yard = { slots: 1, used: 1, spent: 12, budget: 72, push: false };

  it('draws the share of the day spent from the minutes loom sends', () => {
    expect(yardLine(yard, 'en-GB')).toBe('12 of 72 builder-minutes today (17%) · 1 of 1 plot in use');
    expect(yardLine({ ...yard, spent: 0, used: 0, slots: 2 }, 'en-GB')).toBe('0 of 72 builder-minutes today (0%) · 0 of 2 plots in use');
    // a budget of zero reads as nothing spent, never a division by zero
    expect(yardLine({ ...yard, budget: 0 }, 'en-GB')).toMatch(/\(0%\)/);
  });

  it('says when the oldest counted run leaves the day, when loom sends it', () => {
    const at = new Date(2026, 11, 24, 14, 5).toISOString();
    expect(yardLine({ ...yard, next_drop_at: at }, 'en-GB')).toMatch(/ · frees from 14:05$/);
    expect(yardLine({ ...yard, next_drop_at: 'not a time' }, 'en-GB')).not.toMatch(/frees/);
  });
});
