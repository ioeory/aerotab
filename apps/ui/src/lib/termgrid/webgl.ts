/**
 * WebGL2 grid renderer: solid background quads + glyph-atlas textured quads.
 * Falls back is the caller's responsibility when context creation fails.
 */

import { cellStyle, type CursorState } from './cellStyle';
import {
  CURSOR_BEAM,
  CURSOR_BLOCK,
  CURSOR_HOLLOW,
  CURSOR_UNDERLINE,
} from './frame';
import {
  acquireSharedGlyphAtlas,
  releaseSharedGlyphAtlas,
  type GlyphAtlas,
} from './glyphAtlas';
import type { CellMetrics, FontSpec } from './fontMetrics';
import type { Palette } from './palette';
import type { GridRenderer, RenderScene } from './renderer';

const BG_VS = `#version 300 es
precision highp float;
layout(location=0) in vec2 a_pos;
layout(location=1) in vec4 a_color;
uniform vec2 u_res;
out vec4 v_color;
void main() {
  vec2 p = a_pos / u_res * 2.0 - 1.0;
  gl_Position = vec4(p.x, -p.y, 0.0, 1.0);
  v_color = a_color;
}`;

const BG_FS = `#version 300 es
precision mediump float;
in vec4 v_color;
out vec4 o;
void main() { o = vec4(v_color.rgb * v_color.a, v_color.a); }`;

const GLYPH_VS = `#version 300 es
precision highp float;
layout(location=0) in vec2 a_pos;
layout(location=1) in vec2 a_uv;
layout(location=2) in vec4 a_color;
uniform vec2 u_res;
out vec2 v_uv;
out vec4 v_color;
void main() {
  vec2 p = a_pos / u_res * 2.0 - 1.0;
  gl_Position = vec4(p.x, -p.y, 0.0, 1.0);
  v_uv = a_uv;
  v_color = a_color;
}`;

const GLYPH_FS = `#version 300 es
precision mediump float;
in vec2 v_uv;
in vec4 v_color;
uniform sampler2D u_atlas;
out vec4 o;
void main() {
  float a = texture(u_atlas, v_uv).a;
  float outA = v_color.a * a;
  o = vec4(v_color.rgb * outA, outA);
}`;

function compile(gl: WebGL2RenderingContext, type: number, src: string): WebGLShader {
  const s = gl.createShader(type)!;
  gl.shaderSource(s, src);
  gl.compileShader(s);
  if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(s) ?? 'compile failed';
    gl.deleteShader(s);
    throw new Error(`termgrid webgl: ${log}`);
  }
  return s;
}

function link(gl: WebGL2RenderingContext, vs: string, fs: string): WebGLProgram {
  const prog = gl.createProgram()!;
  const v = compile(gl, gl.VERTEX_SHADER, vs);
  const f = compile(gl, gl.FRAGMENT_SHADER, fs);
  gl.attachShader(prog, v);
  gl.attachShader(prog, f);
  gl.linkProgram(prog);
  gl.deleteShader(v);
  gl.deleteShader(f);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(prog) ?? 'link failed';
    gl.deleteProgram(prog);
    throw new Error(`termgrid webgl: ${log}`);
  }
  return prog;
}

function rgba(rgb: number, a = 1): [number, number, number, number] {
  return [((rgb >> 16) & 0xff) / 255, ((rgb >> 8) & 0xff) / 255, (rgb & 0xff) / 255, a];
}

export class WebGLContextLostError extends Error {
  constructor(message = 'termgrid: WebGL context lost') {
    super(message);
    this.name = 'WebGLContextLostError';
  }
}

export class WebGLRenderer implements GridRenderer {
  readonly kind = 'webgl' as const;
  private canvas: HTMLCanvasElement;
  private gl: WebGL2RenderingContext;
  private bgProg: WebGLProgram;
  private glyphProg: WebGLProgram;
  private bgResLoc: WebGLUniformLocation | null;
  private glyphResLoc: WebGLUniformLocation | null;
  private glyphAtlasLoc: WebGLUniformLocation | null;
  private bgVao: WebGLVertexArrayObject;
  private glyphVao: WebGLVertexArrayObject;
  private bgBuf: WebGLBuffer;
  private glyphBuf: WebGLBuffer;
  private atlasTex: WebGLTexture;
  private atlas: GlyphAtlas;
  private atlasGen = -1;
  private atlasVersion = -1;
  private bgVerts = new Float32Array(4096);
  private glyphVerts = new Float32Array(8192);
  private bgBufFloatCap = 0;
  private glyphBufFloatCap = 0;
  private cols = 0;
  private rows = 0;
  private metrics: CellMetrics;
  private spec: FontSpec;
  private dpr = 1;
  private cssW = 0;
  private cssH = 0;

  constructor(canvas: HTMLCanvasElement, spec: FontSpec, metrics: CellMetrics) {
    this.canvas = canvas;
    this.spec = spec;
    this.metrics = metrics;
    const gl = canvas.getContext('webgl2', {
      alpha: true,
      antialias: false,
      premultipliedAlpha: true,
      preserveDrawingBuffer: false,
    });
    if (!gl) throw new Error('termgrid: webgl2 unavailable');
    this.gl = gl;
    this.bgProg = link(gl, BG_VS, BG_FS);
    this.glyphProg = link(gl, GLYPH_VS, GLYPH_FS);
    this.bgResLoc = gl.getUniformLocation(this.bgProg, 'u_res');
    this.glyphResLoc = gl.getUniformLocation(this.glyphProg, 'u_res');
    this.glyphAtlasLoc = gl.getUniformLocation(this.glyphProg, 'u_atlas');
    this.bgVao = gl.createVertexArray()!;
    this.glyphVao = gl.createVertexArray()!;
    this.bgBuf = gl.createBuffer()!;
    this.glyphBuf = gl.createBuffer()!;
    this.atlasTex = gl.createTexture()!;
    this.atlas = acquireSharedGlyphAtlas(spec, metrics);

    gl.bindVertexArray(this.bgVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.bgBuf);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 24, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 24, 8);

    gl.bindVertexArray(this.glyphVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.glyphBuf);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 32, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, 32, 8);
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 4, gl.FLOAT, false, 32, 16);

    gl.bindTexture(gl.TEXTURE_2D, this.atlasTex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);

    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
  }

  resize(cols: number, rows: number, metrics: CellMetrics, dpr: number) {
    this.cols = cols;
    this.rows = rows;
    this.metrics = metrics;
    this.dpr = Math.max(1, dpr);
    this.cssW = cols * metrics.width;
    this.cssH = rows * metrics.height;
    const width = Math.max(1, Math.round(cols * metrics.deviceWidth));
    const height = Math.max(1, Math.round(rows * metrics.deviceHeight));
    if (this.canvas.width !== width) this.canvas.width = width;
    if (this.canvas.height !== height) this.canvas.height = height;
    this.canvas.style.width = `${this.cssW}px`;
    this.canvas.style.height = `${this.cssH}px`;
    this.gl.viewport(0, 0, this.canvas.width, this.canvas.height);
  }

  setFont(spec: FontSpec, metrics: CellMetrics) {
    this.spec = spec;
    this.metrics = metrics;
    const prev = this.atlas;
    this.atlas = acquireSharedGlyphAtlas(spec, metrics);
    releaseSharedGlyphAtlas(prev);
    this.atlasGen = -1;
    this.atlasVersion = -1;
  }

  render(scene: RenderScene) {
    const { grid, palette, cursor } = scene;
    const gl = this.gl;
    if (gl.isContextLost()) throw new WebGLContextLostError();
    const cw = this.metrics.width;
    const ch = this.metrics.height;
    const [br, bg, bb] = rgba(palette.background);
    const ba = palette.backgroundAlpha;
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.clearColor(br * ba, bg * ba, bb * ba, ba);
    gl.clear(gl.COLOR_BUFFER_BIT);

    let bgCount = 0;
    let glyphCount = 0;

    for (let attempt = 0; attempt < 2; attempt++) {
      bgCount = 0;
      glyphCount = 0;
      const genStart = this.atlas.generation;
      const atlasSize = this.atlas.size;

      for (let y = 0; y < grid.rows; y++) {
        const base = y * grid.cols;
        for (let x = 0; x < grid.cols; x++) {
          const idx = base + x;
          const style = cellStyle(grid, idx, x, y, palette, cursor);
          const x0 = x * cw;
          const y0 = y * ch;
          const w = cw * (style.wide ? 2 : 1);
          if (style.paintBg) {
            bgCount = this.pushBgQuad(bgCount, x0, y0, w, ch, style.bg);
          }
          if (!style.drawGlyph) continue;
          const cp = grid.chars[idx] ?? 0x20;
          const g = this.atlas.get(cp, style.bold, style.italic, style.wide);
          if (!g) continue;
          const u0 = g.x / atlasSize;
          const v0 = g.y / atlasSize;
          const u1 = (g.x + g.w) / atlasSize;
          const v1 = (g.y + g.h) / atlasSize;
          const gx = x0 + g.dx / this.dpr;
          const gy = y0 + g.dx / this.dpr; // pad is symmetric; top also uses PAD
          // Prefer exact cell placement; atlas glyph includes PAD so offset by dx.
          const gw = g.w / this.dpr;
          const gh = g.h / this.dpr;
          glyphCount = this.pushGlyphQuad(glyphCount, gx, gy, gw, gh, u0, v0, u1, v1, style.fg);
          if (style.underline || style.doubleUnderline) {
            bgCount = this.pushBgQuad(bgCount, x0, y0 + ch - 1.5, w, 1, style.fg);
            if (style.doubleUnderline) {
              bgCount = this.pushBgQuad(bgCount, x0, y0 + ch - 3.5, w, 1, style.fg);
            }
          }
          if (style.strike) {
            bgCount = this.pushBgQuad(bgCount, x0, y0 + ch * 0.5, w, 1, style.fg);
          }
        }
      }

      // If the shared/shrunk atlas filled and wrapped mid-frame, rebuild vertices once against the new page.
      if (this.atlas.generation === genStart) break;
    }

    bgCount = this.drawNonBlockCursor(bgCount, cursor, cw, ch, palette);

    // Upload atlas if changed. Sample alpha — Canvas 2D AA lives in the A channel.
    if (this.atlas.version !== this.atlasVersion || this.atlas.generation !== this.atlasGen) {
      gl.bindTexture(gl.TEXTURE_2D, this.atlasTex);
      gl.texImage2D(
        gl.TEXTURE_2D,
        0,
        gl.RGBA,
        gl.RGBA,
        gl.UNSIGNED_BYTE,
        this.atlas.canvas as TexImageSource,
      );
      this.atlas.markUploaded();
      this.atlasGen = this.atlas.generation;
      this.atlasVersion = this.atlas.version;
    }

    const resCss: [number, number] = [this.cssW || 1, this.cssH || 1];

    if (bgCount > 0) {
      gl.useProgram(this.bgProg);
      gl.uniform2f(this.bgResLoc, resCss[0], resCss[1]);
      gl.bindVertexArray(this.bgVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.bgBuf);
      const slice = this.bgVerts.subarray(0, bgCount);
      if (bgCount <= this.bgBufFloatCap) {
        gl.bufferSubData(gl.ARRAY_BUFFER, 0, slice);
      } else {
        gl.bufferData(gl.ARRAY_BUFFER, slice, gl.DYNAMIC_DRAW);
        this.bgBufFloatCap = bgCount;
      }
      gl.drawArrays(gl.TRIANGLES, 0, bgCount / 6);
    }

    if (glyphCount > 0) {
      gl.useProgram(this.glyphProg);
      gl.uniform2f(this.glyphResLoc, resCss[0], resCss[1]);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.atlasTex);
      gl.uniform1i(this.glyphAtlasLoc, 0);
      gl.bindVertexArray(this.glyphVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.glyphBuf);
      const slice = this.glyphVerts.subarray(0, glyphCount);
      if (glyphCount <= this.glyphBufFloatCap) {
        gl.bufferSubData(gl.ARRAY_BUFFER, 0, slice);
      } else {
        gl.bufferData(gl.ARRAY_BUFFER, slice, gl.DYNAMIC_DRAW);
        this.glyphBufFloatCap = glyphCount;
      }
      gl.drawArrays(gl.TRIANGLES, 0, glyphCount / 8);
    }

    if (gl.isContextLost()) throw new WebGLContextLostError();
    if (gl.getError() !== gl.NO_ERROR) throw new Error('termgrid: WebGL draw failed');
    grid.clearDirty();
  }

  private ensureBgCap(needed: number) {
    if (needed <= this.bgVerts.length) return;
    let nextCap = Math.max(4096, this.bgVerts.length);
    while (nextCap < needed) nextCap *= 2;
    const grown = new Float32Array(nextCap);
    grown.set(this.bgVerts);
    this.bgVerts = grown;
  }

  private ensureGlyphCap(needed: number) {
    if (needed <= this.glyphVerts.length) return;
    let nextCap = Math.max(8192, this.glyphVerts.length);
    while (nextCap < needed) nextCap *= 2;
    const grown = new Float32Array(nextCap);
    grown.set(this.glyphVerts);
    this.glyphVerts = grown;
  }

  private pushBgQuad(
    offset: number,
    x: number,
    y: number,
    w: number,
    h: number,
    rgb: number,
  ): number {
    this.ensureBgCap(offset + 36);
    const out = this.bgVerts;
    const x1 = x + w;
    const y1 = y + h;
    const r = ((rgb >> 16) & 0xff) / 255;
    const g = ((rgb >> 8) & 0xff) / 255;
    const b = (rgb & 0xff) / 255;
    let i = offset;
    out[i++] = x;  out[i++] = y;  out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x1; out[i++] = y;  out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x;  out[i++] = y1; out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x;  out[i++] = y1; out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x1; out[i++] = y;  out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x1; out[i++] = y1; out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    return i;
  }

  private pushGlyphQuad(
    offset: number,
    x: number,
    y: number,
    w: number,
    h: number,
    u0: number,
    v0: number,
    u1: number,
    v1: number,
    rgb: number,
  ): number {
    this.ensureGlyphCap(offset + 48);
    const out = this.glyphVerts;
    const x1 = x + w;
    const y1 = y + h;
    const r = ((rgb >> 16) & 0xff) / 255;
    const g = ((rgb >> 8) & 0xff) / 255;
    const b = (rgb & 0xff) / 255;
    let i = offset;
    out[i++] = x;  out[i++] = y;  out[i++] = u0; out[i++] = v0; out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x1; out[i++] = y;  out[i++] = u1; out[i++] = v0; out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x;  out[i++] = y1; out[i++] = u0; out[i++] = v1; out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x;  out[i++] = y1; out[i++] = u0; out[i++] = v1; out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x1; out[i++] = y;  out[i++] = u1; out[i++] = v0; out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    out[i++] = x1; out[i++] = y1; out[i++] = u1; out[i++] = v1; out[i++] = r; out[i++] = g; out[i++] = b; out[i++] = 1;
    return i;
  }

  private drawNonBlockCursor(
    bgCount: number,
    cursor: CursorState | null,
    cw: number,
    ch: number,
    palette: Palette,
  ): number {
    if (!cursor || !cursor.visible || cursor.shape === CURSOR_BLOCK) return bgCount;
    if (cursor.col < 0 || cursor.line < 0) return bgCount;
    const x = cursor.col * cw;
    const y = cursor.line * ch;
    const c = palette.cursor;
    switch (cursor.shape) {
      case CURSOR_UNDERLINE:
        return this.pushBgQuad(bgCount, x, y + ch - 2, cw, 2, c);
      case CURSOR_BEAM:
        return this.pushBgQuad(bgCount, x, y, 2, ch, c);
      case CURSOR_HOLLOW: {
        bgCount = this.pushBgQuad(bgCount, x, y, cw, 1, c);
        bgCount = this.pushBgQuad(bgCount, x, y + ch - 1, cw, 1, c);
        bgCount = this.pushBgQuad(bgCount, x, y, 1, ch, c);
        bgCount = this.pushBgQuad(bgCount, x + cw - 1, y, 1, ch, c);
        return bgCount;
      }
      default:
        return bgCount;
    }
  }

  dispose() {
    const gl = this.gl;
    if (!gl.isContextLost()) {
      gl.deleteProgram(this.bgProg);
      gl.deleteProgram(this.glyphProg);
      gl.deleteBuffer(this.bgBuf);
      gl.deleteBuffer(this.glyphBuf);
      gl.deleteVertexArray(this.bgVao);
      gl.deleteVertexArray(this.glyphVao);
      gl.deleteTexture(this.atlasTex);
      gl.getExtension('WEBGL_lose_context')?.loseContext();
    }
    releaseSharedGlyphAtlas(this.atlas);
    this.bgVerts = new Float32Array(0);
    this.glyphVerts = new Float32Array(0);
    this.bgBufFloatCap = 0;
    this.glyphBufFloatCap = 0;
    this.canvas.width = 0;
    this.canvas.height = 0;
  }
}
