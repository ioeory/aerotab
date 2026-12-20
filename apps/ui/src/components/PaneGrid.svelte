<script lang="ts">
  import { GripVertical, Maximize2, Minimize2, X } from '@lucide/svelte';
  import { onDestroy, onMount, tick } from 'svelte';
  import PaneNodeView from './PaneNodeView.svelte';
  import RemoteDesktopPane from './RemoteDesktopPane.svelte';
  import TerminalPane from './TerminalPane.svelte';
  import { isDesktopRuntime } from '../lib/webCapabilities';
  import { tabs, type Tab } from '../lib/tabs.svelte';
  import { dispatchFitAllPanes, dispatchFocusPane } from '../lib/focusPane';
  import {
    endPaneDrag,
    getPaneDragHit,
    installPaneDragGlobalHandlers,
    isPaneDragActive,
    startPointerPaneDrag,
    subscribePaneDragHit,
    type PaneDropHit,
  } from '../lib/paneDrag';
  import { i18n } from '../lib/i18n.svelte';
  import type { PaneDropSide } from '../lib/tabs.svelte';
  import type { RpcClient } from '../lib/rpc';
  import { closeSessionsInBackground, markRemoteSession } from '../lib/sessionClose';
  import { notifySessionsClosing } from '../lib/sessionLifecycle';

  /**
   * Host TerminalPane instances in a flat `{#each tab.panes (pane.id)}` list and
   * only use the recursive layout tree for chrome / measure slots.
   *
   * Why: insertRelative wraps a leaf in a new split, which used to destroy and
   * remount TerminalPane (Svelte branch swap). Native VT then called
   * terminal.detach and wiped scrollback — the "split clears old pane" bug.
   * Keep session-keyed panes mounted across layout reparenting.
   */
  interface Props {
    rpc: RpcClient;
    tab: Tab;
    settingsRev: number;
    onRetryProfile?: (pane: import('../lib/types').SessionMeta) => void;
    onOpenSftp?: () => void;
    onSplitRight?: () => void;
    onSplitDown?: () => void;
    broadcastEnabled?: boolean;
    broadcastTargetIds?: string[];
    tabVisible?: boolean;
    onError?: (msg: string) => void;
    onAiTroubleshoot?: (id: string, text: string, evidence?: import('../lib/aiTroubleshoot').TroubleshootEvidenceTarget) => void;
    onRequestVaultUnlock?: () => void;
    onOpenRemoteExternal?: (pane: import('../lib/types').SessionMeta) => void;
    onReconnectRemote?: (pane: import('../lib/types').SessionMeta, opts?: { overrideIgnoreCert?: boolean; password?: string }) => Promise<void>;
  }

  let {
    rpc,
    tab,
    settingsRev,
    onRetryProfile,
    onOpenSftp,
    onSplitRight,
    onSplitDown,
    broadcastEnabled = false,
    broadcastTargetIds = [],
    tabVisible = true,
    onError,
    onAiTroubleshoot,
    onRequestVaultUnlock,
    onOpenRemoteExternal,
    onReconnectRemote,
  }: Props = $props();

  let gridEl: HTMLDivElement | null = $state(null);
  let paneBox = $state<Record<string, { left: number; top: number; width: number; height: number }>>({});
  let syncRaf = 0;
  let slotObserver: ResizeObserver | null = null;
  let dragHit = $state<PaneDropHit | null>(null);

  function dropBandStyle(side: PaneDropSide): string {
    switch (side) {
      case 'left': return 'left: 0; top: 0; width: 34%; height: 100%;';
      case 'right': return 'right: 0; top: 0; width: 34%; height: 100%;';
      case 'up': return 'left: 0; top: 0; width: 100%; height: 34%;';
      case 'down': return 'left: 0; bottom: 0; width: 100%; height: 34%;';
    }
  }

  function syncPaneBoxes(onlyPane?: string) {
    if (!gridEl) return;
    const gridRect = gridEl.getBoundingClientRect();
    if (gridRect.width < 2 || gridRect.height < 2) return;
    // DOMRects include ancestor CSS zoom; absolute pane styles use local CSS pixels.
    const scaleX = gridRect.width / gridEl.offsetWidth;
    const scaleY = gridRect.height / gridEl.offsetHeight;
    if (!Number.isFinite(scaleX) || !Number.isFinite(scaleY) || scaleX <= 0 || scaleY <= 0) return;
    const next: Record<string, { left: number; top: number; width: number; height: number }> = onlyPane ? { ...paneBox } : {};
    for (const pane of tab.panes) {
      if (onlyPane && pane.id !== onlyPane) continue;
      const slot = gridEl.querySelector(`[data-pane-slot="${CSS.escape(pane.id)}"]`) as HTMLElement | null;
      if (!slot) continue;
      const style = getComputedStyle(slot);
      if (style.display === 'none') continue;
      const r = slot.getBoundingClientRect();
      if (r.width < 2 || r.height < 2) continue;
      const left = Math.round((r.left - gridRect.left) / scaleX);
      const top = Math.round((r.top - gridRect.top) / scaleY);
      const right = Math.round((r.right - gridRect.left) / scaleX);
      const bottom = Math.round((r.bottom - gridRect.top) / scaleY);
      next[pane.id] = {
        left,
        top,
        width: Math.max(1, right - left),
        height: Math.max(1, bottom - top),
      };
    }
    paneBox = next;
  }

  function scheduleSync() {
    if (syncRaf) cancelAnimationFrame(syncRaf);
    syncRaf = requestAnimationFrame(() => {
      syncRaf = 0;
      syncPaneBoxes();
    });
  }

  $effect(() => {
    if (!tabVisible) return;
    void tab.maximizedPaneId;
    void tab.activePaneId;
    const ids = tab.panes.map((p) => p.id);
    dispatchFitAllPanes(ids);
  });

  $effect(() => {
    void tab.layout;
    void tab.panes;
    void tab.maximizedPaneId;
    void tabVisible;
    void tick().then(() => {
      scheduleSync();
      requestAnimationFrame(() => scheduleSync());
    });
  });

  onMount(() => {
    installPaneDragGlobalHandlers();
    const unsubHit = subscribePaneDragHit(() => {
      dragHit = getPaneDragHit();
    });
    slotObserver = new ResizeObserver(() => scheduleSync());
    if (gridEl) slotObserver.observe(gridEl);
    const onWin = () => scheduleSync();
    window.addEventListener('resize', onWin);
    scheduleSync();
    return () => {
      unsubHit();
      window.removeEventListener('resize', onWin);
    };
  });

  onDestroy(() => {
    if (syncRaf) cancelAnimationFrame(syncRaf);
    slotObserver?.disconnect();
    slotObserver = null;
  });

  function focusPane(sessionId: string) {
    tabs.focusPane(tab.id, sessionId);
    requestAnimationFrame(() => dispatchFocusPane(sessionId));
  }

  function closePane(sessionId: string, ev: Event) {
    ev.stopPropagation();
    const targetPane = tab.panes.find((p) => p.id === sessionId);
    const result = tabs.removePane(tab.id, sessionId);
    if (!result) return;
    if (targetPane && (targetPane.kind === 'Rdp' || targetPane.kind === 'Vnc')) {
      markRemoteSession(sessionId);
    }
    notifySessionsClosing([sessionId]);
    closeSessionsInBackground(rpc, [sessionId]);
  }

  function toggleMaximize(sessionId: string, ev: Event) {
    ev.stopPropagation();
    focusPane(sessionId);
    tabs.toggleMaximize(tab.id, sessionId);
    dispatchFitAllPanes(tab.panes.map((p) => p.id));
  }
</script>

<div
  bind:this={gridEl}
  class="absolute inset-0 min-w-0 min-h-0 overflow-hidden"
  role="presentation"
  ondragover={(e) => {
    if (isPaneDragActive()) e.preventDefault();
  }}
>
  <!-- Session-keyed terminals: survive leaf→split reparenting -->
  {#each tab.panes as pane (pane.id)}
    {@const box = paneBox[pane.id]}
    {@const focused = tab.activePaneId === pane.id}
    {@const hidden = !!tab.maximizedPaneId && tab.maximizedPaneId !== pane.id}
    <!-- Keep mounted while maximized-away so VT/xterm are not remounted (same as layoutVisible). -->
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions (focus-only mousedown guard; terminal descendants own keyboard input) -->
    <div
      class="group absolute z-0 flex flex-col min-w-0 min-h-0 overflow-hidden bg-[var(--color-bg)]"
      style={box && !hidden
        ? `left:${box.left}px;top:${box.top}px;width:${box.width}px;height:${box.height}px;`
        : 'display: none;'}
      data-pane-drop-tab={tab.id}
      data-pane-drop-pane={pane.id}
      role="group"
      tabindex="-1"
      onpointerdown={() => focusPane(pane.id)}
      onmousedown={(event) => {
        // WebView pane shell is focusable (tabindex=-1). A left click that is
        // meant for the terminal — whether it hit the shell (legacy
        // pointer-events:none) or the canvas/host — must not let the shell's
        // mousedown default steal IME focus after activation.
        // Leave buttons, inputs, and drag chrome alone.
        if (event.button !== 0) return;
        if (!event.currentTarget.querySelector('.terminal-host [data-terminal-view-backend="webview"], [data-remote-session]')) return;
        const target = event.target;
        if (!(target instanceof Element) || !event.currentTarget.contains(target)) return;
        if (target.closest('button, input, textarea, select, a, .pane-drag-handle')) return;
        event.preventDefault();
      }}
    >
        {#if tab.panes.length > 1}
          <div class="flex h-6 shrink-0 items-center gap-1 border-b border-[var(--color-border-soft)] bg-[var(--color-panel)]
                      {focused && !hidden ? 'text-[var(--color-fg)] shadow-[inset_0_2px_0_var(--color-accent-text)]' : 'text-[var(--color-fg-muted)]'}">
          <div
            role="button"
            tabindex="-1"
            class="pane-drag-handle mr-auto flex h-full items-center gap-0.5 px-1 text-[12px]
                   cursor-grab active:cursor-grabbing select-none touch-none"
            title={i18n.t('pane.movePane')}
            aria-label={i18n.t('pane.movePane')}
            onpointerdown={(e) => {
              e.stopPropagation();
              const handle = e.currentTarget as HTMLDivElement;
              startPointerPaneDrag(tab.id, pane.id, e, handle);
            }}
            onlostpointercapture={() => endPaneDrag()}
          >
            <GripVertical size={11} />
            <span>{tabs.paneIndex(tab, pane.id) + 1}</span>
          </div>
          <button
            type="button"
            title={tab.maximizedPaneId === pane.id ? i18n.t('pane.restorePane') : i18n.t('pane.maximizePane')}
            aria-label={tab.maximizedPaneId === pane.id ? i18n.t('pane.restorePane') : i18n.t('pane.maximizePane')}
            class="btn-ghost p-1"
            onclick={(e) => toggleMaximize(pane.id, e)}
            onpointerdown={(e) => e.stopPropagation()}
          >
            {#if tab.maximizedPaneId === pane.id}<Minimize2 size={12} />{:else}<Maximize2 size={12} />{/if}
          </button>
          <button
            type="button"
            title={i18n.t('pane.closePaneShortcut')}
            aria-label={i18n.t('pane.closePane')}
            class="btn-ghost mr-1 p-1 hover:!text-[var(--color-danger)]"
            onclick={(e) => closePane(pane.id, e)}
            onpointerdown={(e) => e.stopPropagation()}
          >
            <X size={12} />
          </button>
          </div>
        {/if}
        <div class="relative min-h-0 min-w-0 flex-1 overflow-hidden">
        {#if pane.connection}
          <div class="h-full flex flex-col items-center justify-center gap-3 p-6 text-center bg-[var(--color-bg)]" role="status">
            <div class="font-medium">{pane.title}</div>
            <div class="text-[var(--color-fg-muted)]">{i18n.t(pane.connection.status === 'connecting' ? 'terminal.connecting' : 'terminal.connectionFailed')}</div>
            {#if pane.connection.error}<p class="text-[var(--color-danger)] text-sm break-all max-w-lg">{pane.connection.error.replace(/^VAULT_LOCKED:\s*/, '')}</p>{/if}
            <div class="flex flex-wrap justify-center gap-2">
              {#if pane.connection.status === 'failed' && pane.connection.error?.startsWith('VAULT_LOCKED:') && onRequestVaultUnlock}
                <button class="btn-primary" onclick={onRequestVaultUnlock}>{i18n.t('vault.unlockPromptSubmit')}</button>
              {/if}
              {#if pane.connection.status === 'failed'}<button class="btn-secondary" onclick={() => onRetryProfile?.(pane)}>{i18n.t('terminal.reconnect')}</button>{/if}
              {#if pane.connection.status === 'failed' && (pane.kind === 'Rdp' || pane.kind === 'Vnc') && isDesktopRuntime() && onOpenRemoteExternal}
                <button class="btn-secondary" onclick={() => onOpenRemoteExternal(pane)}>{i18n.t('remote.openExternal')}</button>
              {/if}
              <button class="btn-secondary" onclick={(e) => closePane(pane.id, e)}>{i18n.t('pane.closePane')}</button>
            </div>
          </div>
        {:else if pane.kind === 'Rdp' || pane.kind === 'Vnc'}
          <RemoteDesktopPane
            session={pane}
            {rpc}
            active={focused && tabVisible}
            visible={!hidden && tabVisible}
            inMultiPane={tab.panes.length > 1}
            onActivate={() => {
              if (!tabVisible || hidden) return;
              tabs.focusPane(tab.id, pane.id);
              requestAnimationFrame(() => dispatchFocusPane(pane.id));
            }}
            onClose={() => closePane(pane.id, new Event('close'))}
            onOpenExternal={onOpenRemoteExternal ? () => onOpenRemoteExternal(pane) : undefined}
            {onRequestVaultUnlock}
            onReconnect={onReconnectRemote ? (opts) => onReconnectRemote(pane, opts) : undefined}
          />
        {:else}
        <TerminalPane
          {rpc}
          session={pane}
          active={focused && tabVisible}
          onActivate={() => {
            if (!tabVisible || hidden) return;
            tabs.focusPane(tab.id, pane.id);
            requestAnimationFrame(() => dispatchFocusPane(pane.id));
          }}
          layoutVisible={!hidden}
          {tabVisible}
          {settingsRev}
          onClosePane={() => closePane(pane.id, new Event('close'))}
          {onOpenSftp}
          {onSplitRight}
          {onSplitDown}
          onMaximize={() => toggleMaximize(pane.id, new Event('click'))}
          {broadcastEnabled}
          {broadcastTargetIds}
          {onAiTroubleshoot}
          {onError}
        />
        {/if}
        </div>
        {#if dragHit?.kind === 'pane' && dragHit.paneId === pane.id && !hidden}
          <div class="absolute inset-0 z-20 pointer-events-none border-2 border-[var(--color-accent-text)] bg-[var(--color-accent-text)]/10">
            <div class="absolute bg-[var(--color-accent-text)]/25" style={dropBandStyle(dragHit.side)}></div>
          </div>
        {/if}
    </div>
  {/each}

  <!-- Layout measure + splitters above terminals; pointer-events only on splitters -->
  <div class="absolute inset-0 z-10 min-w-0 min-h-0 pointer-events-none">
    <PaneNodeView
      {rpc}
      {tab}
      node={tab.layout}
      {settingsRev}
      {tabVisible}
      {onOpenSftp}
      {onSplitRight}
      {onSplitDown}
      {broadcastEnabled}
      {broadcastTargetIds}
      {onError}
    />
  </div>
</div>
