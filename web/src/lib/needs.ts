import type { NowCard } from './types';

/** The owner's asks in the one order every Needs-you list shows (LOOM-579, LOOM-611): gates and approvals, then
 *  questions, then tasks, each oldest first as the server sends them. */
export type AskGroup = { key: 'gates' | 'questions' | 'tasks'; label: string; one: string; cards: NowCard[] };

export function askGroups(cards: NowCard[]): AskGroup[] {
  const gate = (c: NowCard) => c.gate_for != null || c.kind === 'approval' || c.kind === 'review';
  const task = (c: NowCard) => c.kind === 'task' || c.kind === 'command';
  return [
    { key: 'gates' as const, label: 'Gates and approvals', one: 'gate or approval', cards: cards.filter(gate) },
    { key: 'questions' as const, label: 'Questions', one: 'question', cards: cards.filter((c) => !gate(c) && !task(c)) },
    { key: 'tasks' as const, label: 'Tasks for you', one: 'task', cards: cards.filter((c) => !gate(c) && task(c)) },
  ].filter((g) => g.cards.length > 0);
}
