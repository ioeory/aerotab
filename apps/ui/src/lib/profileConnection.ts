import type { RpcClient } from './rpc';
import type { tabs as tabStore, SplitDir, SplitSide } from './tabs.svelte';
import type { SessionMeta, StoredProfile } from './types';

export interface ProfileSplitTarget { tabId: string; paneId: string; direction: SplitDir; side?: SplitSide }
export interface ProfileConnectionDeps {
  rpc: RpcClient;
  tabs: typeof tabStore;
  uuid: () => string;
  onStart: () => void;
  onError: (message: string) => void;
  onConnected: (session: SessionMeta) => void;
  isDesktop?: boolean;
  remoteDefaultMode?: 'builtin' | 'external';
  onRemoteOpened?: (sessionId: string) => void;
}

interface RemoteOpenRpcResult {
  id: string;
  profile_id?: string;
  kind: string;
  host: string;
  port: number;
  ws_port?: number;
  ws_token?: string;
}

async function completeProfileConnection(
  pane: SessionMeta,
  deps: ProfileConnectionDeps,
  remoteOpts?: { overrideIgnoreCert?: boolean; password?: string },
): Promise<boolean> {
  const { tabs, rpc } = deps;
  const isRemote = pane.kind === 'Rdp' || pane.kind === 'Vnc';
  try {
    if (isRemote) {
      const res = await rpc.call<RemoteOpenRpcResult>('remoteDesktop.openProfile', {
        profile_id: pane.profileId,
        ...(remoteOpts?.overrideIgnoreCert !== undefined ? { override_ignore_cert: remoteOpts.overrideIgnoreCert } : {}),
        ...(remoteOpts?.password ? { password: remoteOpts.password } : {}),
      });
      const owner = tabs.tabOf(pane.id);
      if (!owner) {
        await rpc.call('remoteDesktop.close', { id: res.id });
        return false;
      }
      deps.onRemoteOpened?.(res.id);
      const kind = res.kind.toLowerCase() === 'vnc' ? 'Vnc' : 'Rdp';
      const session: SessionMeta = {
        id: res.id,
        kind,
        title: pane.title,
        profileId: pane.profileId,
        remote: {
          kind: kind === 'Vnc' ? 'vnc' : 'rdp',
          profileId: pane.profileId!,
          host: res.host,
          port: res.port,
          wsPort: res.ws_port,
          wsToken: res.ws_token,
          scaleMode: pane.remote?.scaleMode ?? 'dynamic',
          rdpAudio: kind === 'Rdp' ? (pane.remote?.rdpAudio ?? true) : false,
          ignoreCert: remoteOpts?.overrideIgnoreCert ?? pane.remote?.ignoreCert ?? false,
          preferExternal: pane.remote?.preferExternal,
        },
      };
      tabs.replacePaneSession(owner.id, pane.id, session);
      deps.onConnected(session);
      return true;
    }

    // Resolve saved inheritance and Vault credentials in the backend, never from a UI snapshot.
    const meta = await rpc.call<SessionMeta>('session.openSshProfile', { profile_id: pane.profileId });
    const owner = tabs.tabOf(pane.id);
    if (!owner) {
      await rpc.call('session.close', { id: meta.id });
      return false;
    }
    const session: SessionMeta = { id: meta.id, kind: meta.kind, title: meta.title, profileId: pane.profileId };
    tabs.replacePaneSession(owner.id, pane.id, session);
    deps.onConnected(session);
    return true;
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    const owner = tabs.tabOf(pane.id);
    if (owner) tabs.replacePaneSession(owner.id, pane.id, { ...pane, connection: { status: 'failed', error: message } });
    deps.onError(message);
    return false;
  }
}

export async function openProfileConnection(profile: StoredProfile, target: ProfileSplitTarget | undefined, deps: ProfileConnectionDeps): Promise<boolean> {
  if (profile.kind === 'rdp' || profile.kind === 'vnc') {
    const spec = profile.kind === 'rdp' ? profile.rdp : profile.vnc;
    const desktop = deps.isDesktop ?? (typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window);
    const useExternal = desktop && !target && (!!spec.prefer_external || deps.remoteDefaultMode === 'external');
    if (useExternal) {
      try { await deps.rpc.call('remote.openProfile', { profile_id: profile.id }); return true; }
      catch (error) { deps.onError(error instanceof Error ? error.message : String(error)); return false; }
    }
    const kind = profile.kind === 'rdp' ? 'Rdp' : 'Vnc';
    const pane: SessionMeta = {
      id: `pending-profile:${deps.uuid()}`,
      kind,
      title: profile.name,
      profileId: profile.id,
      remote: {
        kind: profile.kind,
        profileId: profile.id,
        host: spec.host,
        port: spec.port,
        scaleMode: spec.scale_mode ?? 'dynamic',
        rdpAudio: profile.kind === 'rdp' ? (spec.rdp_audio ?? true) : false,
        ignoreCert: !!spec.ignore_cert,
        preferExternal: !!spec.prefer_external,
      },
      connection: { status: 'connecting' },
    };
    if (target) {
      if (!deps.tabs.addPane(target.tabId, pane, target.direction, target.side ?? 'after', target.paneId)) return false;
    } else deps.tabs.add(pane);
    deps.onStart();
    return completeProfileConnection(pane, deps);
  }
  const pane: SessionMeta = { id: `pending-profile:${deps.uuid()}`, kind: 'PendingSsh', title: profile.name, profileId: profile.id, connection: { status: 'connecting' } };
  if (target) {
    if (!deps.tabs.addPane(target.tabId, pane, target.direction, target.side ?? 'after', target.paneId)) return false;
  } else deps.tabs.add(pane);
  deps.onStart();
  return completeProfileConnection(pane, deps);
}

export async function retryProfileConnection(pane: SessionMeta, deps: ProfileConnectionDeps): Promise<boolean> {
  const owner = deps.tabs.tabOf(pane.id);
  const current = owner?.panes.find(candidate => candidate.id === pane.id);
  if (!owner || !current?.profileId || current.connection?.status !== 'failed') return false;
  const connecting: SessionMeta = { ...current, connection: { status: 'connecting' } };
  deps.tabs.replacePaneSession(owner.id, pane.id, connecting);
  deps.onStart();
  return completeProfileConnection(connecting, deps);
}

export async function reconnectRemotePane(
  pane: SessionMeta,
  opts: { overrideIgnoreCert?: boolean; password?: string } | undefined,
  deps: ProfileConnectionDeps,
): Promise<boolean> {
  const owner = deps.tabs.tabOf(pane.id);
  const current = owner?.panes.find(candidate => candidate.id === pane.id);
  if (!owner || !current?.profileId || (current.kind !== 'Rdp' && current.kind !== 'Vnc')) return false;
  if (!current.connection && !current.id.startsWith('pending-profile:')) {
    await deps.rpc.call('remoteDesktop.close', { id: current.id }).catch(() => {});
  }
  const connecting: SessionMeta = {
    ...current,
    remote: current.remote ? { ...current.remote, ignoreCert: opts?.overrideIgnoreCert ?? current.remote.ignoreCert } : current.remote,
    connection: { status: 'connecting' },
  };
  deps.tabs.replacePaneSession(owner.id, pane.id, connecting);
  return completeProfileConnection(connecting, deps, opts);
}
