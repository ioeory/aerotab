const PINS_STORAGE_KEY = 'aerotab.sftp.pins.v1';
const MAX_HISTORY = 50;
const MAX_PINS_PER_ENDPOINT = 25;

export class PathHistory {
  private entries: string[] = [];
  private index = -1;

  constructor(initialPath?: string) {
    if (initialPath) {
      this.entries = [initialPath];
      this.index = 0;
    }
  }

  current(): string {
    return this.index >= 0 ? (this.entries[this.index] ?? '') : '';
  }

  push(path: string): void {
    if (!path) return;
    if (this.current() === path) return;
    this.entries = this.entries.slice(0, this.index + 1);
    this.entries.push(path);
    if (this.entries.length > MAX_HISTORY) {
      const overflow = this.entries.length - MAX_HISTORY;
      this.entries = this.entries.slice(overflow);
    }
    this.index = this.entries.length - 1;
  }

  canBack(): boolean {
    return this.index > 0;
  }

  canForward(): boolean {
    return this.index >= 0 && this.index < this.entries.length - 1;
  }

  peekBack(): string | null {
    return this.canBack() ? (this.entries[this.index - 1] ?? null) : null;
  }

  peekForward(): string | null {
    return this.canForward() ? (this.entries[this.index + 1] ?? null) : null;
  }

  back(): string | null {
    if (!this.canBack()) return null;
    this.index -= 1;
    return this.current();
  }

  forward(): string | null {
    if (!this.canForward()) return null;
    this.index += 1;
    return this.current();
  }

  recent(limit = 12): string[] {
    const seen = new Set<string>();
    const out: string[] = [];
    for (let i = this.entries.length - 1; i >= 0; i -= 1) {
      const item = this.entries[i];
      if (!item || seen.has(item)) continue;
      seen.add(item);
      out.push(item);
      if (out.length >= limit) break;
    }
    return out;
  }
}

function readAllPins(): Record<string, string[]> {
  if (typeof localStorage === 'undefined') return {};
  try {
    const raw = localStorage.getItem(PINS_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object') return {};
    const out: Record<string, string[]> = {};
    for (const [key, value] of Object.entries(parsed)) {
      if (Array.isArray(value)) {
        out[key] = value.filter((item): item is string => typeof item === 'string' && item.length > 0);
      }
    }
    return out;
  } catch {
    return {};
  }
}

function writeAllPins(map: Record<string, string[]>): void {
  if (typeof localStorage === 'undefined') return;
  try {
    localStorage.setItem(PINS_STORAGE_KEY, JSON.stringify(map));
  } catch {
    /* ignore storage quota failures */
  }
}

export function loadPinnedPaths(endpointKey: string): string[] {
  if (!endpointKey) return [];
  return readAllPins()[endpointKey] ?? [];
}

export function isPathPinned(endpointKey: string, path: string): boolean {
  if (!endpointKey || !path) return false;
  return loadPinnedPaths(endpointKey).includes(path);
}

export function togglePinnedPath(endpointKey: string, path: string): string[] {
  if (!endpointKey || !path) return [];
  const all = readAllPins();
  const current = all[endpointKey] ?? [];
  const exists = current.includes(path);
  const next = exists
    ? current.filter((item) => item !== path)
    : [path, ...current].slice(0, MAX_PINS_PER_ENDPOINT);
  if (next.length > 0) all[endpointKey] = next;
  else delete all[endpointKey];
  writeAllPins(all);
  return next;
}
