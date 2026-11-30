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

export async function listenTauriEvent<T>(
  eventName: string,
  handler: (payload: T) => void,
  target: TauriEventTarget = { kind: 'Any' },
): Promise<(() => void) | null> {
  const w = tauriHost();
  if (!w) return null;
  const callback = (event: { payload: T }) => handler(event.payload);
  if (typeof w.__TAURI__?.event?.listen === 'function') {
    return w.__TAURI__.event.listen(eventName, callback, { target });
  }
  const internal = w.__TAURI_INTERNALS__;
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
