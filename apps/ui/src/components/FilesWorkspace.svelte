<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import {
    Download,
    Monitor,
    PanelLeftClose,
    PanelLeftOpen,
    Search,
  } from '@lucide/svelte';
  import type { RpcClient } from '../lib/rpc';
  import { tauriInvoke } from '../lib/rpc';
  import type { StoredProfile } from '../lib/types';
  import { FileWorkspace, type FileLayout, type FileSide } from '../lib/fileWorkspace';
  import { getFileTransferService } from '../lib/fileTransferService';
  import type { TransferRequest, TransferTask } from '../lib/transferQueue';
  import { fileMessage } from '../lib/fileMessages';
  import { formatByteProgress, formatBytes } from '../lib/formatBytes';
  import { formatTransferTimestamp } from '../lib/sftpFormatting';
  import { sftpSessionRegistry } from '../lib/sftpSessionRegistry.svelte';
  import { sftpSettings } from '../lib/sftpSettings.svelte';
  import { listenTauriEvent } from '../lib/tauriBridge';
  import { transferTabBridge } from '../lib/transferTabBridge.svelte';
  import { i18n } from '../lib/i18n.svelte';
  import { joinLocalPath, normalizeRemoteDragItems, parseRemoteDrag, readSftpDragData, SFTP_DRAG_LOCAL, SFTP_DRAG_REMOTE } from '../lib/sftpLocal';
  import { getTauriInvoke } from '../lib/tauriBridge';
  import { profileEndpointLabel } from '../lib/profileMeta';
  import Splitter from './Splitter.svelte';
  import ProfileIcon from './ProfileIcon.svelte';
  import FileWorkspaceSide, { type SftpTerminalRequest } from './FileWorkspaceSide.svelte';
  import SftpTransferQueue from './SftpTransferQueue.svelte';

  interface Props {
    rpc: RpcClient;
    profiles: StoredProfile[];
    onOpenInTerminal?: (req: SftpTerminalRequest) => void;
    onError: (message: string) => void;
  }

  let { rpc, profiles, onOpenInTerminal, onError }: Props = $props();

  const service = getFileTransferService(untrack(() => rpc));
  $effect(() => { transferTabBridge.configure(rpc); });

  let sideRatio = $state(50);
  let queueHeight = $state(168);
  let sidesWidth = $state(1000);
  let workspaceWidth = $state(1280);
  let hostSidebarWidth = $state(236);
  let hostSidebarOverride = $state<boolean | null>(null);
  let hostGroupFilter = $state('__all__');
  let hostSearch = $state('');
  let activeSide = $state<FileSide>('right');
  let dropZoneHover = $state(false);
  let defaultDownloadDir = $state<string | null>(null);

  let layout = $state<FileLayout>({ version: 1, left: [], right: [], activeLeft: '', activeRight: '' });
  let tasks = $state<TransferTask[]>([]);
  let selectedTransferIds = $state<Set<string>>(new Set());
  let refreshToken = $state(0);
  let ready = $state(false);
  let history = $state(false);
  const storageKey = 'aerotab.files.layout.v1';

  const hostSidebarExpanded = $derived(hostSidebarOverride ?? (workspaceWidth >= 1180));

  const sshProfiles = $derived(profiles.filter((p) => p.kind === 'ssh'));
  const groupNames = $derived.by(() => {
    const set = new Set<string>();
    for (const p of sshProfiles) {
      if (p.group?.trim()) set.add(p.group.trim());
    }
    return [...set].sort((a, b) => a.localeCompare(b));
  });
  const filteredHosts = $derived.by(() => {
    const q = hostSearch.trim().toLowerCase();
    return sshProfiles.filter((p) => {
      if (hostGroupFilter !== '__all__' && (p.group?.trim() || '') !== hostGroupFilter) return false;
      if (!q) return true;
      const hay = `${p.name} ${p.group ?? ''} ${p.ssh.user} ${p.ssh.host}`.toLowerCase();
      return hay.includes(q);
    });
  });

  const activeLeftEndpoint = $derived(layout.left.find((t) => t.id === layout.activeLeft)?.endpointId ?? '');
  const activeRightEndpoint = $derived(layout.right.find((t) => t.id === layout.activeRight)?.endpointId ?? '');

  function persist() {
    if (!ready) return;
    try {
      localStorage.setItem(storageKey, JSON.stringify(new FileWorkspace(layout).serialize()));
    } catch {
      /* Browsing remains available when storage is full. */
    }
  }

  function change(side: FileSide, action: 'add' | 'activate' | 'close', id = '', endpointId = '__local__', path = '') {
    const model = new FileWorkspace(layout);
    if (action === 'add') model.add(side, endpointId, path);
    else if (action === 'activate') model.activate(side, id);
    else model.close(side, id);
    layout = model.serialize();
    persist();
  }

  function openFromHostSidebar(endpointId: string, ev?: MouseEvent) {
    const targetSide: FileSide = activeSide;
    const model = new FileWorkspace(layout);
    const list = model[targetSide];
    if (ev?.shiftKey || list.length === 0) {
      model.add(targetSide, endpointId, '');
    } else {
      const active = model.active(targetSide);
      if (active) {
        if (active.endpointId !== endpointId) {
          active.endpointId = endpointId;
          active.path = '';
        }
        model.activate(targetSide, active.id);
      } else {
        model.add(targetSide, endpointId, '');
      }
    }
    layout = model.serialize();
    persist();
  }

  async function handleSidebarDrop(ev: DragEvent) {
    ev.preventDefault();
    dropZoneHover = false;
    const raw = readSftpDragData(ev.dataTransfer, SFTP_DRAG_REMOTE);
    if (!raw) return;
    const remote = parseRemoteDrag(raw);
    if (!remote?.sourceSessionId) return;

    const invoke = getTauriInvoke();
    if (!invoke) {
      if (remote.kind === 'File') {
        const url = `/api/sftp/${encodeURIComponent(remote.sourceSessionId)}/download?path=${encodeURIComponent(remote.path)}`;
        const a = document.createElement('a');
        a.href = url;
        a.download = remote.name;
        document.body.appendChild(a);
        a.click();
        a.remove();
      } else {
        onError(i18n.t('sftp.localCopyNeedsNative'));
      }
      return;
    }

    let destBase = defaultDownloadDir;
    if (!destBase) {
      const picked = await tauriInvoke<string | null>('pick_directory');
      if (!picked) return;
      destBase = picked;
      defaultDownloadDir = picked;
    }
    try {
      for (const item of normalizeRemoteDragItems(remote)) {
        service.queue.enqueue({
          name: item.name,
          source: {
            kind: 'remote',
            sessionId: remote.sourceSessionId,
            profileId: remote.sourceProfileId,
            path: item.path,
            label: remote.sourceLabel,
          },
          destination: {
            kind: 'local',
            path: joinLocalPath(destBase, item.name),
          },
          entryKind: item.kind,
          size: item.size,
        });
      }
    } catch (e) {
      onError(String(e));
    }
  }

  export function openEndpoint(side: FileSide, profileId: string, path = '.') {
    change(side, 'add', '', profileId, path);
  }

  export function enqueue(request: TransferRequest) {
    return service.queue.enqueue(request);
  }

  onMount(() => {
    void sftpSettings.ensureLoaded(rpc);
    try {
      const stored = JSON.parse(localStorage.getItem(storageKey) ?? 'null');
      if (stored) layout = new FileWorkspace(stored).serialize();
    } catch {
      /* invalid layout is reset without restoring connections */
    }
    const model = new FileWorkspace(layout);
    if (!model.left.length) model.add('left');
    if (!model.right.length) model.add('right', profiles.find((p) => p.kind === 'ssh')?.id ?? '__local__');
    layout = model.serialize();
    ready = true;

    void rpc.call<{ value: unknown }>('settings.get', { key: 'sftp' })
      .then((r) => {
        if (r.value && typeof r.value === 'object') {
          const d = (r.value as Record<string, unknown>).defaultDownloadDir;
          if (typeof d === 'string' && d.trim()) defaultDownloadDir = d.trim();
        }
      })
      .catch(() => { /* optional */ });

    const prevStatuses = new Map<string, TransferTask['status']>();
    let seeded = false;
    const unsubscribe = service.queue.subscribe(() => {
      const next = service.queue.tasks.map((t) => ({ ...t }));
      if (seeded) {
        let shouldRefresh = false;
        for (const t of next) {
          const prev = prevStatuses.get(t.id);
          if (prev !== t.status) {
            if (t.status === 'error') {
              onError(`${t.name}: ${t.message ?? fileMessage('interrupted')}`);
            } else if (t.status === 'done') {
              shouldRefresh = true;
            }
          }
        }
        if (shouldRefresh) refreshToken += 1;
      }
      prevStatuses.clear();
      for (const t of next) prevStatuses.set(t.id, t.status);
      seeded = true;
      tasks = next;
      const liveIds = new Set(tasks.map((t) => t.id));
      const pruned = new Set([...selectedTransferIds].filter((id) => liveIds.has(id)));
      if (pruned.size !== selectedTransferIds.size) selectedTransferIds = pruned;
    });
    const unlistenEditSync = listenTauriEvent<{
      session_id: string;
      remote_path: string;
      file_name: string;
      ok: boolean;
      message?: string;
    }>('transfer:sftp-edit-synced', (ev) => {
      if (!ev) return;
      if (ev.ok) {
        refreshToken += 1;
      } else {
        onError(i18n.t('sftp.externalEditSyncFailed', { name: ev.file_name, message: ev.message ?? '' }));
      }
    });

    return () => {
      unsubscribe();
      void unlistenEditSync.then((fn) => fn?.());
    };
  });

  function isActiveStatus(status: TransferTask['status']): boolean {
    return ['queued', 'running', 'pausing', 'paused', 'canceling'].includes(status);
  }

  function formatTaskSummary(t: TransferTask): string {
    if (t.status === 'canceling') return fileMessage('canceling');
    if (t.status === 'pausing') return i18n.t('transfer.pausing');
    if (t.status === 'paused') return `${i18n.t('sftp.paused')} · ${formatByteProgress(t.transferred, t.size)}`;
    if (t.status === 'interrupted') return fileMessage('interrupted');
    if (t.status === 'running' && t.speedBps && t.speedBps > 0) {
      return `${formatByteProgress(t.transferred, t.size)} · ${formatBytes(t.speedBps)}/s`;
    }
    if (t.status === 'done' && t.avgSpeedBps && t.avgSpeedBps > 0 && t.durationMs) {
      const secs = (t.durationMs / 1000).toFixed(t.durationMs < 10_000 ? 1 : 0);
      return `${formatByteProgress(t.transferred, t.size)} · ${formatBytes(t.avgSpeedBps)}/s · ${secs}s`;
    }
    return t.message ?? formatByteProgress(t.transferred, t.size);
  }

  function formatTaskTime(t: TransferTask): string | undefined {
    const ts = isActiveStatus(t.status) ? (t.startedAt ?? t.createdAt) : (t.finishedAt ?? t.startedAt ?? t.createdAt);
    const label = formatTransferTimestamp(ts);
    return label || undefined;
  }

  function resolveRemoteEndpointTarget(tabId: string) {
    const sess = sftpSessionRegistry.find(tabId);
    if (!sess) return null;
    return {
      sessionId: sess.sessionId,
      profileId: sess.profileId,
      cwd: sess.cwd,
      label: sess.label,
    };
  }

  const leftActiveTab = $derived(layout.left.find((t) => t.id === layout.activeLeft) ?? layout.left[0] ?? null);
  const rightActiveTab = $derived(layout.right.find((t) => t.id === layout.activeRight) ?? layout.right[0] ?? null);
  const rightRemoteForLeft = $derived(
    rightActiveTab && rightActiveTab.endpointId !== '__local__'
      ? resolveRemoteEndpointTarget(rightActiveTab.id)
      : null,
  );
  const leftRemoteForRight = $derived(
    leftActiveTab && leftActiveTab.endpointId !== '__local__'
      ? resolveRemoteEndpointTarget(leftActiveTab.id)
      : null,
  );
  const rightLocalPathForLeft = $derived(
    rightActiveTab?.endpointId === '__local__' && rightActiveTab.path && rightActiveTab.path !== '__drives__'
      ? rightActiveTab.path
      : null,
  );
  const leftLocalPathForRight = $derived(
    leftActiveTab?.endpointId === '__local__' && leftActiveTab.path && leftActiveTab.path !== '__drives__'
      ? leftActiveTab.path
      : null,
  );

  const visible = $derived.by(() => {
    const filtered = tasks.filter((t) => (history ? !isActiveStatus(t.status) : isActiveStatus(t.status)));
    return history ? [...filtered].reverse() : filtered;
  });
  const failedHistoryCount = $derived(
    tasks.filter((t) => t.status === 'error' || t.status === 'interrupted').length,
  );
  const visibleSelectedIds = $derived(
    new Set([...selectedTransferIds].filter((id) => visible.some((t) => t.id === id))),
  );

  function toggleTransferSelection(id: string) {
    const next = new Set(selectedTransferIds);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    selectedTransferIds = next;
  }

  function selectAllTransfers() {
    selectedTransferIds = new Set(visible.map((t) => t.id));
  }

  function invertTransferSelection() {
    const next = new Set<string>();
    for (const t of visible) {
      if (!selectedTransferIds.has(t.id)) next.add(t.id);
    }
    selectedTransferIds = next;
  }

  function clearTransferSelection() {
    selectedTransferIds = new Set();
  }

  function pauseSelectedTransfers() {
    service.queue.pauseMany(visibleSelectedIds);
  }

  function resumeSelectedTransfers() {
    service.queue.resumeMany(visibleSelectedIds);
  }

  function cancelSelectedTransfers() {
    for (const id of visibleSelectedIds) service.queue.cancel(id);
  }

  function retrySelectedTransfers() {
    const { failed } = service.queue.retryMany(visibleSelectedIds);
    if (failed > 0) onError(fileMessage('interrupted'));
  }

  function removeSelectedTransfers() {
    service.queue.remove(visibleSelectedIds);
    clearTransferSelection();
  }

  function retryAllFailedTransfers() {
    const failedIds = tasks
      .filter((t) => ['error', 'canceled', 'interrupted'].includes(t.status))
      .map((t) => t.id);
    if (failedIds.length === 0) return;
    const { failed } = service.queue.retryMany(failedIds);
    if (failed > 0) onError(fileMessage('interrupted'));
  }

  const items = $derived(
    visible.map((t) => ({
      id: t.id,
      name: t.name,
      status:
        t.status === 'canceling' || t.status === 'pausing'
          ? ('running' as const)
          : t.status === 'interrupted'
            ? ('error' as const)
            : t.status,
      percent: t.size ? Math.min(100, Math.round((t.transferred / t.size) * 100)) : t.status === 'done' ? 100 : 0,
      summary: formatTaskSummary(t),
      timeLabel: formatTaskTime(t),
      sourcePath: t.source.path,
      destPath: t.destination.path,
      localRevealPath: t.destination.kind === 'local' ? t.destination.path : t.source.kind === 'local' ? t.source.path : undefined,
      routeLabel: `${t.source.label ?? t.source.path} → ${t.destination.label ?? t.destination.path}`,
    })),
  );
</script>

<div class="ws-shell files-workspace" bind:clientWidth={workspaceWidth} data-aerotab-focus-zone="">
  <div class="files-main-row">
    {#if hostSidebarExpanded}
      <aside class="files-host-sidebar" style={`width:${hostSidebarWidth}px`} aria-label={i18n.t('files.hostSidebar')}>
        <div class="host-sidebar-head">
          <span class="host-sidebar-title">{i18n.t('files.hostSidebar')}</span>
          <button
            type="button"
            class="host-toggle-btn"
            onclick={() => { hostSidebarOverride = false; }}
            title={i18n.t('files.toggleHostSidebar')}
            aria-label={i18n.t('files.toggleHostSidebar')}
          >
            <PanelLeftClose size={14} />
          </button>
        </div>

        <div class="host-sidebar-controls">
          {#if groupNames.length > 0}
            <select
              class="host-group-select"
              bind:value={hostGroupFilter}
              aria-label={i18n.t('files.allGroups')}
            >
              <option value="__all__">{i18n.t('files.allGroups')}</option>
              {#each groupNames as g (g)}
                <option value={g}>{g}</option>
              {/each}
            </select>
          {/if}
          <div class="host-search-wrap">
            <Search size={12} class="text-[var(--color-fg-muted)] shrink-0" />
            <input
              type="text"
              class="host-search-input"
              bind:value={hostSearch}
              placeholder={i18n.t('files.searchHosts')}
              aria-label={i18n.t('files.searchHosts')}
            />
          </div>
        </div>

        <div class="host-sidebar-list">
          <button
            type="button"
            class="host-row"
            class:active-endpoint={activeLeftEndpoint === '__local__' || activeRightEndpoint === '__local__'}
            onclick={(ev) => openFromHostSidebar('__local__', ev)}
          >
            <Monitor size={14} class="text-[var(--color-accent)] shrink-0" />
            <div class="host-row-text">
              <span class="host-row-name">{fileMessage('local')}</span>
            </div>
          </button>

          {#each filteredHosts as p (p.id)}
            <button
              type="button"
              class="host-row"
              class:active-endpoint={activeLeftEndpoint === p.id || activeRightEndpoint === p.id}
              onclick={(ev) => openFromHostSidebar(p.id, ev)}
              title={`${p.name} (${profileEndpointLabel(p)})`}
            >
              <ProfileIcon icon={p.icon} name={p.name} kind={p.kind} size={13} />
              <div class="host-row-text">
                <span class="host-row-name">{p.name}</span>
                <span class="host-row-sub">{p.ssh.user}@{p.ssh.host}</span>
              </div>
            </button>
          {/each}
        </div>

        <div
          class="host-drop-zone"
          class:hovering={dropZoneHover}
          role="region"
          aria-label={i18n.t('files.dropToDownload')}
          ondragover={(ev) => {
            const types = ev.dataTransfer?.types;
            if (types && (types.includes(SFTP_DRAG_REMOTE) || (types.includes('text/plain') && !types.includes(SFTP_DRAG_LOCAL)))) {
              ev.preventDefault();
              dropZoneHover = true;
            }
          }}
          ondragleave={() => { dropZoneHover = false; }}
          ondrop={(ev) => { void handleSidebarDrop(ev); }}
        >
          <Download size={14} />
          <span>{i18n.t('files.dropToDownload')}</span>
        </div>
      </aside>
      <Splitter
        value={hostSidebarWidth}
        min={180}
        max={340}
        label={i18n.t('files.hostSidebar')}
        onChange={(v) => (hostSidebarWidth = v)}
        storageKey="files.hostSidebar"
      />
    {:else}
      <div class="files-host-rail">
        <button
          type="button"
          class="host-toggle-btn"
          onclick={() => { hostSidebarOverride = true; }}
          title={i18n.t('files.toggleHostSidebar')}
          aria-label={i18n.t('files.toggleHostSidebar')}
        >
          <PanelLeftOpen size={14} />
        </button>
      </div>
    {/if}

    <div class="files-panes-col">
      <div class="files-sides" bind:clientWidth={sidesWidth} style={`grid-template-columns:minmax(0,${sideRatio}fr) 5px minmax(0,${100-sideRatio}fr);`}>
        <FileWorkspaceSide
          {rpc}
          {profiles}
          tabs={layout.left}
          activeId={layout.activeLeft}
          label={fileMessage('left')}
          focused={activeSide === 'left'}
          {refreshToken}
          oppositeRemote={rightRemoteForLeft}
          oppositeLocalPath={rightLocalPathForLeft ?? defaultDownloadDir}
          onFocus={() => { activeSide = 'left'; }}
          onAdd={(endpointId = '__local__', path = '') => change('left', 'add', '', endpointId, path)}
          onActivate={(id) => change('left', 'activate', id)}
          onClose={(id) => change('left', 'close', id)}
          onChange={persist}
          {onOpenInTerminal}
          {onError}
        />
        <Splitter unitsPerPixel={100/Math.max(1,sidesWidth)} value={sideRatio} min={15} max={85} label={fileMessage('title')} onChange={(v) => (sideRatio = v)} storageKey="files.sides" />
        <FileWorkspaceSide
          {rpc}
          {profiles}
          tabs={layout.right}
          activeId={layout.activeRight}
          label={fileMessage('right')}
          focused={activeSide === 'right'}
          {refreshToken}
          oppositeRemote={leftRemoteForRight}
          oppositeLocalPath={leftLocalPathForRight ?? defaultDownloadDir}
          onFocus={() => { activeSide = 'right'; }}
          onAdd={(endpointId = '__local__', path = '') => change('right', 'add', '', endpointId, path)}
          onActivate={(id) => change('right', 'activate', id)}
          onClose={(id) => change('right', 'close', id)}
          onChange={persist}
          {onOpenInTerminal}
          {onError}
        />
      </div>
      <Splitter axis="y" value={queueHeight} min={100} max={500} sign={-1} label={fileMessage('title')} onChange={(v) => (queueHeight = v)} storageKey="files.queue" />
      <section class="files-queue" style={`height:${queueHeight}px;max-height:65%;`}>
        <div class="queue-switch">
          <button type="button" class="queue-tab" aria-pressed={!history} onclick={() => { history = false; }}>{i18n.t('transfer.queueActive')} · {tasks.filter((t) => isActiveStatus(t.status)).length}</button>
          <button type="button" class="queue-tab" aria-pressed={history} onclick={() => { history = true; }}>
            <span>{i18n.t('transfer.history')} · {tasks.filter((t) => !isActiveStatus(t.status)).length}</span>
            {#if failedHistoryCount > 0}
              <span class="queue-err-badge">{failedHistoryCount}</span>
            {/if}
          </button>
        </div>
        <SftpTransferQueue
          variant="full"
          queueView={history ? 'history' : 'active'}
          tasks={items}
          selectedIds={visibleSelectedIds}
          onToggleSelect={toggleTransferSelection}
          onSelectAll={selectAllTransfers}
          onInvertSelection={invertTransferSelection}
          onClearSelection={clearTransferSelection}
          onSetSelection={(ids) => { selectedTransferIds = ids; }}
          onPauseSelected={pauseSelectedTransfers}
          onResumeSelected={resumeSelectedTransfers}
          onCancelSelected={cancelSelectedTransfers}
          onRetrySelected={retrySelectedTransfers}
          onRemoveSelected={removeSelectedTransfers}
          onPause={(id) => service.queue.pause(id)}
          onResume={(id) => service.queue.resume(id)}
          onCancel={(id) => service.queue.cancel(id)}
          onRetry={(id) => { if (!service.queue.retry(id)) onError(fileMessage('interrupted')); }}
          onDelete={(id) => service.queue.remove([id])}
          onCancelAll={() => { for (const task of tasks) service.queue.cancel(task.id); }}
          onClearFinished={() => service.queue.clearFinished()}
          onRetryFailed={retryAllFailedTransfers}
          onClearHistory={() => service.queue.clearFinished()}
        />
      </section>
    </div>
  </div>
</div>

<style>
  .files-workspace {
    flex: 1;
    width: 100%;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .files-main-row {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    overflow: hidden;
  }
  .files-host-rail {
    width: 34px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    padding-top: 6px;
    background: var(--color-panel);
    border-right: 1px solid var(--color-border-soft);
  }
  .files-host-sidebar {
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    min-width: 180px;
    min-height: 0;
    background: var(--color-panel);
    border-right: 1px solid var(--color-border-soft);
    overflow: hidden;
  }
  .host-sidebar-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    min-height: 34px;
    padding: 0 8px 0 10px;
    border-bottom: 1px solid var(--color-border-soft);
    background: var(--color-surface-raised);
  }
  .host-sidebar-title {
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--color-fg-muted);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .host-toggle-btn {
    width: 26px;
    height: 26px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: var(--radius-xs);
    border: none;
    background: transparent;
    color: var(--color-fg-muted);
    cursor: pointer;
  }
  .host-toggle-btn:hover {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }
  .host-sidebar-controls {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border-bottom: 1px solid var(--color-border-soft);
  }
  .host-group-select {
    width: 100%;
    height: 28px;
    padding: 0 6px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-xs);
    background: var(--color-bg-soft);
    color: var(--color-fg);
    font-size: var(--text-meta);
  }
  .host-search-wrap {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 28px;
    padding: 0 8px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-xs);
    background: var(--color-bg-soft);
  }
  .host-search-wrap:focus-within {
    border-color: var(--color-accent);
  }
  .host-search-input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--color-fg);
    font-size: var(--text-meta);
    outline: none;
  }
  .host-sidebar-list {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 4px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .host-row {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border: 1px solid transparent;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--color-fg);
    text-align: left;
    cursor: pointer;
  }
  .host-row:hover {
    background: var(--color-surface-hover);
  }
  .host-row.active-endpoint {
    background: var(--color-surface-selected);
    border-color: color-mix(in oklab, var(--color-accent) 35%, var(--color-border-soft));
  }
  .host-row-text {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .host-row-name {
    font-size: var(--text-compact);
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .host-row-sub {
    font-size: 11px;
    font-family: var(--font-mono);
    color: var(--color-fg-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .host-drop-zone {
    margin: 6px;
    padding: 10px 8px;
    border: 1px dashed var(--color-border);
    border-radius: var(--radius-sm);
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    text-align: center;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    background: var(--color-bg-soft);
    flex-shrink: 0;
  }
  .host-drop-zone.hovering {
    border-color: var(--color-accent);
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
  }
  .files-panes-col {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .files-sides {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    flex: 1;
    min-height: 0;
    gap: 1px;
    background: var(--color-border-soft);
  }
  .files-queue {
    flex-shrink: 0;
    max-height: 32%;
    min-height: 140px;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background: var(--color-panel);
    border-top: 1px solid var(--color-border-soft);
  }
  .queue-switch {
    display: flex;
    gap: 6px;
    padding: 6px 12px;
    background: var(--color-bg-soft);
    border-bottom: 1px solid var(--color-border-soft);
  }
  .queue-tab {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 26px;
    padding: 3px 10px;
    border-radius: var(--radius-xs);
    border: 1px solid transparent;
    background: transparent;
    color: var(--color-fg-muted);
    font: inherit;
    font-size: var(--text-meta);
    font-weight: 500;
    font-variant-numeric: tabular-nums;
    cursor: pointer;
    transition: background-color var(--duration-fast) ease, color var(--duration-fast) ease, border-color var(--duration-fast) ease;
  }
  .queue-err-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 16px;
    height: 16px;
    padding: 0 4px;
    border-radius: 999px;
    background: color-mix(in oklab, var(--color-danger) 20%, transparent);
    color: var(--color-danger);
    font-size: 11px;
    font-weight: 600;
    line-height: 1;
  }
  .queue-tab:hover {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }
  .queue-tab[aria-pressed='true'] {
    background: var(--color-surface-selected);
    border-color: color-mix(in oklab, var(--color-accent) 40%, var(--color-border-soft));
    color: var(--color-accent-text);
    font-weight: 600;
  }
  button:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: -2px;
  }
</style>
