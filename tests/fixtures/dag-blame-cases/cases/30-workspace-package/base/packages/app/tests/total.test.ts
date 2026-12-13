import assert from 'node:assert/strict';
import { test } from 'node:test';
import { total } from '../src/total.ts';

test('total', () => {
  assert.equal(total(100), 125);
});
