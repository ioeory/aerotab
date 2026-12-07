// JSON-RPC client. Picks Tauri invoke when available, falls back to HTTP /rpc.

interface TauriHostGlobal {
  __TAURI__?: { core?: { invoke?: <T>(cmd: string, args?: unknown) => Promise<T> } };
  __TAURI_INTERNALS__?: { invoke?: <T>(cmd: string, args?: unknown) => Promise<T> };
}

export interface RpcRequest {
  jsonrpc: '2.0';
  id: number;
  method: string;
  params?: unknown;
}

export interface RpcResponse<T = unknown> {
  jsonrpc: '2.0';
  id: number | null;
  result?: T;
  error?: { code: number; message: string };
}

export interface RpcClient {
  call<T = unknown>(method: string, params?: unknown): Promise<T>;
}

class HttpRpcClient implements RpcClient {
  private nextId = 1;
  constructor(private url = '/rpc') {}
  async call<T>(method: string, params: unknown = null): Promise<T> {
    const req: RpcRequest = { jsonrpc: '2.0', id: this.nextId++, method, params };
    const resp = await fetch(this.url, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(req),
    });
    const desktopHint = 'Open AeroTab desktop or connect a JSON-RPC backend; Vite alone only provides UI preview.';
    if (resp.status === 401) {
      if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent('aerotab:web-auth-required'));
      }
      throw new Error('Authentication required (HTTP 401)');
    }
    if (resp.status === 403) {
      try {
        const denied = (await resp.json()) as RpcResponse;
        if (denied?.error?.message) {
          throw new Error(denied.error.message);
        }
      } catch (e) {
        if (e instanceof Error && e.message) throw e;
      }
      throw new Error('Operation not permitted in Web mode (HTTP 403)');
    }
    if (!resp.ok) throw new Error(`RPC backend unavailable (HTTP ${resp.status}). ${desktopHint}`);
    const body = await resp.text();
    if (!body.trim()) throw new Error(`RPC backend returned an empty response. ${desktopHint}`);
    let json: RpcResponse<T>;
    try {
      json = JSON.parse(body);
    } catch {
      // Never include response bodies: they can contain credentials or proxy error details.
      throw new Error(`RPC backend returned invalid JSON. ${desktopHint}`);
    }
    if (!json || typeof json !== 'object' || json.jsonrpc !== '2.0' || json.id !== req.id
      || (Object.hasOwn(json, 'result') === Object.hasOwn(json, 'error'))
      || (Object.hasOwn(json, 'error') && (!json.error || typeof json.error.code !== 'number' || typeof json.error.message !== 'string'))) {
      throw new Error(`RPC backend returned an invalid JSON-RPC response. ${desktopHint}`);
    }
    if (json.error) throw new Error(`${json.error.code}: ${json.error.message}`);
    return json.result as T;
  }
}

interface TauriGlobal {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
}

class TauriRpcClient implements RpcClient {
  private nextId = 1;
  constructor(private tauri: TauriGlobal) {}
  async call<T>(method: string, params: unknown = null): Promise<T> {
    const req: RpcRequest = { jsonrpc: '2.0', id: this.nextId++, method, params };
    const json: RpcResponse<T> = await this.tauri.invoke('rpc', { frame: req });
    if (json.error) throw new Error(`${json.error.code}: ${json.error.message}`);
    return json.result as T;
  }
}

function resolveTauriInvoke(): (<T>(cmd: string, args?: Record<string, unknown>) => Promise<T>) | null {
  if (typeof window === 'undefined') return null;
  const w = window as unknown as TauriHostGlobal;
  return w.__TAURI__?.core?.invoke ?? w.__TAURI_INTERNALS__?.invoke ?? null;
}

export function selectClient(): RpcClient {
  const invoke = resolveTauriInvoke();
  if (invoke) {
    return new TauriRpcClient({ invoke: invoke as TauriGlobal['invoke'] });
  }
  return new HttpRpcClient();
}

export function b64encode(bytes: Uint8Array): string {
  const CHUNK = 0x8000;
  let bin = '';
  for (let i = 0; i < bytes.length; i += CHUNK) {
    bin += String.fromCharCode(...bytes.subarray(i, i + CHUNK));
  }
  return btoa(bin);
}

export function b64decode(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export function uuidv4(): string {
  if (crypto.randomUUID) return crypto.randomUUID();
  const r = crypto.getRandomValues(new Uint8Array(16));
  r[6] = ((r[6] ?? 0) & 0x0f) | 0x40;
  r[8] = ((r[8] ?? 0) & 0x3f) | 0x80;
  const h = Array.from(r, (b) => b.toString(16).padStart(2, '0')).join('');
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

/** Direct Tauri `invoke` for non-JSON-RPC commands (e.g. `check_update`).
 * Returns `null` when running in a browser/dev fallback without Tauri. */
export function tauriInvoke<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> | null {
  const invoke = resolveTauriInvoke();
  if (!invoke) return null;
  return invoke<T>(cmd, args);
}
