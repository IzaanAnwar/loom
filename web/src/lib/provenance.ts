import type { AnswerFrom } from './types';

/** Where an answer came from, as `ops::decide::describe` says it: "ada on the board", "agent:main in Kaze relaying the owner". */
export function answerSource(f: AnswerFrom): string {
  let who: string;
  switch (f.via) {
    case 'board':
      who = `${f.actor} on the board`;
      break;
    case 'terminal':
      who = `${f.actor} in a terminal`;
      break;
    case 'prompt':
      who = `${f.actor} typing in a session's prompt`;
      break;
    case 'question':
      who = `${f.actor} in the question box`;
      break;
    case 'council':
      who = f.head ? `the council at ${f.head.slice(0, 7)}` : 'the council';
      break;
    case 'import':
      who = `${f.actor} (imported)`;
      break;
    default: {
      const place = f.handle ?? f.session_id?.slice(0, 8);
      who = place ? `${f.actor} in ${place}` : f.actor;
    }
  }
  return f.relayed ? `${who} relaying the owner` : who;
}

/** A context that is a message id or a URL becomes a link. */
export function contextHref(c: string | undefined): string | null {
  if (!c) return null;
  if (/^M-\d+$/.test(c)) return `/room?thread=${encodeURIComponent(c)}`;
  if (/^https?:\/\//.test(c)) return c;
  if (c.startsWith('/')) return c;
  return null;
}
