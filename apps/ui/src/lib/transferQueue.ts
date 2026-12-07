export type TransferStatus =
  | 'queued'
  | 'running'
  | 'pausing'
  | 'paused'
  | 'canceling'
  | 'done'
  | 'error'
  | 'canceled'
  | 'interrupted';
export interface FileEndpoint { kind: 'local' | 'remote'; path: string; sessionId?: string; profileId?: string; label?: string; file?: Blob }
export interface TransferRequest { name: string; source: FileEndpoint; destination: FileEndpoint; entryKind: 'File' | 'Dir'; size: number; mode?: 'relay' | 'direct'; conflict?: 'ask' | 'skip' | 'overwrite' }
export interface TransferTask extends TransferRequest {
  id: string;
  status: TransferStatus;
  transferred: number;
  message?: string;
  attempts: number;
  speedBps?: number;
  durationMs?: number;
  avgSpeedBps?: number;
  createdAt?: number;
  startedAt?: number;
  finishedAt?: number;
}
export interface TransferContext { checkCanceled(): void; progress(bytes: number, total?: number): void }
type Lease = { release(): void };

export class TransferQueue {
  tasks: TransferTask[] = [];
  private listeners = new Set<() => void>();
  private leases = new Map<string, Lease[]>();
  private processing?: Promise<void>;
  private canceled = new Set<string>();
  private paused = new Set<string>();
  private pendingRemove = new Set<string>();
  constructor(private execute: (task: TransferTask, context: TransferContext) => Promise<void>, private retain: (id: string) => Lease, private cancelExecutor?: (id: string) => Promise<unknown>) {}
  subscribe(listener: () => void) { this.listeners.add(listener); listener(); return () => { this.listeners.delete(listener); }; }
  private emit() { for (const fn of this.listeners) fn(); }

  private retainTaskLeases(task: TransferTask): boolean {
    if (this.leases.has(task.id)) return true;
    const held: Lease[] = [];
    for (const ep of [task.source, task.destination]) {
      if (ep.kind !== 'remote') continue;
      if (ep.sessionId) {
        try {
          held.push(this.retain(ep.sessionId));
          continue;
        } catch {
          if (ep.profileId) {
            // Clear stale sessionId so execute() reconnects cleanly via profileId.
            ep.sessionId = undefined;
            continue;
          }
          held.forEach((l) => l.release());
          return false;
        }
      }
      if (!ep.profileId) {
        held.forEach((l) => l.release());
        return false;
      }
    }
    this.leases.set(task.id, held);
    return true;
  }

  enqueue(request: TransferRequest): string {
    if (request.source.kind === 'local' && request.destination.kind === 'local') throw new Error('Local-to-local transfer is not supported');
    const held: Lease[] = [];
    try { for (const e of [request.source, request.destination]) if (e.sessionId) held.push(this.retain(e.sessionId)); } catch (e) { held.forEach(l => l.release()); throw e; }
    const id = `transfer-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    this.leases.set(id, held);
    this.tasks.push({ ...request, source: { ...request.source }, destination: { ...request.destination }, id, status: 'queued', transferred: 0, attempts: 1, createdAt: Date.now() });
    this.emit();
    this.start();
    return id;
  }

  pause(id: string) {
    const task = this.tasks.find((t) => t.id === id);
    if (!task) return;
    if (task.status === 'queued') {
      task.status = 'paused';
      task.speedBps = undefined;
      this.emit();
      return;
    }
    if (task.status === 'running') {
      this.paused.add(id);
      task.status = 'pausing';
      task.speedBps = undefined;
      this.emit();
      void this.cancelExecutor?.(id).catch(() => {});
    }
  }

  resume(id: string) {
    const task = this.tasks.find((t) => t.id === id);
    if (!task || task.status !== 'paused') return;
    if (!this.retainTaskLeases(task)) {
      task.status = 'error';
      task.message = 'Remote session unavailable; reconnect and retry';
      this.emit();
      return;
    }
    this.paused.delete(id);
    task.status = 'queued';
    task.message = undefined;
    task.speedBps = undefined;
    this.emit();
    this.start();
  }

  cancel(id: string) {
    const task = this.tasks.find(t => t.id === id);
    if (!task || !['queued', 'running', 'pausing', 'paused'].includes(task.status)) return;
    this.paused.delete(id);
    this.canceled.add(id);
    if (task.status === 'queued' || task.status === 'paused') {
      task.status = 'canceled';
      task.speedBps = undefined;
      this.release(id);
      this.canceled.delete(id);
    } else {
      task.status = 'canceling';
      task.speedBps = undefined;
      void this.cancelExecutor?.(id).catch(() => {});
    }
    this.emit();
  }

  retry(id: string): boolean {
    const t = this.tasks.find(t => t.id === id);
    if (!t || !['error', 'canceled', 'interrupted'].includes(t.status)) return false;
    if (!this.retainTaskLeases(t)) {
      t.message = 'Remote session unavailable; reconnect or keep profile saved';
      this.emit();
      return false;
    }
    t.status = 'queued';
    t.message = undefined;
    t.speedBps = undefined;
    t.finishedAt = undefined;
    t.attempts += 1;
    this.emit();
    this.start();
    return true;
  }

  pauseMany(ids: Iterable<string>) {
    for (const id of ids) this.pause(id);
  }

  resumeMany(ids: Iterable<string>) {
    for (const id of ids) this.resume(id);
  }

  retryMany(ids: Iterable<string>): { started: number; failed: number } {
    let started = 0;
    let failed = 0;
    for (const id of ids) {
      if (this.retry(id)) started += 1;
      else {
        const t = this.tasks.find((item) => item.id === id);
        if (t && ['error', 'canceled', 'interrupted'].includes(t.status)) failed += 1;
      }
    }
    return { started, failed };
  }

  clearFinished() { this.tasks = this.tasks.filter(t => ['queued', 'running', 'pausing', 'paused', 'canceling'].includes(t.status)); this.emit(); }

  remove(ids: Iterable<string>) {
    const target = new Set(ids);
    if (target.size === 0) return;
    for (const id of target) {
      const task = this.tasks.find((t) => t.id === id);
      if (!task) continue;
      if (['running', 'pausing', 'canceling'].includes(task.status)) {
        this.pendingRemove.add(id);
        this.cancel(id);
      } else if (task.status === 'queued' || task.status === 'paused') {
        this.cancel(id);
      }
    }
    this.tasks = this.tasks.filter((t) => !target.has(t.id) || ['running', 'pausing', 'canceling'].includes(t.status));
    this.emit();
  }

  private release(id: string) { this.leases.get(id)?.forEach(l => l.release()); this.leases.delete(id); }
  private start() { if (this.processing) return; this.processing = this.run().finally(() => { this.processing = undefined; if (this.tasks.some(t => t.status === 'queued')) this.start(); }); }
  async idle() { while (this.processing) await this.processing; }

  private async run() {
    for (;;) {
      const task = this.tasks.find(t => t.status === 'queued'); if (!task) return;
      task.status = 'running';
      task.speedBps = undefined;
      task.durationMs = undefined;
      task.avgSpeedBps = undefined;
      task.finishedAt = undefined;
      this.emit();
      const startedAt = Date.now();
      task.startedAt = startedAt;
      const startBytes = task.transferred;
      let lastBytes = task.transferred;
      let lastTime = startedAt;
      const context: TransferContext = {
        checkCanceled: () => {
          if (this.canceled.has(task.id) || this.paused.has(task.id)) throw new Error('Canceled');
        },
        progress: (bytes, total) => {
          task.transferred = bytes;
          if (total !== undefined) task.size = total;
          const now = Date.now();
          const dt = now - lastTime;
          if (dt >= 400) {
            const delta = Math.max(0, bytes - lastBytes);
            const instant = (delta * 1000) / dt;
            task.speedBps = task.speedBps === undefined ? instant : Math.round(task.speedBps * 0.4 + instant * 0.6);
            lastBytes = bytes;
            lastTime = now;
          }
          this.emit();
        },
      };
      try {
        await this.execute(task, context);
        context.checkCanceled();
        const elapsedMs = Math.max(1, Date.now() - startedAt);
        const movedBytes = Math.max(0, task.transferred - startBytes);
        task.durationMs = elapsedMs;
        task.avgSpeedBps = movedBytes > 0 ? Math.round((movedBytes * 1000) / elapsedMs) : undefined;
        task.status = 'done';
        task.speedBps = undefined;
        task.finishedAt = Date.now();
      } catch (e) {
        if (this.paused.has(task.id) && !this.canceled.has(task.id)) {
          task.status = 'paused';
          task.message = undefined;
        } else {
          task.status = this.canceled.has(task.id) ? 'canceled' : 'error';
          task.message = e instanceof Error ? e.message : String(e);
          task.finishedAt = Date.now();
        }
        task.speedBps = undefined;
      } finally {
        if (task.status !== 'paused') {
          this.release(task.id);
        }
        this.paused.delete(task.id);
        this.canceled.delete(task.id);
        task.speedBps = undefined;
        if (this.pendingRemove.delete(task.id)) {
          this.release(task.id);
          this.tasks = this.tasks.filter((t) => t.id !== task.id);
        }
        this.emit();
      }
    }
  }

  serialize() {
    return this.tasks.slice(-200).map(t => ({
      id: t.id,
      name: t.name,
      entryKind: t.entryKind,
      size: t.size,
      transferred: t.transferred,
      attempts: t.attempts,
      message: t.message,
      durationMs: t.durationMs,
      avgSpeedBps: t.avgSpeedBps,
      createdAt: t.createdAt,
      startedAt: t.startedAt,
      finishedAt: t.finishedAt,
      status: ['queued', 'running', 'pausing', 'paused', 'canceling'].includes(t.status) ? 'interrupted' : t.status,
      source: { kind: t.source.kind, profileId: t.source.profileId, path: t.source.path },
      destination: { kind: t.destination.kind, profileId: t.destination.profileId, path: t.destination.path },
    }));
  }

  restore(rows: unknown) {
    if (!Array.isArray(rows) || this.tasks.length) return;
    for (const row of rows.slice(-200)) {
      if (!row || typeof row.name !== 'string' || !row.source || !row.destination) continue;
      this.tasks.push({
        id: String(row.id),
        name: row.name,
        entryKind: row.entryKind === 'Dir' ? 'Dir' : 'File',
        size: Number(row.size) || 0,
        transferred: Number(row.transferred) || 0,
        attempts: Number(row.attempts) || 1,
        message: typeof row.message === 'string' ? row.message : undefined,
        durationMs: typeof row.durationMs === 'number' && Number.isFinite(row.durationMs) ? row.durationMs : undefined,
        avgSpeedBps: typeof row.avgSpeedBps === 'number' && Number.isFinite(row.avgSpeedBps) ? row.avgSpeedBps : undefined,
        createdAt: typeof row.createdAt === 'number' && Number.isFinite(row.createdAt) ? row.createdAt : undefined,
        startedAt: typeof row.startedAt === 'number' && Number.isFinite(row.startedAt) ? row.startedAt : undefined,
        finishedAt: typeof row.finishedAt === 'number' && Number.isFinite(row.finishedAt) ? row.finishedAt : undefined,
        status: ['done', 'error', 'canceled'].includes(row.status) ? row.status : 'interrupted',
        source: { kind: row.source.kind, profileId: row.source.profileId, path: row.source.path },
        destination: { kind: row.destination.kind, profileId: row.destination.profileId, path: row.destination.path },
      });
    }
    this.emit();
  }
}

/** Short reads are legal; zero bytes before the declared EOF are not. No 32-bit coercion.
 *  `startOffset` resumes after a partial destination (breakpoint resume). */
export async function copyChunks(
  size: number,
  read: (offset: number, len: number) => Promise<Uint8Array>,
  write: (offset: number, bytes: Uint8Array) => Promise<unknown>,
  progress: (bytes: number) => void,
  check = () => {},
  chunkSize = 1024 * 1024,
  startOffset = 0,
): Promise<number> {
  if (!Number.isSafeInteger(size) || size < 0) throw new Error('Invalid file size');
  if (!Number.isSafeInteger(startOffset) || startOffset < 0 || startOffset > size) {
    throw new Error(`Invalid resume offset ${startOffset}/${size}`);
  }
  let offset = startOffset;
  if (size === 0) { check(); await write(0, new Uint8Array()); progress(0); check(); return 0; }
  if (offset > 0) progress(offset);
  while (offset < size) {
    check();
    const len = Math.min(chunkSize, size - offset);
    const bytes = await read(offset, len);
    check();
    if (bytes.byteLength === 0) throw new Error(`Unexpected EOF at ${offset}/${size}; partial destination retained`);
    if (bytes.byteLength > len) throw new Error('Read exceeded requested length');
    await write(offset, bytes);
    offset += bytes.byteLength;
    progress(offset);
  }
  check();
  return offset;
}

/** Choose resume offset for an existing destination. Partial files resume; complete/larger need overwrite. */
export function resumeOffsetForDestination(destSize: number, sourceSize: number): 'resume' | 'conflict' | 'skip-complete' {
  if (!Number.isFinite(destSize) || destSize <= 0) return 'conflict';
  if (destSize === sourceSize) return 'skip-complete';
  if (destSize < sourceSize) return 'resume';
  return 'conflict';
}
