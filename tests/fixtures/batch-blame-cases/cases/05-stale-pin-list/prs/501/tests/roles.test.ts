import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadRoles } from '../src/pages/roles.ts';

test('roles load through the queue', () => {
  assert.equal(loadRoles(), 'queued:roles');
});
