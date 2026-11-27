import type { IconName } from './icons/Icon.svelte';

/** One list of pages for the sidebar, the ⌘K palette and the `g` chords. `more` pages sit under More in the
 *  sidebar; `hidden` ones are reached from the palette, a chord or a link only. */
export interface NavPage {
  href: string;
  label: string;
  icon: IconName;
  chord?: string;
  place: 'main' | 'more' | 'hidden';
}

export const PAGES: NavPage[] = [
  { href: '/', label: 'Home', icon: 'home', chord: 'h', place: 'main' },
  { href: '/now', label: 'Needs you', icon: 'inbox', chord: 'n', place: 'main' },
  { href: '/board', label: 'Board', icon: 'board', chord: 'b', place: 'main' },
  { href: '/room', label: 'Room', icon: 'comment', chord: 'o', place: 'main' },
  { href: '/docs', label: 'Docs', icon: 'doc', chord: 'd', place: 'main' },
  { href: '/train', label: 'Shipping', icon: 'rocket', chord: 'l', place: 'main' },
  { href: '/team', label: 'Team', icon: 'team', chord: 't', place: 'main' },
  { href: '/roadmap', label: 'Roadmap', icon: 'group', chord: 'a', place: 'more' },
  { href: '/feed', label: 'Feed', icon: 'list', chord: 'f', place: 'more' },
  { href: '/progress', label: 'Progress', icon: 'check', chord: 'p', place: 'more' },
  { href: '/digest', label: 'Digest', icon: 'list', chord: 'g', place: 'more' },
  { href: '/insights', label: 'Insights', icon: 'insights', chord: 'i', place: 'more' },
  { href: '/mistakes', label: 'Mistakes', icon: 'flag', chord: 'x', place: 'more' },
  { href: '/coord', label: 'Coordination', icon: 'agent', chord: 'c', place: 'more' },
  { href: '/rules', label: 'Rules', icon: 'check', chord: 'y', place: 'more' },
  { href: '/search', label: 'Search', icon: 'search', chord: '/', place: 'more' },
  { href: '/settings', label: 'Settings', icon: 'view', chord: 's', place: 'more' },
  { href: '/planned', label: 'Planned', icon: 'clock', chord: 'w', place: 'hidden' },
  { href: '/releases', label: 'Releases', icon: 'release', chord: 'r', place: 'hidden' },
  { href: '/my', label: 'My work', icon: 'me', chord: 'm', place: 'hidden' },
  { href: '/overview', label: 'Overview', icon: 'view', chord: 'v', place: 'hidden' },
  { href: '/agents', label: 'Agents', icon: 'agent', place: 'hidden' },
  { href: '/learning', label: 'Learning', icon: 'insights', chord: 'e', place: 'hidden' },
  { href: '/review', label: 'Review profiles', icon: 'check', place: 'hidden' },
];

/** `g <key>` → page. */
export const CHORDS: Record<string, string> = Object.fromEntries(PAGES.filter((p) => p.chord).map((p) => [p.chord!, p.href]));
