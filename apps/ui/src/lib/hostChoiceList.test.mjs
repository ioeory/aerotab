import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const source = readFileSync(new URL('../components/HostChoiceList.svelte', import.meta.url), 'utf8');

test('host list supports ArrowDown/Up navigation that scrolls instead of returning to search', () => {
  assert.match(source, /ArrowDown/);
  assert.match(source, /ArrowUp/);
  assert.match(source, /scrollIntoView/);
  assert.match(source, /moveActive\(1/);
  assert.match(source, /data-host-id/);
  // Last item must stay put on ArrowDown — do not wrap back to the search box.
  assert.match(source, /Math\.min\(focusableIds\.length - 1/);
});

test('host list supports collapsible groups and pinned selected hosts first', () => {
  assert.match(source, /collapsibleGroups/);
  assert.match(source, /selectedFirst/);
  assert.match(source, /pinnedRows/);
  assert.match(source, /aria-expanded/);
});
