import { live } from './live.svelte';

/** Copies `text` and says so in a toast; `label` names it when the text is long. */
export async function copyText(text: string, label = text): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    live.toast(`Copied ${label}`, 'info');
  } catch {
    live.toast(`Couldn't copy ${label}`);
  }
}
