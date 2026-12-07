<script lang="ts">
  // SSH — M6. Global SSH defaults applied to every SSH session unless a
  // profile overrides them. Persisted under settings key `ssh`.
  import { onMount, onDestroy } from 'svelte';
  import { RefreshCw, Server, Trash2 } from '@lucide/svelte';
  import type { RpcClient } from '../../../lib/rpc';
  import type { KnownHostEntry, StoredProfile, TunnelKind, TunnelMeta } from '../../../lib/types';
  import HostSelect from '../../HostSelect.svelte';
  import { profileChoices } from '../../HostChoiceList.svelte';
  import { i18n } from '../../../lib/i18n.svelte';
  import { settingsCoord } from '../../../lib/settingsStore.svelte';
  import { sftpSettings, type LocalDoubleClickAction, type RemoteDoubleClickAction } from '../../../lib/sftpSettings.svelte';
  import { appConfirm } from '../../../lib/confirm.svelte';
  import { getSessionInfo, type DesktopSessionInfo } from '../../../lib/sessionInfo';
  import { notifyResource, subscribeResource } from '../../../lib/resourceEvents';
  import { getWebCapabilities } from '../../../lib/webCapabilities';

  interface Props { rpc: RpcClient; onError: (msg: string) => void }
  let { rpc, onError }: Props = $props();

  type AgentKind = 'auto' | 'system' | 'pageant' | 'none';

  let warnOnClose = $state(true);
  let agent = $state<AgentKind>('auto');
  let x11Forwarding = $state(false);
  let x11Display = $state('');
  let knownHostsPath = $state('');
  let knownHostsDir = $state('');
  let winscpPath = $state('');
  let keepaliveInterval = $state(30);
  let keepaliveCountMax = $state(3);
  let reuseSession = $state(true);
  let jumpHost = $state('');
  let serverAliveInterval = $state(0);
  let preferredAuth = $state('publickey,password,keyboard-interactive');
  let reconnectOnDrop = $state(false);
  let reconnectDelay = $state(3);
  let hostStatsEnabled = $state(true);
  let hostStatsIntervalSec = $state(30);
  let sftpLocalDoubleClick = $state<LocalDoubleClickAction>('transfer');
  let sftpRemoteDoubleClick = $state<RemoteDoubleClickAction>('transfer');
  let sftpPreferredEditor = $state('auto');
  let sftpCustomEditor = $state('');
  let sftpExternalAutoSync = $state(true);
  let sftpRawBase = $state<Record<string, unknown>>({});
  let knownHosts = $state<KnownHostEntry[]>([]);
  let knownHostsBusy = $state(false);
  let knownHostsStatus = $state('');

  let sshProfiles = $state<StoredProfile[]>([]);
  let tunnelKind = $state<TunnelKind>('local');
  let tunnelProfileId = $state('');
  let tunnelBindHost = $state('127.0.0.1');
  let tunnelBindPort = $state(8080);
  let tunnelTargetHost = $state('127.0.0.1');
  let tunnelTargetPort = $state(80);
  let tunnels = $state<TunnelMeta[]>([]);
  let tunnelsBusy = $state(false);
  const tunnelsEnabled = getWebCapabilities().tunnels;
  let desktopSession = $state<DesktopSessionInfo | null>(null);

  async function refreshDesktopSession() {
    try {
      desktopSession = await getSessionInfo(rpc, x11Display.trim() || undefined);
    } catch {
      desktopSession = null;
    }
  }

  const showX11WaylandHint = $derived(
    !!desktopSession?.wayland
    && x11Forwarding
    && !desktopSession.x11ForwardAvailable,
  );

  function markDirty() { settingsCoord.markDirty('ssh'); }

  function tunnelKindLabel(kind: TunnelKind): string {
    if (kind === 'local') return i18n.t('ssh.tunnelKind.local');
    if (kind === 'remote') return i18n.t('ssh.tunnelKind.remote');
    return i18n.t('ssh.tunnelKind.dynamic');
  }

  async function loadSshProfiles() {
    try {
      const list = await rpc.call<StoredProfile[]>('profile.list');
      sshProfiles = list.filter((p) => p.kind === 'ssh');
      const first = sshProfiles[0];
      if (!tunnelProfileId && first) {
        tunnelProfileId = first.id;
      }
    } catch (e) {
      onError(`profiles: ${(e as Error).message}`);
    }
  }

  async function loadTunnels() {
    if (!tunnelsEnabled) {
      tunnels = [];
      return;
    }
    tunnelsBusy = true;
    try {
      tunnels = await rpc.call<TunnelMeta[]>('tunnel.list', {});
    } catch (e) {
      onError(`tunnel.list: ${(e as Error).message}`);
    } finally {
      tunnelsBusy = false;
    }
  }

  async function openTunnel() {
    const profile = sshProfiles.find((p) => p.id === tunnelProfileId);
    if (!profile || profile.kind !== 'ssh') {
      onError('tunnel: no SSH profile selected');
      return;
    }
    tunnelsBusy = true;
    try {
      await rpc.call<TunnelMeta>('tunnel.open', {
        profile: profile.ssh,
        kind: tunnelKind,
        bind_host: tunnelBindHost,
        bind_port: tunnelBindPort,
        target_host: tunnelTargetHost,
        target_port: tunnelTargetPort,
      });
      await loadTunnels();
    } catch (e) {
      onError(i18n.t('ssh.tunnelOpenFailed', { message: (e as Error).message }));
    } finally {
      tunnelsBusy = false;
    }
  }

  async function closeTunnel(id: string) {
    tunnelsBusy = true;
    try {
      await rpc.call('tunnel.close', { id });
      await loadTunnels();
    } catch (e) {
      onError(`tunnel.close: ${(e as Error).message}`);
    } finally {
      tunnelsBusy = false;
    }
  }

  let loaded = $state(false);
  let loading = $state(false);
  let loadError = $state('');
  async function load() {
    if (loading) return;
    loading = true; loaded = false; loadError = '';
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'ssh' });
      if (r.value && typeof r.value === 'object') {
        const v = r.value as Record<string, unknown>;
        if (typeof v.warnOnClose === 'boolean') warnOnClose = v.warnOnClose;
        if (v.agent === 'auto' || v.agent === 'system' || v.agent === 'pageant' || v.agent === 'none') agent = v.agent;
        if (typeof v.x11Forwarding === 'boolean') x11Forwarding = v.x11Forwarding;
        if (typeof v.x11Display === 'string') x11Display = v.x11Display;
        if (typeof v.knownHostsPath === 'string') knownHostsPath = v.knownHostsPath;
        if (typeof v.knownHostsDir === 'string') knownHostsDir = v.knownHostsDir;
        if (typeof v.winscpPath === 'string') winscpPath = v.winscpPath;
        if (typeof v.keepaliveInterval === 'number') keepaliveInterval = v.keepaliveInterval;
        if (typeof v.keepaliveCountMax === 'number') keepaliveCountMax = v.keepaliveCountMax;
        if (typeof v.reuseSession === 'boolean') reuseSession = v.reuseSession;
        if (typeof v.jumpHost === 'string') jumpHost = v.jumpHost;
        if (typeof v.serverAliveInterval === 'number') serverAliveInterval = v.serverAliveInterval;
        if (typeof v.preferredAuth === 'string') preferredAuth = v.preferredAuth;
        if (typeof v.reconnectOnDrop === 'boolean') reconnectOnDrop = v.reconnectOnDrop;
        if (typeof v.reconnectDelay === 'number') reconnectDelay = v.reconnectDelay;
        if (typeof v.hostStatsEnabled === 'boolean') hostStatsEnabled = v.hostStatsEnabled;
        if (typeof v.hostStatsIntervalSec === 'number') hostStatsIntervalSec = v.hostStatsIntervalSec;
      }
      await sftpSettings.ensureLoaded(rpc);
      const sftpRes = await rpc.call<{ value: unknown }>('settings.get', { key: 'sftp' });
      sftpRawBase = sftpRes?.value && typeof sftpRes.value === 'object' ? (sftpRes.value as Record<string, unknown>) : {};
      sftpLocalDoubleClick = sftpSettings.interaction.localDoubleClick;
      sftpRemoteDoubleClick = sftpSettings.interaction.remoteDoubleClick;
      sftpExternalAutoSync = sftpSettings.interaction.externalEditAutoSync;
      const pref = sftpSettings.interaction.preferredEditor;
      if (pref === 'auto' || sftpSettings.detectedEditors.some((ed) => ed.id === pref)) {
        sftpPreferredEditor = pref;
        sftpCustomEditor = '';
      } else {
        sftpPreferredEditor = 'custom';
        sftpCustomEditor = pref;
      }
      loaded = true;
    } catch (e) { loadError = (e as Error).message ?? String(e); onError(`ssh load: ${loadError}`); }
    finally { loading = false; }
  }

  async function save() {
    if (!loaded) throw new Error(loadError || i18n.t('common.loading'));
    await rpc.call('settings.set', {
      key: 'ssh',
      value: {
        warnOnClose, agent, x11Forwarding, x11Display, knownHostsPath, winscpPath,
        knownHostsDir,
        keepaliveInterval, keepaliveCountMax, reuseSession, jumpHost,
        serverAliveInterval, preferredAuth, reconnectOnDrop, reconnectDelay,
        hostStatsEnabled, hostStatsIntervalSec,
      },
    });
    const preferredEditor =
      sftpPreferredEditor === 'custom'
        ? (sftpCustomEditor.trim() || 'auto')
        : sftpPreferredEditor;
    await rpc.call('settings.set', {
      key: 'sftp',
      value: {
        ...sftpRawBase,
        localDoubleClick: sftpLocalDoubleClick,
        remoteDoubleClick: sftpRemoteDoubleClick,
        preferredEditor,
        externalEditAutoSync: sftpExternalAutoSync,
      },
    });
    await sftpSettings.reload(rpc);
  }

  async function loadKnownHosts() {
    knownHostsBusy = true;
    try {
      knownHosts = await rpc.call<KnownHostEntry[]>('ssh.knownHosts.list', {});
      knownHostsStatus = i18n.t('ssh.knownHostsCount', {
        count: knownHosts.length,
        suffix: knownHosts.length === 1 ? '' : 's',
      });
    } catch (e) {
      knownHostsStatus = '';
      onError(`known_hosts list: ${(e as Error).message}`);
    } finally {
      knownHostsBusy = false;
    }
  }

  async function configureKnownHostsDir() {
    if (!knownHostsDir.trim()) return;
    knownHostsBusy = true;
    try {
      await rpc.call('ssh.knownHosts.configure', { dir: knownHostsDir.trim() });
      notifyResource('knownHosts');
      knownHostsStatus = i18n.t('ssh.backendDirApplied');
      settingsCoord.markDirty('ssh');
      await loadKnownHosts();
    } catch (e) {
      onError(`known_hosts configure: ${(e as Error).message}`);
    } finally {
      knownHostsBusy = false;
    }
  }

  async function removeKnownHost(host: string) {
    if (!(await appConfirm(i18n.t('ssh.removeKnownHostConfirm', { host }), { danger: true, confirmLabel: i18n.t('common.delete') }))) return;
    knownHostsBusy = true;
    try {
      const r = await rpc.call<{ removed: boolean }>('ssh.knownHosts.remove', { host });
      notifyResource('knownHosts');
      knownHostsStatus = r.removed
        ? i18n.t('ssh.removedKnownHost', { host })
        : i18n.t('ssh.knownHostNotPresent', { host });
      await loadKnownHosts();
    } catch (e) {
      onError(`known_hosts remove: ${(e as Error).message}`);
    } finally {
      knownHostsBusy = false;
    }
  }

  onMount(() => {
    settingsCoord.registerSaver('ssh', save);
    void (async () => {
      await load();
      await refreshDesktopSession();
      await loadKnownHosts();
      await loadSshProfiles();
      await loadTunnels();
    })();
    return subscribeResource('knownHosts', () => { void loadKnownHosts(); });
  });
  onDestroy(() => settingsCoord.unregisterSaver('ssh'));
</script>

<div class="settings-section">
  <h2 class="flex items-center gap-2"><Server size={16} /> SSH</h2>
  {#if loadError}<div role="alert"><p>{loadError}</p><button type="button" class="btn-secondary" disabled={loading} onclick={load}>{i18n.t('common.refresh')}</button></div>
  {:else if loading}<p role="status">{i18n.t('common.loading')}</p>{/if}
  <fieldset disabled={!loaded || settingsCoord.saving} class="settings-fields">

  <div class="section-h">{i18n.t('ssh.connection')}</div>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.agent')}</span>
    <select bind:value={agent} onchange={markDirty}>
      <option value="auto">{i18n.t('ssh.agent.auto')}</option>
      <option value="system">{i18n.t('ssh.agent.system')}</option>
      <option value="pageant">{i18n.t('ssh.agent.pageant')}</option>
      <option value="none">{i18n.t('ssh.agent.none')}</option>
    </select>
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.preferredAuth')}</span>
    <input type="text" bind:value={preferredAuth} oninput={markDirty}
           placeholder="publickey,password,keyboard-interactive" />
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.jumpHost')}</span>
    <input type="text" bind:value={jumpHost} oninput={markDirty} placeholder="user@bastion:22" />
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.reuseSession')}</span>
    <input type="checkbox" bind:checked={reuseSession} onchange={markDirty} />
  </label>

  <div class="section-h">{i18n.t('ssh.keepAlive')}</div>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.clientInterval')}</span>
    <input type="number" min="0" max="3600" bind:value={keepaliveInterval} oninput={markDirty} />
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.maxMissed')}</span>
    <input type="number" min="0" max="20" bind:value={keepaliveCountMax} oninput={markDirty} />
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.serverAliveInterval')}</span>
    <input type="number" min="0" max="3600" bind:value={serverAliveInterval} oninput={markDirty} />
  </label>

  <div class="section-h">{i18n.t('ssh.x11Forwarding')}</div>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.enableX11')}</span>
    <input type="checkbox" bind:checked={x11Forwarding} onchange={markDirty} />
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.x11Display')}</span>
    <input type="text" bind:value={x11Display} oninput={() => { markDirty(); void refreshDesktopSession(); }} placeholder=":0.0" disabled={!x11Forwarding} />
  </label>
  {#if showX11WaylandHint}
    <p class="hint warn">{i18n.t('ssh.x11WaylandHint')}</p>
  {/if}

  <div class="section-h">{i18n.t('ssh.files')}</div>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.knownHostsPath')}</span>
    <input type="text" bind:value={knownHostsPath} oninput={markDirty} placeholder="~/.ssh/known_hosts" />
  </label>
  <div class="row">
    <span class="row-label">{i18n.t('ssh.backendKnownHostsDir')}</span>
    <div class="inline-row">
      <input type="text" bind:value={knownHostsDir} oninput={markDirty} placeholder={i18n.t('ssh.defaultAppDataDir')} />
      <button type="button" class="btn-secondary" onclick={configureKnownHostsDir}
              disabled={knownHostsBusy || !knownHostsDir.trim()}>
        {i18n.t('ssh.apply')}
      </button>
    </div>
  </div>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.winscpPath')}</span>
    <input type="text" bind:value={winscpPath} oninput={markDirty} placeholder="C:\Program Files (x86)\WinSCP\WinSCP.exe" />
  </label>

  <div class="section-h">{i18n.t('ssh.knownHosts')}</div>
  <div class="known-hosts-toolbar">
    <button type="button" class="btn-secondary" onclick={loadKnownHosts} disabled={knownHostsBusy}>
      <RefreshCw size={12} /> {i18n.t('common.refresh')}
    </button>
    {#if knownHostsStatus}<span>{knownHostsStatus}</span>{/if}
  </div>
  <div class="known-hosts-list">
    {#if knownHosts.length === 0}
      <div class="known-host-empty">{i18n.t('ssh.noKnownHosts')}</div>
    {:else}
      {#each knownHosts as item (`${item.host}:${item.key_type}`)}
        <div class="known-host-row">
          <div class="min-w-0 flex-1">
            <div class="truncate text-[var(--color-fg)]">{item.host}</div>
            <div class="truncate text-[10.5px] text-[var(--color-fg-muted)] font-mono">
              {item.key_type} · {item.key_b64.slice(0, 36)}{item.key_b64.length > 36 ? '…' : ''}
            </div>
          </div>
          <button type="button" class="btn-danger" onclick={() => removeKnownHost(item.host)}
                  disabled={knownHostsBusy} title={i18n.t('ssh.removeHostKey')} aria-label={i18n.t('ssh.removeHostKey')}>
            <Trash2 size={12} />
          </button>
        </div>
      {/each}
    {/if}
  </div>

  <div class="section-h">{i18n.t('ssh.reconnect')}</div>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.autoReconnect')}</span>
    <input type="checkbox" bind:checked={reconnectOnDrop} onchange={markDirty} />
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.reconnectDelay')}</span>
    <input type="number" min="0" max="300" bind:value={reconnectDelay} oninput={markDirty} disabled={!reconnectOnDrop} />
  </label>

  <div class="section-h">{i18n.t('ssh.ui')}</div>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.showHostStats')}</span>
    <input type="checkbox" bind:checked={hostStatsEnabled} onchange={markDirty} />
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.hostStatsInterval')}</span>
    <input type="number" min="10" max="3600" bind:value={hostStatsIntervalSec} oninput={markDirty} disabled={!hostStatsEnabled} />
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('ssh.warnClose')}</span>
    <input type="checkbox" bind:checked={warnOnClose} onchange={markDirty} />
  </label>

  <div class="section-h">{i18n.t('sftp.sftpSettingsTitle')}</div>
  <label class="row">
    <span class="row-label">{i18n.t('sftp.localDoubleClickLabel')}</span>
    <select bind:value={sftpLocalDoubleClick} onchange={markDirty}>
      <option value="transfer">{i18n.t('sftp.doubleClickTransfer')}</option>
      <option value="openDefault">{i18n.t('sftp.doubleClickOpenDefault')}</option>
      <option value="openEditor">{i18n.t('sftp.doubleClickOpenEditor')}</option>
      <option value="none">{i18n.t('sftp.doubleClickNone')}</option>
    </select>
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('sftp.remoteDoubleClickLabel')}</span>
    <select bind:value={sftpRemoteDoubleClick} onchange={markDirty}>
      <option value="transfer">{i18n.t('sftp.doubleClickTransfer')}</option>
      <option value="openDefault">{i18n.t('sftp.doubleClickOpenDefault')}</option>
      <option value="openEditor">{i18n.t('sftp.doubleClickOpenEditor')}</option>
      <option value="builtinEdit">{i18n.t('sftp.doubleClickBuiltinEdit')}</option>
      <option value="none">{i18n.t('sftp.doubleClickNone')}</option>
    </select>
  </label>
  <label class="row">
    <span class="row-label">{i18n.t('sftp.preferredEditorLabel')}</span>
    <select bind:value={sftpPreferredEditor} onchange={markDirty}>
      <option value="auto">{i18n.t('sftp.editorAuto')}</option>
      {#each sftpSettings.detectedEditors as ed (ed.id)}
        <option value={ed.id}>{ed.name}</option>
      {/each}
      <option value="custom">{i18n.t('sftp.editorCustom')}</option>
    </select>
  </label>
  {#if sftpPreferredEditor === 'custom'}
    <label class="row">
      <span class="row-label">{i18n.t('sftp.editorCustom')}</span>
      <input
        type="text"
        bind:value={sftpCustomEditor}
        oninput={markDirty}
        placeholder={i18n.t('sftp.customEditorPlaceholder')}
      />
    </label>
  {/if}
  <label class="row">
    <span class="row-label">{i18n.t('sftp.externalEditAutoSyncLabel')}</span>
    <input type="checkbox" bind:checked={sftpExternalAutoSync} onchange={markDirty} />
  </label>

  <div class="section-h">{i18n.t('ssh.tunnels')}</div>
  {#if !tunnelsEnabled}
    <p class="hint">
      {i18n.t('web.ssh.tunnelsDisabled')}
    </p>
  {:else}
  <label class="row">
    <span class="row-label">{i18n.t('ssh.tunnelKind')}</span>
    <select bind:value={tunnelKind}>
      <option value="local">{i18n.t('ssh.tunnelKind.local')}</option>
      <option value="remote">{i18n.t('ssh.tunnelKind.remote')}</option>
      <option value="dynamic">{i18n.t('ssh.tunnelKind.dynamic')}</option>
    </select>
  </label>
  <div class="row">
    <span class="row-label">{i18n.t('ssh.tunnelProfile')}</span>
    <HostSelect choices={profileChoices(sshProfiles)} value={tunnelProfileId} label={i18n.t('ssh.tunnelProfile')} disabled={sshProfiles.length === 0} onChange={id => { tunnelProfileId = id; }} />
  </div>
  <label class="row">
    <span class="row-label">
      {tunnelKind === 'remote' ? i18n.t('ssh.tunnelRemoteBind') : i18n.t('ssh.tunnelBind')}
    </span>
    <div class="inline-row">
      <input type="text" bind:value={tunnelBindHost} placeholder="127.0.0.1" />
      <input type="number" min="1" max="65535" bind:value={tunnelBindPort} class="port-input" />
    </div>
  </label>
  {#if tunnelKind === 'dynamic'}
    <p class="tunnel-hint">{i18n.t('ssh.tunnelDynamicHint')}</p>
  {:else}
    <label class="row">
      <span class="row-label">
        {tunnelKind === 'remote' ? i18n.t('ssh.tunnelLocalTarget') : i18n.t('ssh.tunnelTarget')}
      </span>
      <div class="inline-row">
        <input type="text" bind:value={tunnelTargetHost} placeholder="127.0.0.1" />
        <input type="number" min="1" max="65535" bind:value={tunnelTargetPort} class="port-input" />
      </div>
    </label>
  {/if}
  <div class="tunnel-toolbar">
    <button type="button" class="btn-secondary" onclick={openTunnel}
            disabled={tunnelsBusy || sshProfiles.length === 0}>
      {i18n.t('ssh.tunnelOpen')}
    </button>
    <button type="button" class="btn-secondary" onclick={loadTunnels} disabled={tunnelsBusy}>
      {i18n.t('ssh.tunnelRefresh')}
    </button>
  </div>
  <div class="known-hosts-list">
    {#if tunnels.length === 0}
      <div class="known-host-empty">{i18n.t('ssh.tunnelNone')}</div>
    {:else}
      {#each tunnels as t (t.id)}
        <div class="known-host-row">
          <div class="min-w-0 flex-1 text-[12px]">
            {i18n.t('ssh.tunnelRow', {
              kind: tunnelKindLabel(t.kind),
              bind: `${t.bind_host}:${t.bind_port}`,
              target: t.kind === 'dynamic' ? 'SOCKS5' : `${t.target_host}:${t.target_port}`,
              user: t.ssh_user,
              host: t.ssh_host,
            })}
          </div>
          <button type="button" class="btn-danger" onclick={() => closeTunnel(t.id)}
                  disabled={tunnelsBusy} title={i18n.t('ssh.tunnelClose')}>
            {i18n.t('ssh.tunnelClose')}
          </button>
        </div>
      {/each}
    {/if}
  </div>
  {/if}
  </fieldset>
</div>

<style>
  .settings-fields { border: 0; padding: 0; min-width: 0; }
  .section-h {
    margin-top: 16px;
    margin-bottom: 6px;
    font-size: 11.5px;
    text-transform: uppercase;
    color: var(--color-fg-muted);
    letter-spacing: 0.04em;
  }
  .row {
    display: grid;
    grid-template-columns: 220px 1fr;
    align-items: center;
    gap: 10px;
    padding: 4px 0;
  }
  .row-label { font-size: 12.5px; }
  .row input[type='text'],
  .row input[type='number'],
  .row select {
    padding: 4px 8px;
    background: var(--color-bg-soft);
    color: var(--color-fg);
    border: 1px solid var(--color-border);
    border-radius: 4px;
    font-size: 12.5px;
    width: 100%;
    max-width: 380px;
  }
  .row input:focus,
  .row select:focus { outline: none; border-color: var(--color-accent); }
  .row input:disabled { opacity: 0.5; }
  .hint {
    font-size: 12px;
    color: var(--color-fg-muted);
    margin: 0 0 8px;
    max-width: 620px;
    line-height: 1.45;
  }
  .hint.warn { color: var(--color-warning, #c9a227); }
  .inline-row {
    display: flex;
    gap: 8px;
    align-items: center;
    max-width: 520px;
  }
  .btn-secondary,
  .btn-danger {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 9px;
    border-radius: 4px;
    border: 1px solid var(--color-border);
    background: var(--color-bg-soft);
    color: var(--color-fg);
    font-size: 12px;
  }
  .btn-danger { color: var(--color-danger); }
  .btn-secondary:disabled,
  .btn-danger:disabled { opacity: 0.45; cursor: not-allowed; }
  .known-hosts-toolbar {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--color-fg-muted);
    font-size: 11.5px;
    margin-bottom: 6px;
  }
  .known-hosts-list {
    border: 1px solid var(--color-border-soft);
    border-radius: 4px;
    overflow: hidden;
  }
  .known-host-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border-top: 1px solid var(--color-border-soft);
    background: var(--color-panel-2);
  }
  .known-host-row:first-child { border-top: 0; }
  .known-host-empty {
    padding: 8px;
    color: var(--color-fg-muted);
    font-style: italic;
  }
  .port-input { max-width: 88px !important; }
  .tunnel-hint {
    margin: 0 0 8px;
    font-size: 11.5px;
    color: var(--color-fg-muted);
  }
  .tunnel-toolbar {
    display: flex;
    gap: 8px;
    margin: 8px 0;
  }
</style>
