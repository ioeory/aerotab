import test from 'node:test';
import assert from 'node:assert/strict';
import { preparePasteText } from './terminalPaste.ts';

test('preparePasteText normalizes CR/CRLF, trims trailing whitespace, and flattens newlines', async () => {
  let confirmed = 0;
  const out = await preparePasteText('a  \r\nb\t\rc  ', {
    trim: true,
    flatten: true,
    warn: true,
    confirm: async () => {
      confirmed++;
      return true;
    },
  });
  assert.equal(out, 'a b c');
  assert.equal(confirmed, 0);
});

test('preparePasteText prompts confirm only when multiline and > 200 chars', async () => {
  const longMultiline = `${'x'.repeat(120)}\n${'y'.repeat(120)}`;
  let promptLen = 0;
  const denied = await preparePasteText(longMultiline, {
    trim: false,
    flatten: false,
    warn: true,
    confirm: async (len) => {
      promptLen = len;
      return false;
    },
  });
  assert.equal(promptLen, longMultiline.length);
  assert.equal(denied, null);

  const approved = await preparePasteText(longMultiline, {
    trim: false,
    flatten: false,
    warn: true,
    confirm: async () => true,
  });
  assert.equal(approved, longMultiline);

  let singleLinePrompted = false;
  const singleLine = 'z'.repeat(250);
  const singleOut = await preparePasteText(singleLine, {
    trim: false,
    flatten: false,
    warn: true,
    confirm: async () => {
      singleLinePrompted = true;
      return true;
    },
  });
  assert.equal(singleLinePrompted, false);
  assert.equal(singleOut, singleLine);
});
