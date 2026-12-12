import { test } from 'node:test';
import assert from 'node:assert/strict';
import { sendWork } from '../src/lib/work.ts';

test('sendWork queues by name', () => {
  assert.equal(sendWork('a'), 'queued:a');
});
