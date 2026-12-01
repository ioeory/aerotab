/** Unified Tauri 2 global runtime bridge (safe no-op fallback in pure browser mode). */

export type TauriInvokeFn = <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T>;

export type TauriEventTarget =
  | { kind: 'Any' }
  | { kind: 'WebviewWindow'; label: string };

interface TauriEventApi {
  listen: <T>(
    event: string,
    callback: (event: { payload: T }) => void,
    options?: { target?: TauriEventTarget },
  ) => Promise<() => void>;
}

interface TauriInternalsApi {
  invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  transformCallback?: (callback: (data: unknown) => void, once?: boolean) => number;
  unregisterCallback?: (id: number) => void;
}

interface TauriGlobalWindow {
  __TAURI__?: {
    core?: { invoke?: TauriInvokeFn };
    invoke?: TauriInvokeFn;
    event?: TauriEventApi;
    webviewWindow?: { getCurrentWebviewWindow?: () => { show: () => Promise<void> } };
    os?: { platform?: () => string };
  };
  __TAURI_INTERNALS__?: TauriInternalsApi & {
    metadata?: { currentPlatform?: string };
  };
}

function tauriHost(): TauriGlobalWindow | null {
  if (typeof window === 'undefined') return null;
  return window as unknown as TauriGlobalWindow;
}

export function getTauriInvoke(): TauriInvokeFn | null {
  const w = tauriHost();
  if (!w) return null;
  const candidates: Array<TauriInvokeFn | undefined> = [
    w.__TAURI__?.core?.invoke?.bind(w.__TAURI__.core),
    w.__TAURI__?.invoke?.bind(w.__TAURI__),
    w.__TAURI_INTERNALS__?.invoke?.bind(w.__TAURI_INTERNALS__) as TauriInvokeFn | undefined,
  ];
  return candidates.find((fn): fn is TauriInvokeFn => typeof fn === 'function') ?? null;
}

export function invokeTauri<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> | null {
  const invoke = getTauriInvoke();
  if (!invoke) return null;
  return invoke<T>(cmd, args ?? {});
}

interface WebEventEntry {
  eventName: string;
  handler: (payload: unknown) => void;
}

export type WebEventsStatus = 'idle' | 'connecting' | 'connected' | 'reconnecting';

let webEventsWs: WebSocket | null = null;
let webEventsTimer: number | null = null;
let webEventsBackoffMs = 500;
let webEventsStatus: WebEventsStatus = 'idle';
const webEventListeners = new Set<WebEventEntry>();
const webEventsStatusListeners = new Set<(status: WebEventsStatus) => void>();

function setWebEventsStatus(next: WebEventsStatus): void {
  if (webEventsStatus === next) return;
  webEventsStatus = next;
  for (const listener of webEventsStatusListeners) {
    try {
      listener(next);
    } catch {
      /* ignore subscriber errors */
    }
  }
}

export function getWebEventsStatus(): WebEventsStatus {
  return webEventsStatus;
}

export function subscribeWebEventsStatus(listener: (status: WebEventsStatus) => void): () => void {
  webEventsStatusListeners.add(listener);
  return () => {
    webEventsStatusListeners.delete(listener);
  };
}

function eventsWsUrl(): string {
  const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${proto}//${window.location.host}/ws/events`;
}

function scheduleWebEventsReconnect(): void {
  if (webEventListeners.size === 0 || webEventsTimer != null) return;
  setWebEventsStatus('reconnecting');
  const delay = webEventsBackoffMs;
  webEventsBackoffMs = Math.min(5000, webEventsBackoffMs * 2);
  webEventsTimer = window.setTimeout(() => {
    webEventsTimer = null;
    ensureWebEventsSocket();
  }, delay);
}

function ensureWebEventsSocket(): void {
  if (typeof window === 'undefined' || typeof WebSocket === 'undefined') return;
  if (webEventListeners.size === 0 || webEventsWs) return;
  setWebEventsStatus(webEventsStatus === 'reconnecting' ? 'reconnecting' : 'connecting');
  const ws = new WebSocket(eventsWsUrl());
  webEventsWs = ws;
  ws.addEventListener('open', () => {
    webEventsBackoffMs = 500;
    setWebEventsStatus('connected');
  });
  ws.addEventListener('message', (ev) => {
    if (typeof ev.data !== 'string') return;
    try {
      const msg = JSON.parse(ev.data) as { event?: string; payload?: unknown };
      if (!msg.event) return;
      for (const entry of webEventListeners) {
        if (entry.eventName === msg.event) {
          entry.handler(msg.payload);
        }
      }
    } catch {
      /* ignore malformed event frames */
    }
  });
  ws.addEventListener('close', () => {
    if (webEventsWs === ws) webEventsWs = null;
    if (webEventListeners.size > 0) {
      scheduleWebEventsReconnect();
    } else {
      setWebEventsStatus('idle');
    }
  });
  ws.addEventListener('error', () => {
    try {
      ws.close();
    } catch {
      /* ignore */
    }
  });
}

export async function listenTauriEvent<T>(
  eventName: string,
  handler: (payload: T) => void,
  target: TauriEventTarget = { kind: 'Any' },
): Promise<(() => void) | null> {
  const w = tauriHost();
  const hasTauriEvent = Boolean(
    w
      && (typeof w.__TAURI__?.event?.listen === 'function'
        || (w.__TAURI_INTERNALS__
          && typeof w.__TAURI_INTERNALS__.transformCallback === 'function'
          && typeof w.__TAURI_INTERNALS__.unregisterCallback === 'function'
          && typeof w.__TAURI_INTERNALS__.invoke === 'function')),
  );
  if (!hasTauriEvent) {
    if (typeof window === 'undefined' || typeof WebSocket === 'undefined') return null;
    const entry: WebEventEntry = {
      eventName,
      handler: handler as (payload: unknown) => void,
    };
    webEventListeners.add(entry);
    ensureWebEventsSocket();
    return () => {
      webEventListeners.delete(entry);
      if (webEventListeners.size === 0) {
        if (webEventsTimer != null) {
          window.clearTimeout(webEventsTimer);
          webEventsTimer = null;
        }
        if (webEventsWs) {
          try {
            webEventsWs.close();
          } catch {
            /* ignore */
          }
          webEventsWs = null;
        }
        setWebEventsStatus('idle');
      }
    };
  }
  const callback = (event: { payload: T }) => handler(event.payload);
  if (typeof w?.__TAURI__?.event?.listen === 'function') {
    return w.__TAURI__.event.listen(eventName, callback, { target });
  }
  const internal = w?.__TAURI_INTERNALS__;
  if (
    !internal
    || typeof internal.transformCallback !== 'function'
    || typeof internal.unregisterCallback !== 'function'
    || typeof internal.invoke !== 'function'
  ) {
    return null;
  }
  const id = internal.transformCallback((raw) => callback(raw as { payload: T }));
  try {
    const eventId = await internal.invoke('plugin:event|listen', {
      event: eventName,
      target,
      handler: id,
    });
    return () => {
      internal.unregisterCallback?.(id);
      void internal.invoke?.('plugin:event|unlisten', { event: eventName, eventId }).catch(() => {});
    };
  } catch (error) {
    internal.unregisterCallback(id);
    throw error;
  }
}
