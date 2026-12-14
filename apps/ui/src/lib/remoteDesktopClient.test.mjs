import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

const rawSource = readFileSync(new URL('./remoteDesktopClient.ts', import.meta.url), 'utf8')
  .replace(/^import .*;$/gm, '')
  .replace(/^export /gm, '');
const compiled = ts.transpileModule(rawSource, { compilerOptions: { target: 99, module: 99 } }).outputText;

function loadClientModule(desktopFlag = true) {
  return new Function(
    'isDesktopRuntime',
    `${compiled}; return {
      OP_FRAME_RECT, OP_RESIZE, OP_CLIPBOARD_TEXT, OP_STATUS_JSON, OP_CURSOR,
      OP_FRAME_ACK, OP_KEY_EVENT, OP_POINTER_EVENT, OP_REQUEST_RESIZE, OP_CLIENT_CLIPBOARD_TEXT, OP_ACTION,
      CODEC_RGBA, CODEC_LZ4_RGBA, KEY_FLAG_EXTENDED, KEY_FLAG_UNICODE, ACTION_CTRL_ALT_DEL,
      buildRemoteWsUrl, mapContainedPointer, decompressLz4Block, decodeServerFrame,
      encodeFrameAck, encodeKeyEvent, encodePointerEvent, encodeRequestResize, encodeClientClipboardText, encodeAction,
      domKeyToRemotePacket
    };`,
  )(() => desktopFlag);
}

test('binary client packet encoders match protocol.rs wire format', () => {
  const m = loadClientModule(true);

  const ack = m.encodeFrameAck(0x12345678);
  assert.deepEqual([...ack], [0x10, 0x12, 0x34, 0x56, 0x78]);

  const key = m.encodeKeyEvent(true, 0x1d, 0x0041, m.KEY_FLAG_EXTENDED);
  assert.equal(key.length, 11);
  assert.deepEqual([...key], [0x11, 1, 0, 0, 0, 0x1d, 0, 0, 0, 0x41, 0x01]);

  const ptr = m.encodePointerEvent(640, 480, 0x05, -1, 120);
  assert.equal(ptr.length, 10);
  assert.equal(ptr[0], 0x12);
  assert.equal(ptr[5], 0x05);
  const pv = new DataView(ptr.buffer);
  assert.equal(pv.getUint16(1, false), 640);
  assert.equal(pv.getUint16(3, false), 480);
  assert.equal(pv.getInt16(6, false), -1);
  assert.equal(pv.getInt16(8, false), 120);

  const resize = m.encodeRequestResize(1281, 801);
  const rv = new DataView(resize.buffer);
  assert.equal(resize[0], 0x13);
  assert.equal(rv.getUint16(1, false), 1280);
  assert.equal(rv.getUint16(3, false), 800);

  assert.deepEqual([...m.encodeAction(m.ACTION_CTRL_ALT_DEL)], [0x15, 1]);
});

test('decodeServerFrame decodes frame_rect, resize, status, and cursor', () => {
  const m = loadClientModule(true);

  const rect = new Uint8Array(14 + 4);
  const rv = new DataView(rect.buffer);
  rect[0] = m.OP_FRAME_RECT;
  rv.setUint16(1, 10, false);
  rv.setUint16(3, 20, false);
  rv.setUint16(5, 1, false);
  rv.setUint16(7, 1, false);
  rect[9] = m.CODEC_RGBA;
  rv.setUint32(10, 99, false);
  rect.set([1, 2, 3, 255], 14);
  const df = m.decodeServerFrame(rect);
  assert.equal(df.kind, 'frame_rect');
  assert.equal(df.x, 10);
  assert.equal(df.y, 20);
  assert.equal(df.frameId, 99);
  assert.deepEqual([...df.payload], [1, 2, 3, 255]);

  const statusBytes = new TextEncoder().encode(JSON.stringify({ stage: 'connected', cert_sha256: 'AA:BB' }));
  const statusBuf = new Uint8Array(1 + statusBytes.length);
  statusBuf[0] = m.OP_STATUS_JSON;
  statusBuf.set(statusBytes, 1);
  const ds = m.decodeServerFrame(statusBuf);
  assert.equal(ds.kind, 'status');
  assert.equal(ds.status.stage, 'connected');
  assert.equal(ds.status.cert_sha256, 'AA:BB');

  const cursor = new Uint8Array(10 + 4);
  const cv = new DataView(cursor.buffer);
  cursor[0] = m.OP_CURSOR;
  cursor[1] = 2;
  cv.setUint16(2, 3, false);
  cv.setUint16(4, 4, false);
  cv.setUint16(6, 1, false);
  cv.setUint16(8, 1, false);
  cursor.set([255, 255, 255, 255], 10);
  const dc = m.decodeServerFrame(cursor);
  assert.equal(dc.kind, 'cursor');
  assert.equal(dc.hotX, 3);
  assert.equal(dc.hotY, 4);
});

test('decompressLz4Block decodes literals and repeating RLE match sequences', () => {
  const m = loadClientModule(true);
  // Encode 16 bytes of [1,2,3,4, 1,2,3,4, 1,2,3,4, 1,2,3,4]:
  // literalLen=4 (0x48 token => lit=4, matchLen=8+4=12), 4 literals, LE offset=4 (0x04, 0x00).
  const encoded = new Uint8Array([0x48, 1, 2, 3, 4, 0x04, 0x00]);
  const decoded = m.decompressLz4Block(encoded, 16);
  assert.deepEqual([...decoded], [1, 2, 3, 4, 1, 2, 3, 4, 1, 2, 3, 4, 1, 2, 3, 4]);

  // Reuses caller-provided Uint8ClampedArray in-place when large enough.
  const pooled = new Uint8ClampedArray(16);
  const reused = m.decompressLz4Block(encoded, 16, pooled);
  assert.equal(reused, pooled);
  assert.deepEqual([...reused], [1, 2, 3, 4, 1, 2, 3, 4, 1, 2, 3, 4, 1, 2, 3, 4]);
});

test('domKeyToRemotePacket produces XT scancodes for RDP and X11 keysyms for VNC', () => {
  const m = loadClientModule(true);
  const rdpCtrl = m.domKeyToRemotePacket('rdp', { code: 'ControlRight', key: 'Control', ctrlKey: true }, true);
  assert.equal(rdpCtrl.length, 11);
  assert.equal(rdpCtrl[5], 0x1d);
  assert.equal(rdpCtrl[10], m.KEY_FLAG_EXTENDED);

  const vncEnter = m.domKeyToRemotePacket('vnc', { code: 'Enter', key: 'Enter' }, true);
  const vv = new DataView(vncEnter.buffer);
  assert.equal(vv.getUint32(2, false), 0xff0d);
});

test('mapContainedPointer accounts for object-fit:contain pillarboxing and letterboxing', () => {
  const m = loadClientModule(true);
  // 800x600 framebuffer inside a 1200x600 canvas => 200px pillarbox on left and right.
  const rect = { left: 100, top: 50, width: 1200, height: 600 };
  assert.deepEqual(m.mapContainedPointer(300, 50, rect, 800, 600), [0, 0]);
  assert.deepEqual(m.mapContainedPointer(700, 350, rect, 800, 600), [400, 300]);
  assert.deepEqual(m.mapContainedPointer(1100, 650, rect, 800, 600), [799, 599]);
  // Clicking inside left pillarbox clamps to x=0 rather than negative.
  assert.deepEqual(m.mapContainedPointer(150, 350, rect, 800, 600), [0, 300]);

  // 1600x800 framebuffer inside an 800x800 canvas => scale=0.5, drawH=400, 200px letterbox top/bottom.
  const tallRect = { left: 0, top: 0, width: 800, height: 800 };
  assert.deepEqual(m.mapContainedPointer(400, 200, tallRect, 1600, 800), [800, 0]);
  assert.deepEqual(m.mapContainedPointer(400, 400, tallRect, 1600, 800), [800, 400]);
});

test('buildRemoteWsUrl switches cleanly between desktop loopback and aerotab-web proxy', () => {
  const desktopMod = loadClientModule(true);
  assert.equal(
    desktopMod.buildRemoteWsUrl('sess-1', { wsPort: 54321, wsToken: 'tok/1' }),
    'ws://127.0.0.1:54321/ws?token=tok%2F1',
  );

  const webMod = loadClientModule(false);
  assert.equal(
    webMod.buildRemoteWsUrl('sess-1', { protocol: 'https:', host: 'ops.example:8443' }),
    'wss://ops.example:8443/ws/remote/sess-1',
  );
});
