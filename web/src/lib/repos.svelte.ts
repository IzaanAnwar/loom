import { api } from './api';

/** `[gh] name_prefixes` from the server: what a repo's short label drops, in order. */
const prefixes = $state<{ list: string[] }>({ list: [] });

export function loadRepoPrefixes(): void {
  api
    .settings()
    .then((s) => void (prefixes.list = s.repo_prefixes ?? []))
    .catch(() => {});
}

/** A repo's short label: no owner, no configured prefixes (`acme/acme-billing` is `billing`). */
export function repoName(repo: string): string {
  let name = repo.replace(/^.*\//, '');
  for (const p of prefixes.list) if (p && name.startsWith(p)) name = name.slice(p.length);
  return name;
}
