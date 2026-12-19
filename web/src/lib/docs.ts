/** LOOM-351: what the doc reader adds in the browser to the server's sanitised HTML: highlighted code and mermaid
 *  diagrams. Both libraries load only when a document needs them, so the board's own bundle stays small. */

const MERMAID = 'language-mermaid';

/** hljs names for file extensions it does not know as aliases. */
const LANGUAGE: Record<string, string> = { svelte: 'xml', vue: 'xml', jsonl: 'json', mjs: 'javascript', cjs: 'javascript', mk: 'makefile', kts: 'kotlin' };

export function languageOf(code: Element): string | null {
  const cls = [...code.classList].find((c) => c.startsWith('language-'));
  return cls ? cls.slice('language-'.length) : null;
}

/** Highlights every `pre > code` with a language the common set knows; others stay plain. */
export async function highlight(root: HTMLElement): Promise<void> {
  const blocks = [...root.querySelectorAll<HTMLElement>('pre > code')].filter((c) => !c.classList.contains(MERMAID));
  if (!blocks.length) return;
  const { default: hljs } = await import('highlight.js/lib/common');
  for (const code of blocks) {
    const lang = languageOf(code);
    const name = lang ? (LANGUAGE[lang] ?? lang) : null;
    if (!name || !hljs.getLanguage(name)) continue;
    code.innerHTML = hljs.highlight(code.textContent ?? '', { language: name, ignoreIllegals: true }).value;
    code.classList.add('hljs');
  }
}

function dark(): boolean {
  const set = document.documentElement.dataset.theme;
  return set ? set === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches;
}

let seq = 0;

/** Replaces each mermaid block with its diagram; a block that does not parse keeps its source with the error. */
export async function diagrams(root: HTMLElement): Promise<void> {
  const blocks = [...root.querySelectorAll<HTMLElement>(`pre > code.${MERMAID}`)];
  if (!blocks.length) return;
  const { default: mermaid } = await import('mermaid');
  const font = getComputedStyle(document.documentElement).getPropertyValue('--font').trim();
  mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', theme: dark() ? 'dark' : 'neutral', fontFamily: font });
  for (const code of blocks) {
    const pre = code.parentElement!;
    const figure = document.createElement('figure');
    figure.className = 'diagram';
    try {
      const { svg } = await mermaid.render(`doc-mermaid-${++seq}`, code.textContent ?? '');
      figure.innerHTML = svg;
      figure.setAttribute('data-diagram', '');
      pre.replaceWith(figure);
    } catch (e) {
      const why = document.createElement('p');
      why.className = 'diagram-error';
      why.textContent = `Diagram did not render: ${(e as Error).message ?? e}`;
      pre.after(why);
    }
  }
}
