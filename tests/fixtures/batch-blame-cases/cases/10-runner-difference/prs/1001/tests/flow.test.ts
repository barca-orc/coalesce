import { test } from 'node:test';
import assert from 'node:assert/strict';
import { clone } from '../src/flow.ts';

test('a walked state equals its clone', () => {
  const file = { name: 'doc.md', kind: 'file' };
  assert.deepEqual(clone(file), file);
});
