import { getTauriInvoke } from './tauriBridge';

export interface WebCapabilities {
  localShell: boolean;
  serial: boolean;
  tunnels: boolean;
  mcp: boolean;
  desktop: boolean;
}

export interface WebAuthStatus {
  authenticated: boolean;
  capabilities?: WebCapabilities;
}

export const DEFAULT_DESKTOP_CAPABILITIES: WebCapabilities = {
  localShell: true,
  serial: true,
  tunnels: true,
  mcp: true,
  desktop: true,
};

export const DEFAULT_WEB_CAPABILITIES: WebCapabilities = {
  localShell: false,
  serial: false,
  tunnels: false,
  mcp: false,
  desktop: false,
};

export const WEB_AUTH_REQUIRED_EVENT = 'aerotab:web-auth-required';

let currentCapabilities: WebCapabilities = getTauriInvoke()
  ? DEFAULT_DESKTOP_CAPABILITIES
  : DEFAULT_WEB_CAPABILITIES;

export function setWebCapabilities(caps: WebCapabilities): void {
  currentCapabilities = caps;
}

export function getWebCapabilities(): WebCapabilities {
  return currentCapabilities;
}

export function isDesktopRuntime(): boolean {
  return Boolean(getTauriInvoke());
}

export async function fetchWebAuthStatus(): Promise<WebAuthStatus> {
  const resp = await fetch('/api/auth/status', {
    method: 'GET',
    credentials: 'same-origin',
  });
  if (!resp.ok) {
    return { authenticated: false };
  }
  return (await resp.json()) as WebAuthStatus;
}

export class WebAuthError extends Error {
  code: 'rate_limited' | 'invalid_password' | 'failed';
  status: number;

  constructor(code: 'rate_limited' | 'invalid_password' | 'failed', status: number) {
    super(code);
    this.name = 'WebAuthError';
    this.code = code;
    this.status = status;
  }
}

export async function loginWeb(password: string): Promise<WebAuthStatus> {
  const resp = await fetch('/api/auth/login', {
    method: 'POST',
    credentials: 'same-origin',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ password }),
  });
  if (resp.status === 429) {
    throw new WebAuthError('rate_limited', resp.status);
  }
  if (resp.status === 401 || resp.status === 403) {
    throw new WebAuthError('invalid_password', resp.status);
  }
  if (!resp.ok) {
    throw new WebAuthError('failed', resp.status);
  }
  return (await resp.json()) as WebAuthStatus;
}

export async function logoutWeb(): Promise<void> {
  await fetch('/api/auth/logout', {
    method: 'POST',
    credentials: 'same-origin',
  });
}
