import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

function makeElement(tagName, classes = []) {
  const el = {
    tagName: tagName.toUpperCase(),
    classSet: new Set(classes),
    matches(selector) {
      return selector.split(',').some((raw) => {
        const part = raw.trim();
        if (part.startsWith('textarea.')) {
          return this.tagName === 'TEXTAREA' && this.classSet.has(part.slice('textarea.'.length));
        }
        return false;
      });
    },
    closest(selector) {
      const parts = selector.split(',').map((s) => s.trim());
      for (const p of parts) {
        if (p.startsWith('input') && this.tagName === 'INPUT') return this;
        if (p === 'textarea' && this.tagName === 'TEXTAREA') return this;
        if (p === 'select' && this.tagName === 'SELECT') return this;
      }
      return null;
    },
  };
  return el;
}

globalThis.Element ??= class {};
const originalElement = globalThis.Element;
const fakeElementClass = class {};

const source = readFileSync(new URL('./hotkeys.ts', import.meta.url), 'utf8');
const js = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
}).outputText;
const api = await import(`data:text/javascript;base64,${Buffer.from(js).toString('base64')}`);

function makeTarget(tag, classes = []) {
  const el = makeElement(tag, classes);
  Object.setPrototypeOf(el, globalThis.Element.prototype);
  return el;
}

function keyEvent(key, target) {
  return {
    key,
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    shiftKey: false,
    isComposing: false,
    target,
  };
}

test('shouldDeferToTextInput allows ended-session R/Enter only from terminal helper textareas', () => {
  const nativeIme = makeTarget('textarea', ['native-term-ime']);
  const xtermHelper = makeTarget('textarea', ['xterm-helper-textarea']);
  const notesTextarea = makeTarget('textarea', ['notes-body']);
  const searchInput = makeTarget('input', ['search']);

  for (const target of [nativeIme, xtermHelper]) {
    assert.equal(api.shouldDeferToTextInput(keyEvent('r', target)), true);
    assert.equal(api.shouldDeferToTextInput(keyEvent('Enter', target)), true);
    assert.equal(
      api.shouldDeferToTextInput(keyEvent('r', target), { allowTerminalHelper: true }),
      false,
    );
    assert.equal(
      api.shouldDeferToTextInput(keyEvent('Enter', target), { allowTerminalHelper: true }),
      false,
    );
  }

  for (const target of [notesTextarea, searchInput]) {
    assert.equal(
      api.shouldDeferToTextInput(keyEvent('r', target), { allowTerminalHelper: true }),
      true,
    );
    assert.equal(
      api.shouldDeferToTextInput(keyEvent('Enter', target), { allowTerminalHelper: true }),
      true,
    );
  }

  void originalElement;
  void fakeElementClass;
});

test('TerminalPane focuses activeTerminalHost on exit and guards duplicate exited keydown', () => {
  const pane = readFileSync(new URL('../components/TerminalPane.svelte', import.meta.url), 'utf8');
  assert.match(pane, /function activeTerminalHost\(\): HTMLDivElement \| null/);
  assert.match(pane, /shouldAutoFocusTerminal\(activeTerminalHost\(\)\)/);
  assert.match(pane, /if \(ev\.defaultPrevented \|\| !exited \|\| !active\) return;/);
  assert.match(pane, /if \(active && !exited && !searchOpen && !menuOpen\) nativeView\?\.focus\(\);/);
});
