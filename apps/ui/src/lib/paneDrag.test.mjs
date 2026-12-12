import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';
import {
  startPointerPaneDrag,
  subscribePanePointerDrop,
  endPaneDrag,
} from './paneDrag.ts';

function createTabsStore() {
  const source = readFileSync(new URL('./tabs.svelte.ts', import.meta.url), 'utf8')
    .replace(/import[^;]+;/g, '')
    .replace('export const tabs', 'const tabs');
  const js = ts.transpileModule(source, {
    compilerOptions: { target: 99, module: 99 },
  }).outputText.replace(/export \{\};?/g, '');
  return new Function('$state', 'uuidv4', `${js};return tabs;`)(
    (v) => v,
    () => crypto.randomUUID(),
  );
}

test('startPointerPaneDrag fires drop before releasePointerCapture triggers lostpointercapture', () => {
  const listeners = new Map();
  const prevWindow = globalThis.window;
  const prevDocument = globalThis.document;
  globalThis.window = {
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
  };
  const fakeTabEl = { dataset: { tabDrop: 'tab-2' } };
  const fakeTarget = {
    closest(sel) {
      return sel === '[data-tab-drop]' ? fakeTabEl : null;
    },
  };
  globalThis.document = {
    body: { dataset: {} },
    elementFromPoint: () => fakeTarget,
  };

  const drops = [];
  const unsub = subscribePanePointerDrop((detail) => drops.push(detail));
  const handle = {
    setPointerCapture() {},
    releasePointerCapture() {
      // Simulate PaneGrid's onlostpointercapture handler firing synchronously.
      endPaneDrag();
    },
  };

  try {
    startPointerPaneDrag('tab-1', 'pane-1', { button: 0, clientX: 10, clientY: 10, pointerId: 1 }, handle);
    for (const fn of listeners.get('pointermove') ?? []) {
      fn({ clientX: 40, clientY: 10, pointerId: 1, preventDefault() {} });
    }
    for (const fn of listeners.get('pointerup') ?? []) {
      fn({ clientX: 40, clientY: 10, pointerId: 1 });
    }
    assert.equal(drops.length, 1);
    assert.deepEqual(drops[0], {
      source: { tabId: 'tab-1', paneId: 'pane-1' },
      hit: { kind: 'tab', tabId: 'tab-2' },
    });
  } finally {
    unsub();
    endPaneDrag();
    globalThis.window = prevWindow;
    globalThis.document = prevDocument;
  }
});

test('mergeTabIntoTab merges single and multi-pane terminal tabs and rejects invalid targets', () => {
  const tabs = createTabsStore();
  const t1 = tabs.add({ id: 'p1', kind: 'Ssh', title: 'Host A' });
  const t2 = tabs.add({ id: 'p2', kind: 'Ssh', title: 'Host B' });
  tabs.addPane(t2.id, { id: 'p3', kind: 'LocalShell', title: 'Shell' }, 'col');
  const xfer = tabs.addTransferTab();

  assert.equal(tabs.mergeTabIntoTab(t1.id, t1.id), false);
  assert.equal(tabs.mergeTabIntoTab(t1.id, xfer.id), false);
  assert.equal(tabs.mergeTabIntoTab(t2.id, t1.id), true);

  assert.equal(tabs.tabs.some((t) => t.id === t2.id), false);
  const merged = tabs.tabs.find((t) => t.id === t1.id);
  assert.deepEqual(
    merged.panes.map((p) => p.id),
    ['p1', 'p2', 'p3'],
  );
  assert.equal(tabs.activeId, t1.id);
});
