import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

const source = readFileSync(new URL('./externalUrl.ts', import.meta.url), 'utf8');

function loadWithInvoke(mockInvoke) {
  const cleanSource = source.replace("import { invokeTauri } from './tauriBridge';", 'const invokeTauri = globalThis.__mockInvokeTauri;');
  globalThis.__mockInvokeTauri = mockInvoke;
  const js = ts.transpileModule(cleanSource, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText;
  return import(`data:text/javascript;base64,${Buffer.from(js + `\nexport const __ts = ${Math.random()};`).toString('base64')}`);
}

test('safeExternalHref allows only safe http, https, and mailto URLs', async () => {
  const api = await loadWithInvoke(() => null);
  assert.equal(api.safeExternalHref('https://baidu.com/test?x=1'), 'https://baidu.com/test?x=1');
  assert.equal(api.safeExternalHref('mailto:ops@example.com'), 'mailto:ops@example.com');
  assert.equal(api.safeExternalHref('javascript:alert(1)'), null);
  assert.equal(api.safeExternalHref('file:///etc/passwd'), null);
  assert.equal(api.safeExternalHref('https://user:pass@example.com'), null);
  assert.equal(api.safeExternalHref('https://example.com/a\nb'), null);
});

test('openExternalUrl uses Tauri invoke when available and falls back to window.open in web mode', async () => {
  const invoked = [];
  const desktopApi = await loadWithInvoke((cmd, args) => {
    invoked.push([cmd, args]);
    return Promise.resolve();
  });
  await desktopApi.openExternalUrl('https://baidu.com');
  assert.deepEqual(invoked, [['open_external_url', { url: 'https://baidu.com/' }]]);

  const opened = [];
  globalThis.window = { open: (...args) => opened.push(args) };
  const webApi = await loadWithInvoke(() => null);
  await webApi.openExternalUrl('https://baidu.com/path');
  assert.deepEqual(opened, [['https://baidu.com/path', '_blank', 'noopener,noreferrer']]);
  delete globalThis.window;
});

test('interceptAnchorClick prevents default webview navigation and filters non-middle auxclick', async () => {
  const invoked = [];
  const api = await loadWithInvoke((cmd, args) => {
    invoked.push([cmd, args]);
    return Promise.resolve();
  });

  globalThis.Element = class {};
  const anchor = Object.assign(new globalThis.Element(), {
    closest: () => anchor,
    getAttribute: (name) => (name === 'href' ? 'https://baidu.com' : null),
  });

  let prevented = false;
  let stopped = false;
  api.interceptAnchorClick({
    type: 'auxclick',
    button: 2,
    target: anchor,
    preventDefault: () => { prevented = true; },
    stopPropagation: () => { stopped = true; },
  });
  assert.equal(prevented, false);
  assert.equal(invoked.length, 0);

  api.interceptAnchorClick({
    type: 'click',
    button: 0,
    target: anchor,
    preventDefault: () => { prevented = true; },
    stopPropagation: () => { stopped = true; },
  });
  assert.equal(prevented, true);
  assert.equal(stopped, true);
  assert.deepEqual(invoked, [['open_external_url', { url: 'https://baidu.com/' }]]);
  delete globalThis.Element;
});
