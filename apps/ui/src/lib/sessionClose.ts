import type { RpcClient } from './rpc';
import { withRpcTimeout } from './rpcTimeout';

/** Per-session close RPC timeout (tab chrome must not block on slow SSH teardown). */
const SESSION_CLOSE_TIMEOUT_MS = 5_000;
/** Avoid flooding the core with dozens of simultaneous teardowns (local PTY + SSH). */
const MAX_CONCURRENT_CLOSES = 2;

const closeQueue: string[] = [];
const queuedIds = new Set<string>();
const remoteSessionIds = new Set<string>();
let closeInFlight = 0;

/** Mark a session id as a built-in RDP/VNC remote helper so closes route to `remoteDesktop.close`. */
export function markRemoteSession(id: string): void {
  if (id) remoteSessionIds.add(id);
}

function drainCloseQueue(rpc: RpcClient): void {
  while (closeInFlight < MAX_CONCURRENT_CLOSES && closeQueue.length > 0) {
    const id = closeQueue.shift()!;
    queuedIds.delete(id);
    const isRemote = remoteSessionIds.delete(id);
    const method = isRemote ? 'remoteDesktop.close' : 'session.close';
    closeInFlight += 1;
    void withRpcTimeout(
      rpc.call(method, { id }),
      SESSION_CLOSE_TIMEOUT_MS,
      `${method} ${id.slice(0, 8)}`,
    )
      .catch((err) => {
        console.warn(method, err);
      })
      .finally(() => {
        closeInFlight -= 1;
        drainCloseQueue(rpc);
      });
  }
}

/** Close sessions in the background without blocking the UI (bounded concurrency). */
export function closeSessionsInBackground(rpc: RpcClient, sessionIds: string[]): void {
  const unique = [...new Set(sessionIds.filter((id) => id.length > 0 && !id.startsWith('pending-profile:')))];
  if (unique.length === 0) return;
  for (const id of unique) {
    if (queuedIds.has(id)) continue;
    queuedIds.add(id);
    closeQueue.push(id);
  }
  drainCloseQueue(rpc);
}
