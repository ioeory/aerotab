import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import ts from 'typescript';
import { applyWindowSettings, getWindowSettings } from './windowSettings.ts';
const properties = new Map();
globalThis.document = { documentElement: { style: { setProperty: (key, value) => properties.set(key, value) } }, body: { dataset: {} }, dispatchEvent() {} };
globalThis.CustomEvent = class {};

test('missing persisted window settings restore complete defaults after preview', () => {
  applyWindowSettings({ opacity: 45, spaciness: 1.4, tabsLocation: 'left', sidebarVisible: false, frameStyle: 'frameless', focusFollowsMouse: true });
  applyWindowSettings({}, { replace: true });
  assert.equal(properties.get('--ui-opacity'), '1');
  assert.equal(properties.get('--ui-bg-opacity-percent'), '100%');
  assert.equal(properties.get('--ui-spaciness'), '1');
  assert.equal(document.body.dataset.translucent, 'false');
  assert.equal(document.body.dataset.tabsLocation, 'top');
  assert.equal(document.body.dataset.sidebarVisible, 'true');
  assert.equal(document.body.dataset.frameStyle, 'native');
  assert.equal(document.body.dataset.focusFollowsMouse, 'false');
  assert.equal(getWindowSettings().opacity, 100);
});
test('window section teardown restores last applied snapshot even when a reload is unavailable', async () => {
  const source = await readFile(new URL('../components/settings/sections/WindowSection.svelte', import.meta.url), 'utf8');
  const start = source.indexOf('  onDestroy(() => {');
  const end = source.indexOf('\n  });', start) + 6;
  const snapshot = { opacity: 85, tabsLocation: 'bottom', sidebarVisible: false };
  const js = ts.transpileModule(source.slice(start, end), { compilerOptions: { target: ts.ScriptTarget.ES2022 } }).outputText;
  let destroy;
  new Function('onDestroy', 'applyWindowSettings', 'appliedWindow', 'settingsCoord', js)(fn => { destroy = fn; }, applyWindowSettings, snapshot, { unregisterSaver() {} });
  applyWindowSettings({ opacity: 40, tabsLocation: 'left', sidebarVisible: true });
  destroy();
  assert.equal(properties.get('--ui-opacity'), '0.85');
  assert.equal(document.body.dataset.tabsLocation, 'bottom');
  assert.equal(document.body.dataset.sidebarVisible, 'false');
});

test('partial persisted settings reset omitted fields while incremental callers retain their semantics', () => {
  applyWindowSettings({ opacity: 50, tabsLocation: 'left' });
  applyWindowSettings({ sidebarVisible: false });
  assert.equal(getWindowSettings().opacity, 50);
  applyWindowSettings({ sidebarVisible: false }, { replace: true });
  assert.equal(getWindowSettings().opacity, 100);
  assert.equal(getWindowSettings().sidebarVisible, false);
  assert.equal(document.body.dataset.tabsLocation, 'top');
});

test('app.css keeps 100dvh on unzoomed html and percentage height on zoomed #root so footer never overflows', async () => {
  const css = (await readFile(new URL('../app.css', import.meta.url), 'utf8')).replace(/\/\*[\s\S]*?\*\//g, '');
  const htmlBlock = css.match(/^html\s*\{([^}]+)\}/m)?.[1] ?? '';
  const bodyBlock = css.match(/^body\s*\{([^}]+)\}/m)?.[1] ?? '';
  const rootBlocks = [...css.matchAll(/^#root\s*\{([^}]+)\}/gm)].map(m => m[1]).join('\n');
  assert.match(htmlBlock, /height:\s*100%;/);
  assert.match(htmlBlock, /height:\s*100dvh;/);
  assert.match(htmlBlock, /overflow:\s*hidden;/);
  assert.match(bodyBlock, /height:\s*100%;/);
  assert.match(bodyBlock, /overflow:\s*hidden;/);
  assert.match(rootBlocks, /height:\s*100%;/);
  assert.match(rootBlocks, /overflow:\s*hidden;/);
  assert.doesNotMatch(rootBlocks, /100d?vh/);
});

test('translucent mode clears pane wrapper and #root without overriding .terminal-host background', async () => {
  const css = (await readFile(new URL('../app.css', import.meta.url), 'utf8')).replace(/\/\*[\s\S]*?\*\//g, '');
  assert.match(css, /body\[data-translucent="true"\]\s+#root\s*\{[^}]*background:\s*transparent;/);
  const clearRule = css.match(/body\[data-translucent="true"\]\s+\.session-workspace[\s\S]*?\{[^}]*\}/)?.[0] ?? '';
  assert.match(clearRule, /\[data-pane-drop-pane\]/);
  assert.match(clearRule, /background-color:\s*transparent\s*!important;/);
  assert.doesNotMatch(clearRule, /\.terminal-host\b/);
  assert.doesNotMatch(clearRule, /\.terminal-surface\s*,/);
});

test('transparent native panes paint single edge-to-edge host background and snap splitter coordinates', async () => {
  const termPane = await readFile(new URL('../components/TerminalPane.svelte', import.meta.url), 'utf8');
  assert.match(termPane, /nativeTheme:\s*\{\s*\.\.\.theme,\s*background:\s*transparentOf\(baseBg\)\s*\}/);
  assert.match(termPane, /class="terminal-surface terminal-host[^"]*"\s*style:background=\{terminalSurfaceBg\}/);
  const paneGrid = await readFile(new URL('../components/PaneGrid.svelte', import.meta.url), 'utf8');
  assert.match(paneGrid, /const left = Math\.round\(/);
  assert.match(paneGrid, /const right = Math\.round\(/);
});
