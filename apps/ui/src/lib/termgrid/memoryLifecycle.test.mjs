import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

const server = await createServer({
  configFile: false,
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true },
});
const { NativeTerminalController } = await server.ssrLoadModule('/src/lib/termgrid/controller.ts');
const {
  acquireSharedGlyphAtlas,
  releaseSharedGlyphAtlas,
  sharedGlyphAtlasCount,
} = await server.ssrLoadModule('/src/lib/termgrid/glyphAtlas.ts');
const { WebGLContextLostError } = await server.ssrLoadModule('/src/lib/termgrid/webgl.ts');
await server.close();

function makeMockCanvas(name = 'canvas-1') {
  const listeners = new Map();
  let width = 800;
  let height = 400;
  const ctx2d = {
    setTransform() {},
    fillRect() {},
    clearRect() {},
    fillText() {},
    save() {},
    restore() {},
    measureText: () => ({ width: 9, fontBoundingBoxAscent: 12, fontBoundingBoxDescent: 4 }),
  };
  return {
    _name: name,
    className: 'block w-full h-full outline-none',
    tabIndex: 0,
    style: {},
    parentElement: { clientWidth: 800, clientHeight: 400 },
    listeners,
    get width() { return width; },
    set width(v) { width = v; },
    get height() { return height; },
    set height(v) { height = v; },
    addEventListener(type, fn) {
      const set = listeners.get(type) ?? new Set();
      set.add(fn);
      listeners.set(type, set);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
    getContext(kind) {
      return kind === '2d' ? ctx2d : null;
    },
    focus() {},
    blur() {},
  };
}

function setupFakeTimers() {
  let nextId = 1;
  const timeouts = new Map();
  const intervals = new Map();
  const rafs = [];
  globalThis.window = {
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    setTimeout(fn, ms) {
      const id = nextId++;
      timeouts.set(id, { fn, ms });
      return id;
    },
    clearTimeout(id) { timeouts.delete(id); },
    setInterval(fn, ms) {
      const id = nextId++;
      intervals.set(id, { fn, ms });
      return id;
    },
    clearInterval(id) { intervals.delete(id); },
  };
  globalThis.requestAnimationFrame = (fn) => {
    rafs.push(fn);
    return rafs.length;
  };
  globalThis.cancelAnimationFrame = () => {
    rafs.length = 0;
  };
  return {
    timeouts,
    intervals,
    rafs,
    runTimeouts() {
      for (const [id, entry] of [...timeouts.entries()]) {
        timeouts.delete(id);
        entry.fn();
      }
    },
    flushRaf() {
      for (const fn of rafs.splice(0)) fn();
    },
  };
}

test('GlyphAtlas uses 1024x1024 shared pool with ref-counting and disposes backing canvas on last release', () => {
  const prevDoc = globalThis.document;
  const created = [];
  globalThis.document = {
    createElement(tag) {
      assert.equal(tag, 'canvas');
      const c = makeMockCanvas(`atlas-${created.length + 1}`);
      created.push(c);
      return c;
    },
  };
  const prevOffscreen = globalThis.OffscreenCanvas;
  globalThis.OffscreenCanvas = undefined;
  try {
    const spec = { family: 'monospace', size: 14, weight: 400, weightBold: 700, linePadding: 0, dpr: 1 };
    const metrics = { width: 8, height: 16, baseline: 12, deviceWidth: 8, deviceHeight: 16 };
    const a1 = acquireSharedGlyphAtlas(spec, metrics);
    const a2 = acquireSharedGlyphAtlas(spec, metrics);
    assert.equal(a1, a2);
    assert.equal(a1.size, 1024);
    assert.equal(sharedGlyphAtlasCount(), 1);

    const v0 = a1.version;
    const rect = a1.get('A'.codePointAt(0), false, false, false);
    assert.ok(rect);
    assert.ok(a1.version > v0, 'rasterising a glyph bumps version');

    releaseSharedGlyphAtlas(a1);
    assert.equal(sharedGlyphAtlasCount(), 1, 'still retained by second holder');
    assert.equal(a1.canvas.width, 1024);

    releaseSharedGlyphAtlas(a2);
    assert.equal(sharedGlyphAtlasCount(), 0, 'pool cleared when last holder releases');
    assert.equal(a1.canvas.width, 0);
    assert.equal(a1.canvas.height, 0);
  } finally {
    globalThis.OffscreenCanvas = prevOffscreen;
    globalThis.document = prevDoc;
  }
});

test('setVisible(false) stops blink timer, suppresses paints, and suspends renderer after suspendDelayMs', async () => {
  const env = setupFakeTimers();
  const prevDoc = globalThis.document;
  const freshCanvases = [];
  globalThis.document = {
    activeElement: null,
    querySelector() { return null; },
    createElement(tag) {
      assert.equal(tag, 'canvas');
      const c = makeMockCanvas('fresh-canvas');
      freshCanvases.push(c);
      return c;
    },
  };
  const prevWs = globalThis.WebSocket;
  globalThis.WebSocket = undefined;
  globalThis.ResizeObserver = class {
    observe() {}
    disconnect() {}
  };
  try {
    const calls = [];
    const oldCanvas = makeMockCanvas('initial-canvas');
    let swappedTo = null;
    let onCanvasChangedTo = null;
    oldCanvas.replaceWith = (next) => { swappedTo = next; };

    let disposedCount = 0;
    let renderCount = 0;
    const ctl = new NativeTerminalController({
      sessionId: 'hidden-test',
      rpc: { call: async (method, params) => { calls.push({ method, params }); } },
      canvas: oldCanvas,
      cursorBlink: true,
      renderer: 'canvas2d',
      suspendDelayMs: 1500,
      onCanvasChange: (next) => { onCanvasChangedTo = next; },
    });

    await ctl.start();
    assert.equal(env.intervals.size, 1, 'blink timer active while visible');
    env.flushRaf();
    const initialPaints = ctl.paintedFrames;

    // Install a spy WebGL-like renderer to verify suspension & canvas swap on resume.
    ctl.renderer = {
      kind: 'webgl',
      resize() {},
      setFont() {},
      render() { renderCount++; },
      dispose() { disposedCount++; oldCanvas.width = 0; oldCanvas.height = 0; },
    };

    ctl.setVisible(false);
    assert.equal(env.intervals.size, 0, 'blink timer stops immediately when hidden');
    assert.equal(env.timeouts.size, 1, 'suspension scheduled');

    // Hidden schedulePaint must be ignored.
    const validFrame = new ArrayBuffer(34);
    const view = new DataView(validFrame);
    view.setUint8(0, 1);
    view.setUint16(2, 80, true);
    view.setUint16(4, 24, true);
    ctl.onFrame(validFrame);
    assert.equal(env.rafs.length, 0, 'hidden pane does not queue RAF');
    assert.equal(ctl.paintedFrames, initialPaints);
    assert.equal(disposedCount, 0, 'not disposed before suspendDelayMs elapses');

    // Flipping visible before timer fires cancels suspension without disposing.
    ctl.setVisible(true);
    assert.equal(env.timeouts.size, 0, 'returning quickly cancels suspend timer');
    assert.equal(env.intervals.size, 1, 'blink timer restarted');
    env.runTimeouts();
    assert.equal(disposedCount, 0, 'renderer preserved after quick switch');

    // Hide long enough for suspendDelayMs to fire.
    ctl.setVisible(false);
    env.runTimeouts();
    assert.equal(disposedCount, 1, 'WebGL renderer disposed after delay');
    assert.equal(ctl.renderer, null);
    assert.equal(oldCanvas.width, 0);
    assert.equal(ctl.grid.chars.length, 0, 'grid cell array released on suspend');

    // Show again: canvas is replaced, renderer is recreated, snapshot requested, and frame painted.
    calls.length = 0;
    ctl.setVisible(true);
    assert.ok(swappedTo && swappedTo === onCanvasChangedTo, 'old WebGL canvas swapped for fresh canvas');
    assert.ok(ctl.renderer, 'renderer recreated on visible');
    assert.equal(env.intervals.size, 1, 'blink timer resumed');
    assert.ok(calls.some((c) => c.method === 'terminal.snapshot'), 'snapshot requested on resume');

    await ctl.dispose();
  } finally {
    globalThis.WebSocket = prevWs;
    globalThis.document = prevDoc;
  }
});

test('visible WebGLContextLostError recovers cleanly via Canvas2D fallback without spamming warnings', async () => {
  const env = setupFakeTimers();
  const prevDoc = globalThis.document;
  globalThis.document = {
    activeElement: null,
    querySelector() { return null; },
    createElement() { return makeMockCanvas('recovered'); },
  };
  try {
    const warnings = [];
    const origWarn = console.warn;
    console.warn = (...args) => warnings.push(args.join(' '));
    try {
      const canvas = makeMockCanvas('webgl-canvas');
      canvas.replaceWith = () => {};
      const ctl = new NativeTerminalController({
        sessionId: 'loss-test',
        rpc: { call: async () => {} },
        canvas,
        cursorBlink: false,
        renderer: 'canvas2d',
      });
      ctl.started = true;
      let disposedLost = 0;
      ctl.renderer = {
        kind: 'webgl',
        resize() {},
        setFont() {},
        render() { throw new WebGLContextLostError(); },
        dispose() { disposedLost++; },
      };

      ctl.schedulePaint();
      env.flushRaf();

      assert.equal(disposedLost, 1, 'lost WebGL renderer disposed');
      assert.equal(ctl.renderer?.kind, 'canvas2d', 'recovered renderer falls back cleanly when WebGL unavailable');
      assert.equal(env.rafs.length, 1, 're-queued one paint after recovery');
      // Next RAF draws cleanly on recovered renderer.
      env.flushRaf();
      assert.equal(ctl.paintedFrames, 1);
      assert.ok(
        warnings.filter((w) => w.includes('render failed')).length === 0,
        'context-lost recovery must not emit render failed warnings',
      );
      await ctl.dispose();
    } finally {
      console.warn = origWarn;
    }
  } finally {
    globalThis.document = prevDoc;
  }
});

test('initialVisible=false skips renderer/blink/snapshot on start and creates lazily on first show', async () => {
  const env = setupFakeTimers();
  const prevDoc = globalThis.document;
  const prevWs = globalThis.WebSocket;
  globalThis.WebSocket = undefined;
  globalThis.document = {
    activeElement: null,
    querySelector() { return null; },
    createElement() { return makeMockCanvas('lazy'); },
  };
  globalThis.ResizeObserver = class {
    observe() {}
    disconnect() {}
  };
  try {
    const calls = [];
    const canvas = makeMockCanvas('lazy-bg');
    const ctl = new NativeTerminalController({
      sessionId: 'lazy-bg-test',
      rpc: { call: async (method, params) => { calls.push({ method, params }); } },
      canvas,
      cursorBlink: true,
      renderer: 'canvas2d',
      initialVisible: false,
    });
    await ctl.start();

    assert.equal(ctl.renderer, null, 'background tab must not allocate renderer at boot');
    assert.equal(env.intervals.size, 0, 'background tab must not start blink timer');
    assert.equal(env.rafs.length, 0, 'background tab must not schedule paint');
    assert.ok(calls.some((c) => c.method === 'terminal.attach'), 'backend engine still attaches');
    assert.ok(
      calls.some((c) => c.method === 'terminal.setVisible' && c.params.visible === false),
      'backend marked hidden immediately',
    );
    assert.equal(
      calls.some((c) => c.method === 'terminal.snapshot'),
      false,
      'background boot must not pull snapshot',
    );

    calls.length = 0;
    ctl.setVisible(true);
    assert.ok(ctl.renderer, 'first switch to tab creates renderer lazily');
    assert.equal(env.intervals.size, 1, 'blink timer starts on first show');
    assert.ok(calls.some((c) => c.method === 'terminal.snapshot'), 'snapshot requested on first show');
    await ctl.dispose();
  } finally {
    globalThis.WebSocket = prevWs;
    globalThis.document = prevDoc;
  }
});

test('waitForDraw on hidden tab reschedules suspend when capture finishes instead of leaking renderer', async () => {
  const env = setupFakeTimers();
  const prevDoc = globalThis.document;
  globalThis.document = {
    activeElement: null,
    querySelector() { return null; },
    createElement() { return makeMockCanvas('cap'); },
  };
  try {
    const validFrame = new ArrayBuffer(34);
    const view = new DataView(validFrame);
    view.setUint8(0, 1);
    view.setUint16(2, 2, true);
    view.setUint16(4, 1, true);
    const ctl = new NativeTerminalController({
      sessionId: 'capture-suspend',
      rpc: {
        call: async (method) => {
          if (method === 'terminal.snapshotEnvelope') {
            return { version: 1, frameVersion: 1, outputSeq: '1', bytes: [...new Uint8Array(validFrame)] };
          }
        },
      },
      canvas: makeMockCanvas('cap-canvas'),
      cursorBlink: false,
      renderer: 'canvas2d',
      suspendDelayMs: 100,
    });
    ctl.started = true;
    ctl.renderer = { kind: 'canvas2d', resize() {}, setFont() {}, render() {}, dispose() {} };

    const drawWait = ctl.waitForDraw(1000);
    for (let i = 0; i < 6; i++) await Promise.resolve();
    ctl.setVisible(false);
    // Suspend timer fires while captureInFlight is true — must not dispose mid-capture.
    env.runTimeouts();
    assert.ok(ctl.renderer, 'renderer kept until capture completes');

    env.flushRaf();
    await drawWait;
    assert.equal(env.timeouts.size, 1, 'waitForDraw finally reschedules suspend when still hidden');
    env.runTimeouts();
    assert.equal(ctl.renderer, null, 'renderer disposed once capture finishes');
    await ctl.dispose();
  } finally {
    globalThis.document = prevDoc;
  }
});
