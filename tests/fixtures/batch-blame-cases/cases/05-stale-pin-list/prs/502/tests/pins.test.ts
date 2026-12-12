import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';

const PINS = ['src/pages/roles.ts', 'src/pages/users.ts'];

test('pins match the pages that still call fetch directly', () => {
  const direct = readdirSync('src/pages')
    .map((name) => `src/pages/${name}`)
    .filter((path) => readFileSync(path, 'utf8').includes('fetch('));
  assert.deepEqual(direct.sort(), PINS);
});
