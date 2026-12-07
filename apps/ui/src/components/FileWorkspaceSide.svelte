<script lang="ts">
  import { untrack } from 'svelte';
  import { Monitor, Server } from '@lucide/svelte';
  import type { RpcClient } from '../lib/rpc';
  import { tauriInvoke } from '../lib/rpc';
  import type { StoredProfile, LocalEntry, SshProfileSpec } from '../lib/types';
  import type { FileTab } from '../lib/fileWorkspace';
  import { getFileTransferService } from '../lib/fileTransferService';
  import { fileMessage } from '../lib/fileMessages';
  import { parseRemoteDrag, normalizeRemoteDragItems, readSftpDragData, SFTP_DRAG_REMOTE, DRIVES_ROOT, joinLocalPath, parentLocalPath } from '../lib/sftpLocal';
  import { normalizeLocalInputPath } from '../lib/sftpFormatting';
  import { PathHistory, isPathPinned, loadPinnedPaths, togglePinnedPath } from '../lib/sftpNavigation';
  import SftpBrowser from './SftpBrowser.svelte';
  import SftpLocalPane from './SftpLocalPane.svelte';
  import EndpointSelector from './EndpointSelector.svelte';

  export type SftpTerminalRequest =
    | { kind: 'local'; cwd: string }
    | { kind: 'remote'; profileId?: string; source?: { name: string; ssh: SshProfileSpec }; cwd: string; sudo?: boolean };

  export interface OppositeRemoteTarget {
    sessionId: string;
    profileId?: string;
    cwd: string;
    label?: string;
  }

  interface Props {
    rpc: RpcClient;
    profiles: StoredProfile[];
    tabs: FileTab[];
    activeId: string;
    label: string;
    focused?: boolean;
    refreshToken?: number;
    oppositeRemote?: OppositeRemoteTarget | null;
    oppositeLocalPath?: string | null;
    onFocus?: () => void;
    onAdd: (endpointId?: string, path?: string) => void;
    onActivate: (id: string) => void;
    onClose: (id: string) => void;
    onChange: () => void;
    onOpenInTerminal?: (req: SftpTerminalRequest) => void;
    onError: (message: string) => void;
  }

  let {
    rpc,
    profiles,
    tabs,
    activeId,
    label,
    focused = false,
    refreshToken = 0,
    oppositeRemote = null,
    oppositeLocalPath = null,
    onFocus,
    onAdd,
    onActivate,
    onClose,
    onChange,
    onOpenInTerminal,
    onError,
  }: Props = $props();

  const service = getFileTransferService(untrack(() => rpc));
  let localData = $state<Record<string, { entries: LocalEntry[]; loading: boolean; error: string | null }>>({});
  let pinRevision = $state(0);
  let historyRev = $state(0);
  const sequences = new Map<string, number>();
  const localHistories = new Map<string, PathHistory>();

  function liveLocalTab(tabId: string): FileTab | null {
    return tabs.find((t) => t.id === tabId && t.endpointId === '__local__') ?? null;
  }

  function bumpSequence(tabId: string): number {
    const seq = (sequences.get(tabId) ?? 0) + 1;
    sequences.set(tabId, seq);
    return seq;
  }

  function historyFor(tabId: string, initial?: string): PathHistory {
    let h = localHistories.get(tabId);
    if (!h) {
      h = new PathHistory(initial);
      localHistories.set(tabId, h);
    }
    return h;
  }

  async function navigate(
    tab: FileTab,
    rawPath: string,
    opts?: { historyAction?: 'push' | 'back' | 'forward' | 'none' },
  ) {
    const tabId = tab.id;
    if (!liveLocalTab(tabId)) return;
    const path = normalizeLocalInputPath(rawPath);
    if (!path) return;
    const seq = bumpSequence(tabId);
    localData[tabId] = { entries: localData[tabId]?.entries ?? [], loading: true, error: null };
    try {
      const rows = await tauriInvoke<LocalEntry[]>('local_list_dir', { path });
      if (!rows) throw Error('Desktop file API unavailable');
      const liveTab = liveLocalTab(tabId);
      if (sequences.get(tabId) !== seq || !liveTab) return;
      liveTab.path = path;
      const action = opts?.historyAction ?? 'push';
      const h = historyFor(tabId);
      if (action === 'back') h.back();
      else if (action === 'forward') h.forward();
      else if (action === 'push') h.push(path);
      if (action !== 'none') historyRev += 1;
      localData[tabId] = { entries: rows, loading: false, error: null };
      onChange();
    } catch (e) {
      if (sequences.get(tabId) === seq && liveLocalTab(tabId)) {
        localData[tabId] = {
          entries: localData[tabId]?.entries ?? [],
          loading: false,
          error: String(e),
        };
      }
    }
  }

  async function home(tab: FileTab) {
    const tabId = tab.id;
    if (!liveLocalTab(tabId)) return;
    const seq = bumpSequence(tabId);
    try {
      const path = await tauriInvoke<string>('local_home_dir');
      const liveTab = liveLocalTab(tabId);
      if (sequences.get(tabId) !== seq || !liveTab) return;
      if (path) await navigate(liveTab, path);
    } catch (e) {
      if (sequences.get(tabId) === seq && liveLocalTab(tabId)) {
        localData[tabId] = { entries: [], loading: false, error: String(e) };
        onError(String(e));
      }
    }
  }

  function stepLocalHistory(tab: FileTab, dir: 'back' | 'forward') {
    if (localData[tab.id]?.loading) return;
    const h = historyFor(tab.id, tab.path);
    const target = dir === 'back' ? h.peekBack() : h.peekForward();
    if (target) void navigate(tab, target, { historyAction: dir });
  }

  function drop(tab: FileTab, event: DragEvent) {
    event.preventDefault();
    if (!tab.path || tab.path === '__drives__') return;
    const raw = readSftpDragData(event.dataTransfer, SFTP_DRAG_REMOTE);
    if (!raw) return;
    const remote = parseRemoteDrag(raw);
    if (!remote?.sourceSessionId) return;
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
          destination: { kind: 'local', path: joinLocalPath(tab.path, item.name) },
          entryKind: item.kind,
          size: item.size,
        });
      }
    } catch (e) {
      onError(String(e));
    }
  }

  $effect(() => {
    const allTabIds = new Set(tabs.map((t) => t.id));
    const localTabIds = new Set<string>();
    for (const tab of tabs) {
      if (tab.endpointId === '__local__') {
        localTabIds.add(tab.id);
        if (!localData[tab.id]) {
          localData[tab.id] = { entries: [], loading: true, error: null };
          if (tab.path) void navigate(tab, tab.path);
          else void home(tab);
        }
      }
    }
    for (const id of Object.keys(localData)) {
      if (!localTabIds.has(id)) {
        bumpSequence(id);
        delete localData[id];
        localHistories.delete(id);
      }
    }
    for (const id of Array.from(sequences.keys())) {
      if (!allTabIds.has(id)) {
        sequences.delete(id);
      }
    }
  });

  let lastHandledRefreshToken = 0;
  $effect(() => {
    const token = refreshToken;
    if (token <= 0 || token === lastHandledRefreshToken) return;
    lastHandledRefreshToken = token;
    const current = untrack(() => tabs.find((t) => t.id === activeId) ?? tabs[0] ?? null);
    if (current && current.endpointId === '__local__' && current.path) {
      void navigate(current, current.path, { historyAction: 'none' });
    }
  });

  const activeTab = $derived(tabs.find((t) => t.id === activeId) ?? tabs[0] ?? null);
</script>

<section
  class="file-side"
  class:side-focused={focused}
  aria-label={label}
  onpointerdown={() => onFocus?.()}
  onfocusin={() => onFocus?.()}
>
  <div class="file-tabs" role="tablist" aria-label={label}>
    <div class="file-tabs-list">
      {#each tabs as tab (tab.id)}
        {@const tabTitle = tab.endpointId === '__local__' ? fileMessage('local') : profiles.find((p) => p.id === tab.endpointId)?.name ?? fileMessage('pick')}
        <div class="tab-heading" class:active={activeId === tab.id}>
          <button
            type="button"
            class="tab-activate"
            role="tab"
            aria-selected={activeId === tab.id}
            aria-controls={`panel-${tab.id}`}
            title={tab.path ? `${tabTitle} — ${tab.path}` : tabTitle}
            onclick={() => onActivate(tab.id)}
          >
            {#if tab.endpointId === '__local__'}
              <Monitor size={12} class="shrink-0" />
            {:else}
              <Server size={12} class="shrink-0" />
            {/if}
            <span class="tab-name">{tabTitle}</span>
          </button>
          <button type="button" class="tab-close" aria-label={fileMessage('close')} onclick={() => onClose(tab.id)}>×</button>
        </div>
      {/each}
      <button type="button" class="tab-add" aria-label={fileMessage('add')} title={fileMessage('add')} onclick={() => onAdd()}>+</button>
    </div>

    {#if activeTab}
      <div class="side-endpoint-compact">
        <EndpointSelector
          {profiles}
          value={activeTab.endpointId}
          localLabel={fileMessage('local')}
          placeholder={fileMessage('pick')}
          onChange={(id) => {
            bumpSequence(activeTab.id);
            activeTab.endpointId = id;
            activeTab.path = '';
            delete localData[activeTab.id];
            localHistories.delete(activeTab.id);
            onChange();
          }}
        />
      </div>
    {/if}
  </div>

  {#each tabs as tab (tab.id)}
    <div id={`panel-${tab.id}`} class="file-tab-panel" hidden={tab.id !== activeId} role="tabpanel">
      <div class="file-tab-body">
        {#if tab.endpointId === '__local__'}
          {@const hist = historyFor(tab.id, tab.path)}
          <SftpLocalPane
            {rpc}
            embedded={true}
            cwd={tab.path}
            entries={localData[tab.id]?.entries ?? []}
            loading={localData[tab.id]?.loading ?? true}
            listError={localData[tab.id]?.error ?? null}
            {oppositeRemote}
            canBack={historyRev >= 0 ? hist.canBack() : false}
            canForward={historyRev >= 0 ? hist.canForward() : false}
            recentPaths={historyRev >= 0 ? hist.recent() : []}
            pinnedPaths={pinRevision >= 0 ? loadPinnedPaths('__local__') : []}
            pinned={pinRevision >= 0 ? isPathPinned('__local__', tab.path) : false}
            onBack={() => stepLocalHistory(tab, 'back')}
            onForward={() => stepLocalHistory(tab, 'forward')}
            onTogglePin={tab.path && tab.path !== DRIVES_ROOT
              ? () => {
                  togglePinnedPath('__local__', tab.path);
                  pinRevision += 1;
                }
              : undefined}
            onRefresh={() => void navigate(tab, tab.path, { historyAction: 'none' })}
            onNavigate={(path) => void navigate(tab, path)}
            onGoUp={() => void navigate(tab, parentLocalPath(tab.path))}
            onOpenInNewTab={(path) => onAdd('__local__', path)}
            onOpenInTerminal={onOpenInTerminal ? (cwd) => onOpenInTerminal({ kind: 'local', cwd }) : undefined}
            onDropRemote={(event) => drop(tab, event)}
            onDropFiles={(event) => event.preventDefault()}
            onDragOverPane={(event) => event.preventDefault()}
            {onError}
          />
        {:else}
          {@const profile = profiles.find((p) => p.id === tab.endpointId)}
          {#if profile?.kind === 'ssh'}
            {#key tab.endpointId}
              <SftpBrowser
                {rpc}
                {profile}
                registryId={tab.id}
                mode="dock" showLocalPane={false}
                embedded={true}
                {refreshToken}
                {oppositeLocalPath}
                initialPath={tab.path || '.'}
                onPathChange={(path) => {
                  tab.path = path;
                  onChange();
                }}
                onOpenInNewTab={(path) => onAdd(tab.endpointId, path)}
                {onOpenInTerminal}
                onClose={() => onClose(tab.id)}
                {onError}
              />
            {/key}
          {:else}
            <div class="p-4 text-[13px] text-[var(--color-fg-muted)]">{fileMessage('pick')}</div>
          {/if}
        {/if}
      </div>
    </div>
  {/each}
</section>

<style>
  .file-side {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    background: var(--color-bg-soft);
  }
  .file-side.side-focused {
    box-shadow: inset 0 2px 0 color-mix(in oklab, var(--color-accent) 70%, transparent);
  }
  .file-tabs {
    display: flex;
    align-items: center;
    gap: 6px;
    border-bottom: 1px solid var(--color-border-soft);
    background: var(--color-surface-raised);
    min-height: 34px;
    padding: 0 6px 0 0;
    flex-shrink: 0;
    min-width: 0;
  }
  .file-tabs-list {
    display: flex;
    align-items: stretch;
    flex: 1;
    min-width: 0;
    overflow-x: auto;
    scrollbar-width: none;
  }
  .file-tabs-list::-webkit-scrollbar {
    display: none;
  }
  .tab-heading {
    display: flex;
    align-items: stretch;
    flex: none;
    max-width: 210px;
    border-right: 1px solid var(--color-border-soft);
    color: var(--color-fg-muted);
  }
  .tab-heading.active {
    background: var(--color-panel);
    color: var(--color-accent-text);
  }
  .tab-activate {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 5px 8px;
    min-width: 0;
    background: transparent;
    border: none;
    color: inherit;
    font: inherit;
    font-size: var(--text-meta);
    font-weight: 500;
    cursor: pointer;
  }
  .tab-heading.active .tab-activate {
    font-weight: 600;
  }
  .tab-name {
    max-width: 150px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tab-close {
    padding: 0 6px;
    background: transparent;
    border: none;
    color: var(--color-fg-muted);
    cursor: pointer;
    font-size: 13px;
  }
  .tab-close:hover {
    color: var(--color-fg);
    background: var(--color-surface-hover);
  }
  .tab-add {
    padding: 0 10px;
    background: transparent;
    border: none;
    color: var(--color-fg-muted);
    cursor: pointer;
    font-size: 15px;
    flex-shrink: 0;
  }
  .tab-add:hover {
    color: var(--color-fg);
    background: var(--color-surface-hover);
  }
  .side-endpoint-compact {
    flex-shrink: 0;
    max-width: 190px;
  }
  .file-tab-panel {
    display: flex;
    flex: 1;
    min-width: 0;
    min-height: 0;
    flex-direction: column;
  }
  .file-tab-panel[hidden] {
    display: none;
  }
  .file-tab-body {
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  button:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: -2px;
  }
</style>
