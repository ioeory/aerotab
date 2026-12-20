import test from 'node:test';
import assert from 'node:assert/strict';

const listeners = new Map();
globalThis.CustomEvent = class {
  constructor(type, init = {}) {
    this.type = type;
    this.detail = init.detail;
  }
};
globalThis.document = {
  addEventListener(type, fn) {
    const arr = listeners.get(type) ?? [];
    arr.push(fn);
    listeners.set(type, arr);
  },
  dispatchEvent(ev) {
    for (const fn of listeners.get(ev.type) ?? []) fn(ev);
  },
};

const { getTerminalSettings, invalidateTerminalSettingsCacheForRev } = await import('./terminalSettingsCache.ts');

test('window-only settings changes keep cached terminal settings intact', async () => {
  let calls = 0;
  const load = async () => { calls += 1; return { version: calls }; };
  const first = await getTerminalSettings(load);
  assert.equal(first.version, 1);

  document.dispatchEvent(new CustomEvent('aerotab:settings-changed', { detail: 'window' }));
  const second = await getTerminalSettings(load);
  assert.equal(second.version, 1);
  assert.equal(calls, 1);

  document.dispatchEvent(new CustomEvent('aerotab:settings-changed', { detail: 'terminal' }));
  const third = await getTerminalSettings(load);
  assert.equal(third.version, 2);
  assert.equal(calls, 2);
});

test('N panes reacting to the same settingsRev share one in-flight load', async () => {
  let calls = 0;
  let resolveLoad;
  const load = () => {
    calls += 1;
    return new Promise((resolve) => { resolveLoad = () => resolve({ rev: 7, calls }); });
  };
  const promises = [];
  for (let i = 0; i < 4; i++) {
    invalidateTerminalSettingsCacheForRev(7);
    promises.push(getTerminalSettings(load));
  }
  resolveLoad();
  const results = await Promise.all(promises);
  assert.equal(calls, 1);
  assert.ok(results.every((r) => r.rev === 7 && r.calls === 1));
});
