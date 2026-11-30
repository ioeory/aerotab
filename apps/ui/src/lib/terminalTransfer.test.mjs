import test from 'node:test';
import assert from 'node:assert/strict';
import { TerminalTransferDetector } from './terminalTransfer.ts';
import { readFileSync } from 'node:fs';

test('detector recognizes classic sz ZMODEM handshake bytes', () => {
  const detector = new TerminalTransferDetector();
  const hit = detector.push('sz file\r\n**\x18B00000000000000\r\n');
  assert.deepEqual(hit, { protocol: 'zmodem', direction: 'download', marker: 'sz' });
});

test('native terminal pane wires onZmodemHint so sz is not silent', () => {
  const pane = readFileSync(new URL('../components/TerminalPane.svelte', import.meta.url), 'utf8');
  assert.match(pane, /onZmodemHint=\{onNativeZmodemHint\}/);
  assert.match(pane, /cancelHungZmodem/);
  assert.match(pane, /transferCancelSz/);
});
