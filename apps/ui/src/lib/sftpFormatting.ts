export type FileSortKey = 'name' | 'mtime' | 'mode' | 'owner' | 'size';
export type FileSortDir = 'asc' | 'desc';

export interface FileSortState {
  key: FileSortKey;
  dir: FileSortDir;
}

export interface SortableFileEntry {
  name: string;
  kind: string;
  size: number;
  mtime?: number | null;
  mode?: number;
  owner?: string | null;
  uid?: number | null;
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'] as const;

export function formatUnixMode(mode: number): string {
  if (!Number.isFinite(mode) || mode <= 0) return '';
  const bits = mode & 0o7777;
  if (bits === 0) return '';

  const chars = [
    bits & 0o400 ? 'r' : '-',
    bits & 0o200 ? 'w' : '-',
    bits & 0o100 ? (bits & 0o4000 ? 's' : 'x') : (bits & 0o4000 ? 'S' : '-'),
    bits & 0o040 ? 'r' : '-',
    bits & 0o020 ? 'w' : '-',
    bits & 0o010 ? (bits & 0o2000 ? 's' : 'x') : (bits & 0o2000 ? 'S' : '-'),
    bits & 0o004 ? 'r' : '-',
    bits & 0o002 ? 'w' : '-',
    bits & 0o001 ? (bits & 0o1000 ? 't' : 'x') : (bits & 0o1000 ? 'T' : '-'),
  ];
  return chars.join('');
}

export function formatFileDate(mtimeSec: number | null | undefined, nowMs = Date.now()): string {
  if (mtimeSec === null || mtimeSec === undefined || !Number.isFinite(mtimeSec) || mtimeSec <= 0) {
    return '';
  }
  const d = new Date(mtimeSec * 1000);
  if (Number.isNaN(d.getTime())) return '';
  const now = new Date(nowMs);
  const day = String(d.getDate()).padStart(2, '0');
  const mon = MONTHS[d.getMonth()] ?? '';
  if (d.getFullYear() === now.getFullYear()) {
    const hh = String(d.getHours()).padStart(2, '0');
    const mm = String(d.getMinutes()).padStart(2, '0');
    return `${day} ${mon} ${hh}:${mm}`;
  }
  return `${day} ${mon} ${d.getFullYear()}`;
}

export function formatOwner(entry: { owner?: string | null; uid?: number | null }): string {
  const owner = entry.owner?.trim();
  const hasUid = entry.uid !== null && entry.uid !== undefined && Number.isFinite(entry.uid);
  if (owner && hasUid) return `${owner} [${entry.uid}]`;
  if (owner) return owner;
  if (hasUid) return `[${entry.uid}]`;
  return '';
}

function isDirKind(kind: string): boolean {
  return kind === 'Dir' || kind === 'dir';
}

export function sortFileEntries<T extends SortableFileEntry>(list: T[], sort: FileSortState): T[] {
  const factor = sort.dir === 'asc' ? 1 : -1;
  return list.toSorted((a, b) => {
    const aDir = isDirKind(a.kind);
    const bDir = isDirKind(b.kind);
    if (aDir !== bDir) return aDir ? -1 : 1;

    let cmp = 0;
    if (sort.key === 'mtime') {
      cmp = (a.mtime ?? -1) - (b.mtime ?? -1);
    } else if (sort.key === 'mode') {
      cmp = ((a.mode ?? 0) & 0o7777) - ((b.mode ?? 0) & 0o7777);
    } else if (sort.key === 'owner') {
      cmp = formatOwner(a).localeCompare(formatOwner(b), undefined, { sensitivity: 'base' });
    } else if (sort.key === 'size') {
      cmp = (a.size ?? 0) - (b.size ?? 0);
    } else {
      cmp = a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });
    }

    if (cmp !== 0) return cmp * factor;
    return a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });
  });
}

export function filterFileEntries<T extends { name: string }>(list: T[], query: string): T[] {
  const q = query.trim().toLowerCase();
  if (!q) return list;
  return list.filter((entry) => entry.name.toLowerCase().includes(q));
}

export function parseChmodInput(input: string, currentMode?: number): number | null {
  const trimmed = input.trim();
  if (!trimmed) return null;
  if (trimmed === 'u+x' || trimmed === 'a+x') {
    if (typeof currentMode !== 'number' || !Number.isFinite(currentMode)) return null;
    const base = currentMode & 0o7777;
    if (base === 0) return null;
    return base | (trimmed === 'u+x' ? 0o100 : 0o111);
  }
  if (!/^[0-7]{3,4}$/.test(trimmed)) return null;
  const parsed = Number.parseInt(trimmed, 8);
  return parsed <= 0o7777 ? parsed : null;
}

export function validateEntryName(name: string): string | null {
  const trimmed = name.trim();
  if (!trimmed) return 'empty';
  if (trimmed === '.' || trimmed === '..') return 'reserved';
  if (trimmed.includes('/')) return 'separator';
  if (trimmed.includes('\\')) return 'separator';
  if (/[\x00-\x1f\x7f]/.test(trimmed)) return 'control';
  return null;
}

export function normalizeLocalInputPath(raw: string): string {
  const trimmed = raw.trim();
  if (/^[A-Za-z]:$/.test(trimmed)) {
    return `${trimmed}\\`;
  }
  return trimmed;
}

export function quotePosixPath(path: string): string | null {
  if (!path || /[\x00-\x1f\x7f]/.test(path)) return null;
  return `'${path.replaceAll("'", "'\\''")}'`;
}

const ARCHIVE_SUFFIXES = ['.tar.gz', '.tgz', '.tar.bz2', '.tbz2', '.tar.xz', '.txz', '.zip', '.tar'] as const;
const BINARY_MEDIA_EXTS = new Set([
  'mp4', 'mkv', 'avi', 'mov', 'wmv', 'flv', 'webm', 'm4v', 'mp3', 'flac', 'wav', 'aac', 'ogg',
  'png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'psd', 'pdf', 'exe', 'dll', 'so', 'dylib',
  'bin', 'iso', 'img', 'dmg', 'msi', 'deb', 'rpm', 'apk', 'zip', 'tar', 'gz', 'bz2', 'xz', '7z',
  'rar', 'class', 'pyc', 'wasm', 'ttf', 'otf', 'woff', 'woff2', 'sqlite', 'db',
]);
const SCRIPT_EXTS = new Set(['sh', 'bash', 'zsh', 'fish', 'py', 'rb', 'pl', 'ps1', 'bat', 'cmd']);

export function isArchiveFilename(name: string): boolean {
  const lower = name.trim().toLowerCase();
  return ARCHIVE_SUFFIXES.some((ext) => lower.endsWith(ext));
}

export function isScriptFilename(name: string, mode = 0): boolean {
  const lower = name.trim().toLowerCase();
  const ext = lower.includes('.') ? lower.split('.').pop() ?? '' : '';
  return SCRIPT_EXTS.has(ext) || (mode & 0o111) !== 0;
}

export function isLikelyTextEditable(name: string, size = 0, maxBytes = 512 * 1024): boolean {
  if (size > maxBytes) return false;
  const trimmed = name.trim().toLowerCase();
  const dot = trimmed.lastIndexOf('.');
  if (dot <= 0 || dot === trimmed.length - 1) return true;
  const ext = trimmed.slice(dot + 1);
  return !BINARY_MEDIA_EXTS.has(ext);
}

export function formatTransferTimestamp(tsMs: number | undefined, nowMs = Date.now()): string {
  if (typeof tsMs !== 'number' || !Number.isFinite(tsMs) || tsMs <= 0) return '';
  const d = new Date(tsMs);
  if (Number.isNaN(d.getTime())) return '';
  const now = new Date(nowMs);
  const hh = String(d.getHours()).padStart(2, '0');
  const mm = String(d.getMinutes()).padStart(2, '0');
  const ss = String(d.getSeconds()).padStart(2, '0');
  const time = `${hh}:${mm}:${ss}`;
  if (
    d.getFullYear() === now.getFullYear()
    && d.getMonth() === now.getMonth()
    && d.getDate() === now.getDate()
  ) {
    return time;
  }
  const mon = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${mon}-${day} ${time}`;
}
