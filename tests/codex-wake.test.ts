// Run: node --test tests/codex-wake.test.ts
import assert from 'node:assert/strict'
import { test } from 'node:test'

import { isLive, retryDelay } from '../hooks/codex-wake.ts'

test('a failed codex queue is retried later and later, up to the cap', () => {
  assert.equal(retryDelay(1), 3_000)
  assert.equal(retryDelay(2), 6_000)
  assert.equal(retryDelay(20), 5 * 60_000)
})

test('the waker stops once loom no longer has its session live', () => {
  const live = JSON.stringify([{ id: 'thread-a', name: 'acme' }, { id: 'thread-b' }])
  assert.equal(isLive(live, 'thread-a'), true)
  assert.equal(isLive(live, 'thread-gone'), false)
  assert.equal(isLive('[]', 'thread-a'), false)
})
