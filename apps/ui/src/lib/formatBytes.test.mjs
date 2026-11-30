import test from 'node:test';
import assert from 'node:assert/strict';
import { formatBytes, formatByteProgress } from './formatBytes.ts';

test('formatBytes uses compact units instead of raw byte dumps', () => {
  assert.equal(formatBytes(0), '0 B');
  assert.equal(formatBytes(131343360), '125.3 MB');
  assert.equal(formatBytes(351935649), '335.6 MB');
  assert.equal(formatByteProgress(131343360, 351935649), '125.3 MB / 335.6 MB');
});
