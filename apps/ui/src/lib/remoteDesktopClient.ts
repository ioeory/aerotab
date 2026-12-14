// Binary WebSocket client, Canvas2D blitter, LZ4 block decoder, and XT/X11 keymapper
// for built-in RDP/VNC sessions hosted by `aerotab-remote-helper`.

import { isDesktopRuntime } from './webCapabilities';

export const OP_FRAME_RECT = 0x01;
export const OP_RESIZE = 0x02;
export const OP_CLIPBOARD_TEXT = 0x03;
export const OP_STATUS_JSON = 0x04;
export const OP_CURSOR = 0x05;

export const OP_FRAME_ACK = 0x10;
export const OP_KEY_EVENT = 0x11;
export const OP_POINTER_EVENT = 0x12;
export const OP_REQUEST_RESIZE = 0x13;
export const OP_CLIENT_CLIPBOARD_TEXT = 0x14;
export const OP_ACTION = 0x15;

export const CODEC_RGBA = 0;
export const CODEC_LZ4_RGBA = 1;

export const ACTION_CTRL_ALT_DEL = 1;
export const ACTION_AUDIO_MUTE_OFF = 2;
export const ACTION_AUDIO_MUTE_ON = 3;
export const ACTION_VISIBLE_OFF = 4;
export const ACTION_VISIBLE_ON = 5;

export const KEY_FLAG_EXTENDED = 0x01;
export const KEY_FLAG_UNICODE = 0x02;

export interface RemoteStatusPayload {
  stage: string;
  message?: string;
  cert_sha256?: string;
  tls_verify_skipped?: boolean;
  channels?: {
    rdpdr?: string;
    rdpsnd?: string;
    cliprdr?: string;
    disp?: string;
    egfx?: string;
  };
  metrics?: {
    rtt_ms?: number;
    fps?: number;
    dropped_frames?: number;
  };
}

export type ServerFrame =
  | {
      kind: 'frame_rect';
      x: number;
      y: number;
      w: number;
      h: number;
      codec: number;
      frameId: number;
      payload: Uint8Array;
    }
  | { kind: 'resize'; width: number; height: number }
  | { kind: 'clipboard'; text: string }
  | { kind: 'status'; status: RemoteStatusPayload }
  | {
      kind: 'cursor';
      cursorKind: number;
      hotX: number;
      hotY: number;
      w: number;
      h: number;
      rgba: Uint8Array;
    };

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

/**
 * Maps DOM client pointer coordinates to remote framebuffer pixels, accounting for
 * `object-fit: contain` letterboxing/pillarboxing when the canvas element's aspect ratio
 * differs from `fbWidth x fbHeight` (e.g. VNC in `dynamic` or `fit` mode).
 */
export function mapContainedPointer(
  clientX: number,
  clientY: number,
  rect: { left: number; top: number; width: number; height: number },
  fbWidth: number,
  fbHeight: number,
): [number, number] {
  if (rect.width <= 0 || rect.height <= 0 || fbWidth <= 0 || fbHeight <= 0) {
    return [0, 0];
  }
  const scale = Math.min(rect.width / fbWidth, rect.height / fbHeight);
  const drawW = fbWidth * scale;
  const drawH = fbHeight * scale;
  const offsetX = rect.left + (rect.width - drawW) / 2;
  const offsetY = rect.top + (rect.height - drawH) / 2;
  const rx = Math.max(0, Math.min(fbWidth - 1, Math.round(((clientX - offsetX) / drawW) * fbWidth)));
  const ry = Math.max(0, Math.min(fbHeight - 1, Math.round(((clientY - offsetY) / drawH) * fbHeight)));
  return [rx, ry];
}

export function buildRemoteWsUrl(
  sessionId: string,
  opts?: {
    desktop?: boolean;
    wsPort?: number;
    wsToken?: string;
    protocol?: string;
    host?: string;
  },
): string {
  const desktop = opts?.desktop ?? isDesktopRuntime();
  if (desktop && opts?.wsPort && opts?.wsToken) {
    return `ws://127.0.0.1:${opts.wsPort}/ws?token=${encodeURIComponent(opts.wsToken)}`;
  }
  const protocol = opts?.protocol ?? (typeof location !== 'undefined' ? location.protocol : 'https:');
  const host = opts?.host ?? (typeof location !== 'undefined' ? location.host : 'localhost');
  const wsProto = protocol === 'https:' ? 'wss:' : 'ws:';
  return `${wsProto}//${host}/ws/remote/${encodeURIComponent(sessionId)}`;
}

/**
 * Decompresses a raw LZ4 block (`lz4_flex::block::compress`) into `expectedLen` bytes.
 * When `target` is supplied with length >= `expectedLen`, decompresses directly into it
 * (zero extra allocation / copy on the hot render path).
 */
export function decompressLz4Block<T extends Uint8Array | Uint8ClampedArray = Uint8Array>(
  src: Uint8Array,
  expectedLen: number,
  target?: T,
): T {
  const out = (target && target.length >= expectedLen ? target : new Uint8Array(expectedLen)) as T;
  let si = 0;
  let di = 0;
  const n = src.length;

  while (si < n) {
    const token = src[si++]!;
    let litLen = token >>> 4;
    if (litLen === 15) {
      let b = 255;
      while (si < n && b === 255) {
        b = src[si++]!;
        litLen += b;
      }
    }
    if (litLen > 0) {
      if (si + litLen > n || di + litLen > expectedLen) {
        throw new Error('lz4 literal out of bounds');
      }
      out.set(src.subarray(si, si + litLen), di);
      si += litLen;
      di += litLen;
    }
    if (si >= n) break;
    if (si + 2 > n) throw new Error('lz4 offset truncated');
    const offset = src[si]! | (src[si + 1]! << 8);
    si += 2;
    if (offset === 0 || offset > di) throw new Error('lz4 invalid back-reference offset');

    let matchLen = (token & 0x0f) + 4;
    if ((token & 0x0f) === 15) {
      let b = 255;
      while (si < n && b === 255) {
        b = src[si++]!;
        matchLen += b;
      }
    }
    if (di + matchLen > expectedLen) throw new Error('lz4 match exceeds output buffer');
    let ref = di - offset;
    for (let k = 0; k < matchLen; k++) {
      out[di++] = out[ref++]!;
    }
  }
  if (di !== expectedLen) {
    throw new Error(`lz4 decoded length mismatch: got ${di}, expected ${expectedLen}`);
  }
  return out;
}

export function decodeServerFrame(buf: Uint8Array): ServerFrame | null {
  if (buf.length < 1) return null;
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  const op = view.getUint8(0);
  switch (op) {
    case OP_FRAME_RECT: {
      if (buf.length < 14) return null;
      return {
        kind: 'frame_rect',
        x: view.getUint16(1, false),
        y: view.getUint16(3, false),
        w: view.getUint16(5, false),
        h: view.getUint16(7, false),
        codec: view.getUint8(9),
        frameId: view.getUint32(10, false),
        payload: buf.subarray(14),
      };
    }
    case OP_RESIZE: {
      if (buf.length < 5) return null;
      return {
        kind: 'resize',
        width: view.getUint16(1, false),
        height: view.getUint16(3, false),
      };
    }
    case OP_CLIPBOARD_TEXT:
      return { kind: 'clipboard', text: textDecoder.decode(buf.subarray(1)) };
    case OP_STATUS_JSON: {
      try {
        const status = JSON.parse(textDecoder.decode(buf.subarray(1))) as RemoteStatusPayload;
        return { kind: 'status', status };
      } catch {
        return null;
      }
    }
    case OP_CURSOR: {
      if (buf.length < 10) return null;
      return {
        kind: 'cursor',
        cursorKind: view.getUint8(1),
        hotX: view.getUint16(2, false),
        hotY: view.getUint16(4, false),
        w: view.getUint16(6, false),
        h: view.getUint16(8, false),
        rgba: buf.subarray(10),
      };
    }
    default:
      return null;
  }
}

export function encodeFrameAck(frameId: number): Uint8Array {
  const out = new Uint8Array(5);
  const view = new DataView(out.buffer);
  out[0] = OP_FRAME_ACK;
  view.setUint32(1, frameId >>> 0, false);
  return out;
}

export function encodeKeyEvent(down: boolean, code: number, unicodeCp: number, flags: number): Uint8Array {
  const out = new Uint8Array(11);
  const view = new DataView(out.buffer);
  out[0] = OP_KEY_EVENT;
  out[1] = down ? 1 : 0;
  view.setUint32(2, code >>> 0, false);
  view.setUint32(6, unicodeCp >>> 0, false);
  out[10] = flags & 0xff;
  return out;
}

export function encodePointerEvent(
  x: number,
  y: number,
  buttons: number,
  wheelX: number,
  wheelY: number,
): Uint8Array {
  const out = new Uint8Array(10);
  const view = new DataView(out.buffer);
  out[0] = OP_POINTER_EVENT;
  view.setUint16(1, Math.max(0, Math.min(65535, Math.round(x))), false);
  view.setUint16(3, Math.max(0, Math.min(65535, Math.round(y))), false);
  out[5] = buttons & 0xff;
  view.setInt16(6, Math.max(-32768, Math.min(32767, Math.round(wheelX))), false);
  view.setInt16(8, Math.max(-32768, Math.min(32767, Math.round(wheelY))), false);
  return out;
}

export function encodeRequestResize(width: number, height: number): Uint8Array {
  const out = new Uint8Array(5);
  const view = new DataView(out.buffer);
  out[0] = OP_REQUEST_RESIZE;
  view.setUint16(1, Math.max(200, Math.min(8192, width)) & ~1, false);
  view.setUint16(3, Math.max(200, Math.min(8192, height)) & ~1, false);
  return out;
}

export function encodeClientClipboardText(text: string): Uint8Array {
  const body = textEncoder.encode(text);
  const out = new Uint8Array(1 + body.length);
  out[0] = OP_CLIENT_CLIPBOARD_TEXT;
  out.set(body, 1);
  return out;
}

export function encodeAction(action: number): Uint8Array {
  return new Uint8Array([OP_ACTION, action & 0xff]);
}

// DOM `KeyboardEvent.code` -> [XT scancode, extended?].
const XT_SCANCODES: Record<string, [number, boolean]> = {
  Escape: [0x01, false],
  Digit1: [0x02, false],
  Digit2: [0x03, false],
  Digit3: [0x04, false],
  Digit4: [0x05, false],
  Digit5: [0x06, false],
  Digit6: [0x07, false],
  Digit7: [0x08, false],
  Digit8: [0x09, false],
  Digit9: [0x0a, false],
  Digit0: [0x0b, false],
  Minus: [0x0c, false],
  Equal: [0x0d, false],
  Backspace: [0x0e, false],
  Tab: [0x0f, false],
  KeyQ: [0x10, false],
  KeyW: [0x11, false],
  KeyE: [0x12, false],
  KeyR: [0x13, false],
  KeyT: [0x14, false],
  KeyY: [0x15, false],
  KeyU: [0x16, false],
  KeyI: [0x17, false],
  KeyO: [0x18, false],
  KeyP: [0x19, false],
  BracketLeft: [0x1a, false],
  BracketRight: [0x1b, false],
  Enter: [0x1c, false],
  ControlLeft: [0x1d, false],
  KeyA: [0x1e, false],
  KeyS: [0x1f, false],
  KeyD: [0x20, false],
  KeyF: [0x21, false],
  KeyG: [0x22, false],
  KeyH: [0x23, false],
  KeyJ: [0x24, false],
  KeyK: [0x25, false],
  KeyL: [0x26, false],
  Semicolon: [0x27, false],
  Quote: [0x28, false],
  Backquote: [0x29, false],
  ShiftLeft: [0x2a, false],
  Backslash: [0x2b, false],
  KeyZ: [0x2c, false],
  KeyX: [0x2d, false],
  KeyC: [0x2e, false],
  KeyV: [0x2f, false],
  KeyB: [0x30, false],
  KeyN: [0x31, false],
  KeyM: [0x32, false],
  Comma: [0x33, false],
  Period: [0x34, false],
  Slash: [0x35, false],
  ShiftRight: [0x36, false],
  NumpadMultiply: [0x37, false],
  AltLeft: [0x38, false],
  Space: [0x39, false],
  CapsLock: [0x3a, false],
  F1: [0x3b, false],
  F2: [0x3c, false],
  F3: [0x3d, false],
  F4: [0x3e, false],
  F5: [0x3f, false],
  F6: [0x40, false],
  F7: [0x41, false],
  F8: [0x42, false],
  F9: [0x43, false],
  F10: [0x44, false],
  NumLock: [0x45, false],
  ScrollLock: [0x46, false],
  Numpad7: [0x47, false],
  Numpad8: [0x48, false],
  Numpad9: [0x49, false],
  NumpadSubtract: [0x4a, false],
  Numpad4: [0x4b, false],
  Numpad5: [0x4c, false],
  Numpad6: [0x4d, false],
  NumpadAdd: [0x4e, false],
  Numpad1: [0x4f, false],
  Numpad2: [0x50, false],
  Numpad3: [0x51, false],
  Numpad0: [0x52, false],
  NumpadDecimal: [0x53, false],
  IntlBackslash: [0x56, false],
  F11: [0x57, false],
  F12: [0x58, false],
  NumpadEnter: [0x1c, true],
  ControlRight: [0x1d, true],
  NumpadDivide: [0x35, true],
  PrintScreen: [0x37, true],
  AltRight: [0x38, true],
  Home: [0x47, true],
  ArrowUp: [0x48, true],
  PageUp: [0x49, true],
  ArrowLeft: [0x4b, true],
  ArrowRight: [0x4d, true],
  End: [0x4f, true],
  ArrowDown: [0x50, true],
  PageDown: [0x51, true],
  Insert: [0x52, true],
  Delete: [0x53, true],
  MetaLeft: [0x5b, true],
  MetaRight: [0x5c, true],
  ContextMenu: [0x5d, true],
  Pause: [0x45, false],
};

// Non-character DOM `key` / `code` -> X11 keysym for VNC.
const X11_SPECIAL_KEYSYMS: Record<string, number> = {
  Backspace: 0xff08,
  Tab: 0xff09,
  Enter: 0xff0d,
  Pause: 0xff13,
  ScrollLock: 0xff14,
  Escape: 0xff1b,
  Delete: 0xffff,
  Home: 0xff50,
  ArrowLeft: 0xff51,
  ArrowUp: 0xff52,
  ArrowRight: 0xff53,
  ArrowDown: 0xff54,
  PageUp: 0xff55,
  PageDown: 0xff56,
  End: 0xff57,
  PrintScreen: 0xff61,
  Insert: 0xff63,
  ContextMenu: 0xff67,
  NumLock: 0xff7f,
  F1: 0xffbe,
  F2: 0xffbf,
  F3: 0xffc0,
  F4: 0xffc1,
  F5: 0xffc2,
  F6: 0xffc3,
  F7: 0xffc4,
  F8: 0xffc5,
  F9: 0xffc6,
  F10: 0xffc7,
  F11: 0xffc8,
  F12: 0xffc9,
  ShiftLeft: 0xffe1,
  ShiftRight: 0xffe2,
  ControlLeft: 0xffe3,
  ControlRight: 0xffe4,
  CapsLock: 0xffe5,
  MetaLeft: 0xffeb,
  MetaRight: 0xffec,
  AltLeft: 0xffe9,
  AltRight: 0xffea,
  Numpad0: 0xffb0,
  Numpad1: 0xffb1,
  Numpad2: 0xffb2,
  Numpad3: 0xffb3,
  Numpad4: 0xffb4,
  Numpad5: 0xffb5,
  Numpad6: 0xffb6,
  Numpad7: 0xffb7,
  Numpad8: 0xffb8,
  Numpad9: 0xffb9,
  NumpadEnter: 0xff8d,
  NumpadMultiply: 0xffaa,
  NumpadAdd: 0xffab,
  NumpadSubtract: 0xffad,
  NumpadDecimal: 0xffae,
  NumpadDivide: 0xffaf,
};

export interface DomKeyLike {
  code: string;
  key: string;
  ctrlKey?: boolean;
  altKey?: boolean;
  metaKey?: boolean;
}

export function domKeyToRemotePacket(
  protocol: 'rdp' | 'vnc',
  ev: DomKeyLike,
  down: boolean,
): Uint8Array | null {
  if (protocol === 'rdp') {
    const mapped = XT_SCANCODES[ev.code];
    if (mapped) {
      return encodeKeyEvent(down, mapped[0], 0, mapped[1] ? KEY_FLAG_EXTENDED : 0);
    }
    if (!ev.ctrlKey && !ev.altKey && !ev.metaKey && ev.key.length === 1) {
      const cp = ev.key.codePointAt(0) ?? 0;
      if (cp > 0 && cp <= 0xffff) {
        return encodeKeyEvent(down, 0, cp, KEY_FLAG_UNICODE);
      }
    }
    return null;
  }

  // VNC (X11 keysyms)
  const special = X11_SPECIAL_KEYSYMS[ev.code];
  if (special !== undefined) {
    return encodeKeyEvent(down, special, 0, 0);
  }
  if (ev.key.length === 1) {
    const cp = ev.key.codePointAt(0) ?? 0;
    if (cp >= 0x20 && cp <= 0x7e) {
      return encodeKeyEvent(down, cp, 0, 0);
    }
    if (cp > 0x7e) {
      return encodeKeyEvent(down, 0, cp, KEY_FLAG_UNICODE);
    }
  }
  if (ev.code.startsWith('Key') && ev.code.length === 4) {
    return encodeKeyEvent(down, ev.code.charCodeAt(3) + 32, 0, 0);
  }
  if (ev.code.startsWith('Digit') && ev.code.length === 6) {
    return encodeKeyEvent(down, ev.code.charCodeAt(5), 0, 0);
  }
  return null;
}

export interface RemoteClientCallbacks {
  onStatus?: (status: RemoteStatusPayload) => void;
  onResize?: (width: number, height: number) => void;
  onClipboard?: (text: string) => void;
  onCursorCss?: (cursorCss: string) => void;
  onDisconnect?: (reason?: string) => void;
}

interface PendingDraw {
  x: number;
  y: number;
  w: number;
  h: number;
  rgba: Uint8ClampedArray;
  frameId: number;
}

export class RemoteDesktopClient {
  private ws: WebSocket | null = null;
  private ctx: CanvasRenderingContext2D | null = null;
  private canvas: HTMLCanvasElement | null = null;
  private cursorCanvas: HTMLCanvasElement | null = null;
  private callbacks: RemoteClientCallbacks;
  private protocol: 'rdp' | 'vnc';
  private queue: PendingDraw[] = [];
  private rgbaPool: Uint8ClampedArray<ArrayBuffer>[] = [];
  private rafId = 0;
  private lastAckedFrameId = 0;
  private latestRenderedFrameId = 0;
  private disposed = false;
  fbWidth = 1280;
  fbHeight = 800;

  constructor(
    protocol: 'rdp' | 'vnc',
    canvas: HTMLCanvasElement,
    callbacks: RemoteClientCallbacks = {},
  ) {
    this.protocol = protocol;
    this.canvas = canvas;
    // `putImageData` is the sole draw call on this canvas; `willReadFrequently: true`
    // avoids allocating a large GPU-accelerated Skia render target + swapchain per pane.
    this.ctx = canvas.getContext('2d', { alpha: false, willReadFrequently: true });
    this.callbacks = callbacks;
  }

  connect(url: string): void {
    this.disconnect();
    this.disposed = false;
    const ws = new WebSocket(url);
    ws.binaryType = 'arraybuffer';
    ws.onmessage = (ev) => {
      if (this.disposed || !(ev.data instanceof ArrayBuffer)) return;
      const frame = decodeServerFrame(new Uint8Array(ev.data));
      if (!frame) return;
      this.handleFrame(frame);
    };
    ws.onclose = (ev) => {
      if (this.disposed) return;
      this.callbacks.onDisconnect?.(ev.reason || undefined);
    };
    ws.onerror = () => {
      if (this.disposed) return;
      this.callbacks.onStatus?.({ stage: 'error', message: 'WebSocket connection error' });
    };
    this.ws = ws;
  }

  disconnect(): void {
    this.disposed = true;
    if (this.rafId) {
      cancelAnimationFrame(this.rafId);
      this.rafId = 0;
    }
    this.queue.length = 0;
    this.rgbaPool.length = 0;
    if (this.ws) {
      try {
        this.ws.close();
      } catch {
        // Ignore already-closed WS.
      }
      this.ws = null;
    }
  }

  sendRaw(data: Uint8Array): void {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(data);
    }
  }

  sendKey(ev: DomKeyLike, down: boolean): boolean {
    const pkt = domKeyToRemotePacket(this.protocol, ev, down);
    if (!pkt) return false;
    this.sendRaw(pkt);
    return true;
  }

  sendUnicodeText(text: string): void {
    for (const ch of text) {
      const cp = ch.codePointAt(0);
      if (!cp) continue;
      if (this.protocol === 'rdp' && cp <= 0xffff) {
        this.sendRaw(encodeKeyEvent(true, 0, cp, KEY_FLAG_UNICODE));
        this.sendRaw(encodeKeyEvent(false, 0, cp, KEY_FLAG_UNICODE));
      } else if (this.protocol === 'vnc') {
        this.sendRaw(encodeKeyEvent(true, 0, cp, KEY_FLAG_UNICODE));
        this.sendRaw(encodeKeyEvent(false, 0, cp, KEY_FLAG_UNICODE));
      }
    }
  }

  sendPointer(x: number, y: number, buttons: number, wheelX = 0, wheelY = 0): void {
    this.sendRaw(encodePointerEvent(x, y, buttons, wheelX, wheelY));
  }

  requestResize(width: number, height: number): void {
    this.sendRaw(encodeRequestResize(width, height));
  }

  sendClipboard(text: string): void {
    this.sendRaw(encodeClientClipboardText(text));
  }

  sendAction(action: number): void {
    this.sendRaw(encodeAction(action));
  }

  /** Drop warm RGBA frame buffers when the pane is hidden/minimized. */
  releasePool(): void {
    this.rgbaPool.length = 0;
  }

  private handleFrame(frame: ServerFrame): void {
    switch (frame.kind) {
      case 'resize': {
        this.fbWidth = Math.max(1, frame.width);
        this.fbHeight = Math.max(1, frame.height);
        if (this.canvas && (this.canvas.width !== this.fbWidth || this.canvas.height !== this.fbHeight)) {
          this.canvas.width = this.fbWidth;
          this.canvas.height = this.fbHeight;
        }
        this.callbacks.onResize?.(this.fbWidth, this.fbHeight);
        break;
      }
      case 'frame_rect': {
        const expected = frame.w * frame.h * 4;
        if (expected === 0) break;
        const copy = this.acquireRgbaBuffer(expected);
        try {
          if (frame.codec === CODEC_LZ4_RGBA) {
            decompressLz4Block(frame.payload, expected, copy);
          } else {
            if (frame.payload.byteLength < expected) {
              this.releaseRgbaBuffer(copy);
              break;
            }
            copy.set(frame.payload.subarray(0, expected));
          }
        } catch {
          this.releaseRgbaBuffer(copy);
          break;
        }
        this.queue.push({
          x: frame.x,
          y: frame.y,
          w: frame.w,
          h: frame.h,
          rgba: copy,
          frameId: frame.frameId,
        });
        if (!this.rafId) {
          this.rafId = requestAnimationFrame(() => this.flushRender());
        }
        break;
      }
      case 'clipboard':
        this.callbacks.onClipboard?.(frame.text);
        break;
      case 'status':
        this.callbacks.onStatus?.(frame.status);
        break;
      case 'cursor':
        this.callbacks.onCursorCss?.(this.buildCursorCss(frame));
        break;
    }
  }

  private flushRender(): void {
    this.rafId = 0;
    if (this.disposed || !this.ctx || !this.canvas) return;
    const batch = this.queue.splice(0, this.queue.length);
    for (const item of batch) {
      if (item.x + item.w > this.canvas.width || item.y + item.h > this.canvas.height) {
        const nextW = Math.max(this.canvas.width, item.x + item.w);
        const nextH = Math.max(this.canvas.height, item.y + item.h);
        this.canvas.width = nextW;
        this.canvas.height = nextH;
      }
      const imgData = new ImageData(item.rgba as Uint8ClampedArray<ArrayBuffer>, item.w, item.h);
      this.ctx.putImageData(imgData, item.x, item.y);
      this.releaseRgbaBuffer(item.rgba as Uint8ClampedArray<ArrayBuffer>);
      this.latestRenderedFrameId = item.frameId;
    }
    if (this.latestRenderedFrameId !== 0 && this.latestRenderedFrameId !== this.lastAckedFrameId) {
      this.lastAckedFrameId = this.latestRenderedFrameId;
      this.sendRaw(encodeFrameAck(this.latestRenderedFrameId));
    }
  }

  private acquireRgbaBuffer(len: number): Uint8ClampedArray<ArrayBuffer> {
    for (let i = this.rgbaPool.length - 1; i >= 0; i--) {
      if (this.rgbaPool[i]!.length === len) {
        return this.rgbaPool.splice(i, 1)[0]!;
      }
    }
    return new Uint8ClampedArray(len);
  }

  private releaseRgbaBuffer(buf: Uint8ClampedArray<ArrayBuffer>): void {
    // Keep up to 4 recent frame buffers warm to eliminate per-frame GC churn without hoarding RAM.
    if (this.disposed || this.rgbaPool.length >= 4) return;
    this.rgbaPool.push(buf);
  }

  private buildCursorCss(frame: Extract<ServerFrame, { kind: 'cursor' }>): string {
    if (frame.cursorKind === 1) return 'none';
    if (frame.cursorKind !== 2 || frame.w === 0 || frame.h === 0) return 'default';
    if (!this.cursorCanvas) {
      this.cursorCanvas = document.createElement('canvas');
    }
    const c = this.cursorCanvas;
    c.width = frame.w;
    c.height = frame.h;
    const ctx = c.getContext('2d');
    if (!ctx) return 'default';
    const clamped = new Uint8ClampedArray(frame.w * frame.h * 4);
    clamped.set(frame.rgba.subarray(0, clamped.length));
    ctx.putImageData(new ImageData(clamped, frame.w, frame.h), 0, 0);
    const url = c.toDataURL('image/png');
    return `url(${url}) ${frame.hotX} ${frame.hotY}, auto`;
  }
}
