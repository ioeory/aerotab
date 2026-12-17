import type { RpcClient } from './rpc';
import { b64decode, b64encode, tauriInvoke } from './rpc';
import type { LocalEntry, SftpEntry, SshProfileSpec } from './types';
import { SftpConnections, type SftpLease } from './sftpConnections';
import {
  TransferQueue,
  copyChunks,
  resumeOffsetForDestination,
  type FileEndpoint,
  type TransferTask,
  type TransferContext,
} from './transferQueue';
import { appConfirm } from './confirm.svelte';
import { fileMessage } from './fileMessages';
import { joinLocalPath, parentLocalPath } from './sftpLocal';
import { listenTauriEvent } from './tauriBridge';
import { isDesktopRuntime } from './webCapabilities';
import { i18n } from './i18n.svelte';

export interface FileConnectionTarget { profile?: SshProfileSpec; profile_id?: string; sudo?: boolean }
export interface FileTransferService { connections: SftpConnections<FileConnectionTarget>; queue: TransferQueue }
const services = new WeakMap<RpcClient, FileTransferService>();
const join = (endpoint: FileEndpoint, base: string, name: string) =>
  endpoint.kind === 'local' ? joinLocalPath(base, name) : `${base.replace(/\/$/, '')}/${name}`;

async function local<T>(method: string, args: Record<string, unknown> = {}): Promise<T> {
  const promise = tauriInvoke<T>(method, args);
  if (!promise) throw new Error('Desktop file API unavailable');
  return promise;
}

interface SftpProgressPayload {
  transfer_id: string;
  transferred: number;
  total: number;
}

const activeProgressListeners = new Map<string, (transferred: number, total: number) => void>();
let progressBridgeReady = false;

function ensureProgressBridge() {
  if (progressBridgeReady) return;
  progressBridgeReady = true;
  void listenTauriEvent<SftpProgressPayload>('transfer:sftp-progress', (payload) => {
    if (!payload?.transfer_id) return;
    activeProgressListeners.get(payload.transfer_id)?.(payload.transferred, payload.total);
  });
}

function parentPathOf(endpoint: FileEndpoint, path: string): string {
  if (endpoint.kind === 'local') return parentLocalPath(path);
  return path.slice(0, path.lastIndexOf('/')) || '/';
}

function baseNameOf(path: string): string | undefined {
  return path.replace(/\\/g, '/').split('/').pop();
}

export function getFileTransferService(rpc: RpcClient): FileTransferService {
  const existing = services.get(rpc);
  if (existing) return existing;
  ensureProgressBridge();

  const connections = new SftpConnections<FileConnectionTarget>(
    async (target) => (await rpc.call<{ id: string }>('sftp.open', target)).id,
    (id) => rpc.call('sftp.close', { id }),
  );

  async function execute(task: TransferTask, context: TransferContext) {
    let transferred = 0;
    let total = task.size;
    const tempLeases: SftpLease[] = [];

    const ensureSession = async (endpoint: FileEndpoint): Promise<FileEndpoint> => {
      if (endpoint.kind !== 'remote' || endpoint.sessionId) return endpoint;
      if (!endpoint.profileId) throw new Error(i18n.t('transfer.sessionClosed'));
      const lease = connections.acquire(endpoint.profileId, { profile_id: endpoint.profileId });
      tempLeases.push(lease);
      const id = await lease.ready;
      return { ...endpoint, sessionId: id };
    };

    try {
      const source = await ensureSession(task.source);
      const dest = await ensureSession(task.destination);

      type CachedEntry = { kind: string; size: number };
      const dirCache = new Map<string, Map<string, CachedEntry>>();
      const cacheKey = (endpoint: FileEndpoint, dir: string) =>
        `${endpoint.kind}:${endpoint.sessionId ?? ''}:${dir}`;

      async function listDirCached(endpoint: FileEndpoint, dir: string): Promise<Map<string, CachedEntry>> {
        const key = cacheKey(endpoint, dir);
        const cached = dirCache.get(key);
        if (cached) return cached;
        const map = new Map<string, CachedEntry>();
        const entries =
          endpoint.kind === 'local'
            ? await local<LocalEntry[]>('local_list_dir', { path: dir })
            : await rpc.call<SftpEntry[]>('sftp.list', { id: endpoint.sessionId, path: dir });
        for (const entry of entries) {
          map.set(entry.name, { kind: entry.kind, size: entry.size });
        }
        dirCache.set(key, map);
        return map;
      }

      async function stat(endpoint: FileEndpoint, path: string): Promise<CachedEntry | null> {
        const parent = parentPathOf(endpoint, path);
        const name = baseNameOf(path);
        if (!name) return null;
        try {
          const map = await listDirCached(endpoint, parent);
          return map.get(name) ?? null;
        } catch (err) {
          if (endpoint === dest && endpoint.kind === 'local') {
            const msg = String(err).toLowerCase();
            if (
              msg.includes('no such file')
              || msg.includes('not found')
              || msg.includes('os error 2')
              || msg.includes('os error 3')
            ) {
              return null;
            }
          }
          throw err;
        }
      }

      async function conflict(path: string): Promise<boolean> {
        const found = await stat(dest, path);
        if (!found) return true;
        if (task.conflict === 'skip') return false;
        return task.conflict === 'overwrite' || appConfirm(fileMessage('conflict', path), { danger: true });
      }

      async function mkdir(endpoint: FileEndpoint, path: string) {
        if (endpoint.kind === 'local') {
          await local('local_mkdir', { path });
          dirCache.delete(cacheKey(endpoint, parentPathOf(endpoint, path)));
          return;
        }
        const found = await stat(endpoint, path);
        if (found) {
          if (found.kind !== 'Dir') throw new Error('Destination is not a directory');
          return;
        }
        await rpc.call('sftp.mkdir', { id: endpoint.sessionId, path });
        dirCache.delete(cacheKey(endpoint, parentPathOf(endpoint, path)));
      }

      if (task.mode === 'direct' && source.kind === 'remote' && dest.kind === 'remote') {
        if (!(await conflict(dest.path))) return;
        context.checkCanceled();
        const preflight = await rpc.call<{
          can_direct: boolean;
          dest_auth_ok: boolean;
          source_host_key: string;
          reasons: string[];
        }>('sftp.directPreflight', {
          source_session_id: source.sessionId,
          dest_session_id: dest.sessionId,
          probe_tools: true,
        });
        if (!preflight.can_direct || !preflight.dest_auth_ok) throw new Error(preflight.reasons.join('; '));
        // Always obtain explicit consent; never infer it from selecting a transport mode.
        if (
          !(await appConfirm(i18n.t('transfer.directConsentBody', { host: preflight.source_host_key }), {
            title: i18n.t('transfer.directConsentTitle'),
          }))
        ) {
          throw new Error(i18n.t('transfer.directConsentDenied'));
        }
        context.checkCanceled();
        await rpc.call('sftp.directTransfer', {
          transfer_id: task.id,
          source_session_id: source.sessionId,
          dest_session_id: dest.sessionId,
          source_path: source.path,
          kind: task.entryKind,
          dest_path: dest.path,
          consent_granted: true,
        });
        context.checkCanceled();
        const verified = await rpc.call<SftpEntry>('sftp.stat', { id: dest.sessionId, path: dest.path });
        if (task.entryKind === 'File' && (verified.kind !== 'File' || verified.size !== task.size)) {
          throw new Error(i18n.t('transfer.directVerifyFailed'));
        }
        context.progress(task.size);
        return;
      }

      async function copyFile(src: string, dst: string, size: number) {
        context.checkCanceled();
        const existing = await stat(dest, dst);
        let startOffset = 0;
        if (existing) {
          const isFile = existing.kind === 'File' || existing.kind === 'file';
          if (!isFile) throw new Error(fileMessage('unsupported'));
          const mode = resumeOffsetForDestination(existing.size, size);
          if (mode === 'resume' && task.conflict !== 'overwrite') {
            startOffset = existing.size;
            task.message = fileMessage('resuming', dst);
          } else if (mode === 'skip-complete' && task.conflict !== 'overwrite') {
            // Same-sized destination: treat as done unless the caller forced overwrite.
            if (task.conflict === 'skip') return;
            if (!(await appConfirm(fileMessage('conflict', dst), { danger: true }))) return;
            startOffset = 0;
          } else if (!(await conflict(dst))) {
            return;
          } else {
            startOffset = 0;
          }
        }
        context.checkCanceled();
        const base = transferred;
        if (startOffset > 0) context.progress(base + startOffset, total);
        dirCache.delete(cacheKey(dest, parentPathOf(dest, dst)));

        const desktop = isDesktopRuntime();
        if (desktop && source.kind === 'remote' && dest.kind === 'local') {
          activeProgressListeners.set(task.id, (bytes) => {
            context.progress(base + bytes, total);
          });
          try {
            const res = await rpc.call<{ bytes: number; total: number }>('sftp.downloadFile', {
              transfer_id: task.id,
              id: source.sessionId,
              remote_path: src,
              local_path: dst,
              start_offset: startOffset,
              create: startOffset === 0,
            });
            context.checkCanceled();
            const expected = res?.total || size;
            const written = res?.bytes ?? 0;
            if (expected > 0 && written < expected) {
              throw new Error(`Download incomplete: wrote ${written}/${expected} bytes`);
            }
            const completedSize = Math.max(written, expected);
            transferred += completedSize;
            context.progress(transferred, total);
          } finally {
            activeProgressListeners.delete(task.id);
          }
          return;
        }

        if (desktop && source.kind === 'local' && !source.file && dest.kind === 'remote') {
          activeProgressListeners.set(task.id, (bytes) => {
            context.progress(base + bytes, total);
          });
          try {
            const res = await rpc.call<{ bytes: number; total: number }>('sftp.uploadFile', {
              transfer_id: task.id,
              id: dest.sessionId,
              local_path: src,
              remote_path: dst,
              start_offset: startOffset,
              create: startOffset === 0,
            });
            context.checkCanceled();
            const expected = res?.total || size;
            const written = res?.bytes ?? 0;
            if (expected > 0 && written < expected) {
              throw new Error(`Upload incomplete: wrote ${written}/${expected} bytes`);
            }
            const completedSize = Math.max(written, expected);
            transferred += completedSize;
            context.progress(transferred, total);
          } finally {
            activeProgressListeners.delete(task.id);
          }
          return;
        }

        if (source.kind === 'remote' && dest.kind === 'remote') {
          activeProgressListeners.set(task.id, (bytes) => {
            context.progress(base + bytes, total);
          });
          try {
            const res = await rpc.call<{ bytes: number; total: number }>('sftp.relayFile', {
              transfer_id: task.id,
              source_session_id: source.sessionId,
              dest_session_id: dest.sessionId,
              source_path: src,
              dest_path: dst,
              start_offset: startOffset,
              create: startOffset === 0,
            });
            context.checkCanceled();
            const expected = res?.total || size;
            const written = res?.bytes ?? 0;
            if (expected > 0 && written < expected) {
              throw new Error(`Relay incomplete: wrote ${written}/${expected} bytes`);
            }
            const completedSize = Math.max(written, expected);
            transferred += completedSize;
            context.progress(transferred, total);
          } finally {
            activeProgressListeners.delete(task.id);
          }
          return;
        }

        await copyChunks(
          size,
          async (offset, len) => {
            if (source.file) return new Uint8Array(await source.file.slice(offset, offset + len).arrayBuffer());
            const value =
              source.kind === 'local'
                ? await local<{ data: string }>('local_read_chunk', { path: src, offset, len })
                : await rpc.call<{ data: string }>('sftp.readChunk', { id: source.sessionId, path: src, offset, len });
            return b64decode(value.data);
          },
          async (offset, bytes) => {
            // create/truncate only when writing from the start; resume must open existing file.
            const create = startOffset === 0 && offset === 0;
            if (dest.kind === 'local') await local('local_write_chunk', { path: dst, offset, data: b64encode(bytes), create });
            else await rpc.call('sftp.writeChunk', { id: dest.sessionId, path: dst, offset, data: b64encode(bytes), create });
          },
          (bytes) => context.progress(base + bytes, total),
          context.checkCanceled,
          1024 * 1024,
          startOffset,
        );
        transferred += size;
      }

      const files: { src: string; dst: string; size: number }[] = [];
      const dirs: string[] = [];
      async function plan(src: string, dst: string) {
        context.checkCanceled();
        dirs.push(dst);
        const entries =
          source.kind === 'local'
            ? await local<LocalEntry[]>('local_list_dir', { path: src })
            : await rpc.call<SftpEntry[]>('sftp.list', { id: source.sessionId, path: src });
        for (const entry of entries) {
          if (entry.name === '.' || entry.name === '..' || /[/\\]/.test(entry.name)) {
            throw new Error('Unsafe directory entry');
          }
          const childSource = join(source, src, entry.name);
          const childDest = join(dest, dst, entry.name);
          if (entry.kind === 'Dir' || entry.kind === 'dir') await plan(childSource, childDest);
          else if (entry.kind === 'File' || entry.kind === 'file') {
            files.push({ src: childSource, dst: childDest, size: entry.size });
          } else {
            throw new Error(fileMessage('unsupported'));
          }
        }
      }

      if (task.entryKind === 'Dir') {
        await plan(source.path, dest.path);
        total = files.reduce((sum, f) => sum + f.size, 0);
        context.progress(0, total);
        for (const dir of dirs) {
          context.checkCanceled();
          await mkdir(dest, dir);
        }
      } else {
        files.push({ src: source.path, dst: dest.path, size: task.size });
      }
      for (const file of files) await copyFile(file.src, file.dst, file.size);
    } finally {
      for (const lease of tempLeases) lease.release();
    }
  }

  const queue = new TransferQueue(
    execute,
    (id) => connections.retainSession(id),
    (id) => rpc.call('sftp.cancelTransfer', { transfer_id: id }),
  );
  const service = { connections, queue };
  services.set(rpc, service);
  if (typeof localStorage !== 'undefined') {
    try {
      queue.restore(JSON.parse(localStorage.getItem('aerotab.files.queue.v2') ?? '[]'));
    } catch {
      /* corrupt history must not prevent browsing */
    }
    queue.subscribe(() => {
      try {
        localStorage.setItem('aerotab.files.queue.v2', JSON.stringify(queue.serialize()));
      } catch {
        /* storage quota does not stop active transfers */
      }
    });
  }
  return service;
}
