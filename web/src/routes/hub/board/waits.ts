import type { Card } from '../../../lib/hub-types';

/** What holds a card, in one line: the first wait ("Waiting on Bo's decision"), how many more, and all of them. */
export function waitLine(card: Card, name: (id: string) => string): { text: string; more: number; all: string } | null {
  const lines: string[] = [];
  for (const w of card.waiting) {
    const who = w.kind === 'external' ? w.who : w.kind === 'owner' ? `${name(w.who)}'s decision` : name(w.who);
    lines.push(`Waiting on ${who}: ${w.what}`);
  }
  if (card.paused && !card.paused.met_at) lines.push(`Paused until ${card.paused.text}`);
  if (!lines.length) return null;
  return { text: lines[0].split(': ')[0], more: lines.length - 1, all: lines.join('\n') };
}
