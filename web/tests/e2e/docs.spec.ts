import { expect, test } from '@playwright/test';
import { mkdirSync, writeFileSync } from 'node:fs';
import { loom, root, signIn } from './loom';

const dir = `${root}clones/acme-docs/design`;
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFklEQVR42mNk+M9QzwAEjDAGNzYAAKkXBP1sSAdxAAAAAElFTkSuQmCC';

const ARCH = `---
title: Alert pipeline
owner: platform
---

# Alert pipeline

## Components

| Service | Owns |
|---|---|
| scheduler | the 14-day window |
| notifier | the email |

- [x] window
- [ ] retries

\`\`\`mermaid
flowchart LR
  scheduler --> notifier --> inbox
\`\`\`

\`\`\`mermaid
sequenceDiagram
  scheduler->>notifier: expiring(cert)
  notifier-->>scheduler: queued
\`\`\`

## Code

\`\`\`rust
fn window(days: u32) -> bool { days <= 14 }
\`\`\`

![diagram](img/dot.png)

See [the runbook](runbook.md#retries) and the footnote[^1].

<script>document.body.dataset.pwned = '1'</script>

[^1]: Retries back off.
`;

test.beforeAll(() => {
  mkdirSync(`${dir}/img`, { recursive: true });
  writeFileSync(`${dir}/architecture.md`, ARCH);
  writeFileSync(`${dir}/runbook.md`, '# Runbook\n\n## Retries\n\nRetry three times.\n');
  writeFileSync(`${dir}/img/dot.png`, Buffer.from(PNG, 'base64'));
  writeFileSync(`${dir}/certs.csv`, 'domain,expires\nexample.com,"2026-12-01"\n');
  writeFileSync(`${dir}/page.html`, '<p id="hello">Hello from HTML</p><script>document.body.append("SCRIPT RAN")</script>');
});

test('loom doc open renders markdown with a table, mermaid diagrams, highlighted code, contents and front matter', async ({ page }) => {
  const errors: string[] = [];
  page.on('console', (m) => m.type() === 'error' && errors.push(m.text()));
  const opened = loom<{ url: string; server: string; opened: boolean }>(['doc', 'open', `${dir}/architecture.md`, '--no-open']);
  expect(opened.opened).toBe(false);
  await page.goto(signIn());
  await page.goto(new URL(opened.url).pathname + new URL(opened.url).search);

  const doc = page.locator('article.doc[data-rendered]');
  await expect(doc).toBeVisible();
  await expect(doc.getByRole('cell', { name: 'the 14-day window' })).toBeVisible();
  await expect(doc.locator('[data-diagram] svg')).toHaveCount(2);
  await expect(doc.locator('[data-diagram]').first()).toContainText('notifier');
  await expect(doc.locator('code.language-rust .hljs-keyword').first()).toHaveText('fn');
  const contents = page.getByRole('navigation', { name: 'Contents' });
  await expect(contents).toContainText('Components');
  await contents.getByRole('link', { name: 'Code' }).click();
  await expect(page).toHaveURL(/#doc-code$/);
  await expect(doc.getByRole('heading', { name: 'Code' })).toBeInViewport();
  await expect(page.getByLabel('Front matter')).toContainText('Alert pipeline');
  await expect(doc).toContainText('☑ window');
  const img = doc.locator('img[alt="diagram"]');
  await expect(img).toBeVisible();
  expect(await img.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(2);
  expect(await page.evaluate(() => document.body.dataset.pwned)).toBeUndefined();
  expect(errors.filter((e) => /Content Security Policy|Refused/i.test(e))).toEqual([]);

  await doc.getByRole('link', { name: 'the runbook' }).click();
  await expect(page).toHaveURL(/runbook\.md#doc-retries$/);
  await expect(page.locator('article.doc')).toContainText('Retry three times.');

  await page.goto('/docs');
  await expect(page.locator('[data-doc$="/design/architecture.md"]')).toBeVisible();
});

test('the reader shows CSV as a table, HTML sandboxed without scripts, and refuses paths outside its roots', async ({ page }) => {
  await page.goto(signIn());
  await page.goto(`/docs?path=${encodeURIComponent(`${dir}/certs.csv`)}`);
  await expect(page.getByRole('columnheader', { name: 'expires' })).toBeVisible();
  await expect(page.getByRole('cell', { name: '2026-12-01' })).toBeVisible();

  await page.goto(`/docs?path=${encodeURIComponent(`${dir}/page.html`)}`);
  const frame = page.frameLocator('iframe.frame');
  await expect(frame.locator('#hello')).toHaveText('Hello from HTML');
  await expect(frame.locator('body')).not.toContainText('SCRIPT RAN');

  await page.goto(`/docs?path=${encodeURIComponent('/etc/hosts')}`);
  await expect(page.getByRole('alert')).toContainText('outside the folders');
});
