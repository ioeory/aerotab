/** Human-readable byte sizes for transfer progress and file lists. */
export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return '—';
  if (n < 1024) return `${Math.round(n)} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

/** e.g. `125.2 MB / 335.6 MB` — never raw byte dumps in the queue UI. */
export function formatByteProgress(transferred: number, total: number): string {
  return `${formatBytes(transferred)} / ${formatBytes(total)}`;
}
