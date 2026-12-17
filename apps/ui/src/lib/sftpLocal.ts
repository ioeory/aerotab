import type { LocalEntry, SshProfileSpec } from './types';

export const SFTP_DRAG_LOCAL = 'application/x-aerotab-sftp-local';
export const SFTP_DRAG_REMOTE = 'application/x-aerotab-sftp-remote';
export const DRIVES_ROOT = '__drives__';

const LOCAL_PLAIN_PREFIX = 'aerotab-sftp-local:';
const REMOTE_PLAIN_PREFIX = 'aerotab-sftp-remote:';

/** Set drag payload (custom MIME + text/plain fallback for WebView2). */
export function setSftpDragData(dt: DataTransfer | null, mime: string, payload: string): void {
  if (!dt) return;
  dt.setData(mime, payload);
  const prefix = mime === SFTP_DRAG_LOCAL ? LOCAL_PLAIN_PREFIX : REMOTE_PLAIN_PREFIX;
  dt.setData('text/plain', `${prefix}${payload}`);
  dt.effectAllowed = 'copy';
}

/** Read drag payload written by {@link setSftpDragData}. */
export function readSftpDragData(dt: DataTransfer | null, mime: string): string {
  if (!dt) return '';
  const direct = dt.getData(mime);
  if (direct) return direct;
  const prefix = mime === SFTP_DRAG_LOCAL ? LOCAL_PLAIN_PREFIX : REMOTE_PLAIN_PREFIX;
  const plain = dt.getData('text/plain');
  if (plain.startsWith(prefix)) return plain.slice(prefix.length);
  return '';
}

export interface LocalDragPayload {
  path: string;
  name: string;
  kind: LocalEntry['kind'];
  size: number;
  items?: { path: string; name: string; kind: LocalEntry['kind']; size: number }[];
}

export interface RemoteDragPayload {
  path: string;
  name: string;
  kind: 'File' | 'Dir';
  size: number;
  sourceSessionId?: string;
  sourceProfileId?: string;
  sourceRegistryId?: string;
  sourceLabel?: string;
  sourceProfile?: SshProfileSpec;
  items?: { path: string; name: string; kind: 'File' | 'Dir'; size: number }[];
}

export function joinLocalPath(base: string, name: string): string {
  if (base === DRIVES_ROOT) return name;
  const sep = base.includes('\\') || /^[A-Za-z]:/.test(base) ? '\\' : '/';
  const trimmed = base.replace(/[/\\]+$/, '');
  if (!trimmed) {
    return base.startsWith('/') ? `/${name}` : name;
  }
  return `${trimmed}${sep}${name}`;
}

export function parentLocalPath(p: string): string {
  if (p === DRIVES_ROOT) return DRIVES_ROOT;
  const isUnc = p.startsWith('\\\\');
  const isUnixAbs = !isUnc && p.startsWith('/');
  const sep = p.includes('\\') || /^[A-Za-z]:/.test(p) ? '\\' : '/';
  const parts = p.split(/[/\\]/).filter(Boolean);
  if (parts.length === 0) return isUnixAbs ? '/' : p;
  if (parts.length === 1) {
    const head = parts[0]!;
    if (head.includes(':')) return DRIVES_ROOT;
    return isUnixAbs ? '/' : sep;
  }
  if (isUnc && parts.length === 2) {
    return `\\\\${parts[0]}\\${parts[1]}`;
  }
  parts.pop();
  const result = parts.join(sep);
  if (isUnc) return `\\\\${result}`;
  if (isUnixAbs) return `/${result}`;
  return parts.length === 1 && parts[0]!.includes(':') ? `${result}${sep}` : result;
}

export function localBreadcrumbs(cwd: string): { label: string; path: string }[] {
  if (cwd === DRIVES_ROOT) return [{ label: 'This PC', path: DRIVES_ROOT }];
  const win = cwd.includes('\\') || /^[A-Za-z]:/.test(cwd);
  if (win) {
    const normalized = cwd.replace(/\//g, '\\');
    const parts = normalized.split('\\').filter(Boolean);
    if (parts.length === 0) return [{ label: cwd, path: cwd }];
    const out: { label: string; path: string }[] = [];
    const first = parts[0]!;
    let acc = first.includes(':') ? `${first}\\` : first;
    out.push({ label: first, path: acc });
    for (const part of parts.slice(1)) {
      acc = joinLocalPath(acc, part);
      out.push({ label: part, path: acc });
    }
    return out;
  }
  const parts = cwd.split('/').filter(Boolean);
  const out: { label: string; path: string }[] = [{ label: '/', path: '/' }];
  let acc = '';
  for (const part of parts) {
    acc = acc ? `${acc}/${part}` : `/${part}`;
    out.push({ label: part, path: acc });
  }
  return out.length > 1 ? out : [{ label: '/', path: cwd || '/' }];
}

export function parseLocalDrag(data: string): LocalDragPayload | null {
  try {
    return JSON.parse(data) as LocalDragPayload;
  } catch {
    return null;
  }
}

export function parseRemoteDrag(data: string): RemoteDragPayload | null {
  try {
    return JSON.parse(data) as RemoteDragPayload;
  } catch {
    return null;
  }
}

export function normalizeLocalDragItems(
  payload: LocalDragPayload | null,
): { path: string; name: string; kind: LocalEntry['kind']; size: number }[] {
  if (!payload) return [];
  if (Array.isArray(payload.items) && payload.items.length > 0) return payload.items;
  return [{ path: payload.path, name: payload.name, kind: payload.kind, size: payload.size }];
}

export function normalizeRemoteDragItems(
  payload: RemoteDragPayload | null,
): { path: string; name: string; kind: 'File' | 'Dir'; size: number }[] {
  if (!payload) return [];
  if (Array.isArray(payload.items) && payload.items.length > 0) return payload.items;
  return [{ path: payload.path, name: payload.name, kind: payload.kind, size: payload.size }];
}
