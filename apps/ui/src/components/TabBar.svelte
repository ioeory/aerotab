<script lang="ts">
  import { workspaceMenu } from '../lib/workspaceMenu';
  import { X, Terminal as TerminalIcon, Server, Usb, Columns2, Rows2, Plus, FolderOpen, ListTree, ArrowLeftRight, PanelLeft, PanelTop, Pencil, RotateCcw, Copy, XCircle } from '@lucide/svelte';
  import { tabs, type SplitDir, type Tab } from '../lib/tabs.svelte';
  import { dispatchFocusPane } from '../lib/focusPane';
  import { isOverlayBlockingInput } from '../lib/modalFocus';
  import {
    endPaneDrag,
    getPaneDragHit,
    isPaneDragActive,
    readPaneDragData,
    subscribePaneDragHit,
  } from '../lib/paneDrag';
  import { getWindowSettings } from '../lib/windowSettings';
  import { onMount, tick } from 'svelte';
  import { i18n } from '../lib/i18n.svelte';
  import { clampMenuToViewport } from '../lib/contextMenuPosition';
  import { appConfirm, appPrompt } from '../lib/confirm.svelte';
  import type { RpcClient } from '../lib/rpc';

  interface Props {
    rpc: RpcClient;
    onAddTab?: () => void;
    onAddTransferTab?: () => void;
    onSplit?: (direction: SplitDir) => void;
    onSplitLeft?: () => void;
    onSplitUp?: () => void;
    onOpenSftp?: () => void;
    onDuplicateTab?: (tab: Tab) => void;
    onCloseTab?: (tab: Tab) => void;
    onCloseOthers?: (tabId: string) => void;
    onCloseToRight?: (tabIndex: number) => void;
    onCloseAll?: () => void;
  }
  let {
    rpc,
    onAddTab,
    onAddTransferTab,
    onSplit,
    onSplitLeft,
    onSplitUp,
    onOpenSftp,
    onDuplicateTab,
    onCloseTab,
    onCloseOthers,
    onCloseToRight,
    onCloseAll,
  }: Props = $props();

  let dragIdx: number | null = $state(null);
  let dragTabId: string | null = $state(null);
  let menuOpen = $state(false);
  let menuX = $state(0);
  let menuY = $state(0);
  let menuTab = $state<Tab | null>(null);
  let menuTabIndex = $state(-1);
  let menuEl = $state<HTMLDivElement | null>(null);
  let paneDropTabId = $state<string | null>(null);
  let tabListOpen = $state(false);

  onMount(() => subscribePaneDragHit(() => {
    const hit = getPaneDragHit();
    paneDropTabId = hit?.kind === 'tab' ? hit.tabId : null;
  }));

  function iconFor(kind: string) {
    if (kind === 'Ssh') return Server;
    if (kind === 'Serial') return Usb;
    return TerminalIcon;
  }

  async function closeTab(tab: Tab, ev?: Event) {
    ev?.stopPropagation();
    const ws = getWindowSettings();
    if (ws.confirmCloseWithMultipleTabs !== false && tab.panes.length > 1) {
      if (!(await appConfirm(i18n.t('tabbar.closeMultiPaneConfirm', { count: tab.panes.length })))) return;
    }
    if (!tabs.tabs.some((t) => t.id === tab.id)) return;
    onCloseTab?.(tab);
  }

  async function showTabMenu(tab: Tab, index: number, ev: MouseEvent) {
    ev.preventDefault();
    ev.stopPropagation();
    activateTab(tab.id);
    menuTab = tab;
    menuTabIndex = index;
    const anchor = ev.currentTarget instanceof HTMLElement ? ev.currentTarget.getBoundingClientRect() : null;
    menuX = anchor ? Math.round(anchor.left) : ev.clientX;
    menuY = anchor ? Math.round(anchor.bottom + 2) : ev.clientY;
    menuOpen = true;
    await tick();
    const clamped = clampMenuToViewport(menuX, menuY, menuEl);
    menuX = clamped.x;
    menuY = clamped.y;
  }

  function closeMenu() {
    menuOpen = false;
    menuTab = null;
    menuTabIndex = -1;
    tabListOpen = false;
  }

  function toggleTabList(ev: MouseEvent) {
    ev.stopPropagation();
    menuOpen = false;
    tabListOpen = !tabListOpen;
  }

  function onTabHover(tab: Tab) {
    if (getWindowSettings().focusFollowsMouse) {
      tabs.activate(tab.id);
      requestAnimationFrame(() => dispatchFocusPane(tab.activePaneId));
    }
  }

  function onTabListKeydown(ev: KeyboardEvent) {
    if (ev.key === 'Escape' && tabListOpen) {
      ev.preventDefault();
      ev.stopPropagation();
      tabListOpen = false;
    }
  }

  async function splitActive(direction: 'row' | 'col', ev: Event) {
    ev.stopPropagation();
    onSplit?.(direction);
  }

  function onDragStart(idx: number, tabId: string, ev: DragEvent) {
    dragIdx = idx;
    dragTabId = tabId;
    if (ev.dataTransfer) {
      ev.dataTransfer.effectAllowed = 'move';
      ev.dataTransfer.setData('text/plain', tabId);
    }
  }
  function onDragOver(ev: DragEvent) {
    ev.preventDefault();
    if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'move';
  }

  function canShiftMerge(sourceId: string | null, targetId: string, ev: DragEvent): boolean {
    if (!ev.shiftKey || !sourceId || sourceId === targetId) return false;
    const src = tabs.tabs.find((t) => t.id === sourceId);
    const dst = tabs.tabs.find((t) => t.id === targetId);
    return src?.kind === 'terminal' && dst?.kind === 'terminal';
  }

  function onTabDragOver(tabId: string, idx: number, ev: DragEvent) {
    if (isPaneDragActive()) {
      ev.preventDefault();
      ev.stopPropagation();
      if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'move';
      paneDropTabId = tabId;
      return;
    }
    if (canShiftMerge(dragTabId, tabId, ev)) {
      ev.preventDefault();
      ev.stopPropagation();
      if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'move';
      paneDropTabId = tabId;
      return;
    }
    paneDropTabId = null;
    onDragOver(ev);
  }

  function onDrop(idx: number, tabId: string, ev: DragEvent) {
    const panePayload = readPaneDragData(ev);
    if (panePayload) {
      ev.preventDefault();
      ev.stopPropagation();
      paneDropTabId = null;
      dragIdx = null;
      dragTabId = null;
      endPaneDrag();
      tabs.mergePaneIntoTab(panePayload.tabId, panePayload.paneId, tabId);
      activateTab(tabId);
      return;
    }
    ev.preventDefault();
    if (canShiftMerge(dragTabId, tabId, ev)) {
      const srcId = dragTabId!;
      dragIdx = null;
      dragTabId = null;
      paneDropTabId = null;
      if (tabs.mergeTabIntoTab(srcId, tabId)) activateTab(tabId);
      return;
    }
    if (dragIdx != null) tabs.move(dragIdx, idx);
    dragIdx = null;
    dragTabId = null;
    paneDropTabId = null;
  }

  function activateTab(tabId: string) {
    tabs.activate(tabId);
    const tab = tabs.tabs.find((candidate) => candidate.id === tabId);
    requestAnimationFrame(() => {
      if (!isOverlayBlockingInput()) dispatchFocusPane(tab?.activePaneId);
    });
  }

  async function renameTab(tab: Tab) {
    const value = await appPrompt(i18n.t('tabbar.renameTabPrompt'), {
      defaultValue: tabs.displayTitle(tab),
      placeholder: i18n.t('tabbar.renameTabPlaceholder'),
      confirmLabel: i18n.t('common.save'),
    });
    if (value === null) return;
    tabs.setCustomTitle(tab.id, value);
  }

  function resetTabTitle(tab: Tab) {
    tabs.clearCustomTitle(tab.id);
  }
</script>

<svelte:window onclick={closeMenu} onkeydown={onTabListKeydown} />

<div data-aerotab-context-menu="" class="tabbar-shell flex items-stretch gap-1 px-2 pt-2 select-none">
  <div class="tab-strip flex items-stretch gap-1 min-w-0 overflow-x-auto" role="tablist" aria-label={i18n.t('tabbar.tabList')}>
  {#each tabs.tabs as tab, i (tab.id)}
    {@const tabChromeRev = tabs.revision}
    {@const first = tabs.firstPane(tab)}
    {@const Icon = tab.kind === 'transfer' ? ArrowLeftRight : iconFor(first ? first.kind : 'Local')}
    {@const isActive = tabs.activeId === tab.id}
    <div
      role="tab"
      aria-selected={isActive}
      tabindex="0"
      data-tab-drop={tab.id}
      draggable="true"
      ondragstart={(e) => onDragStart(i, tab.id, e)}
      ondragenter={(e) => onTabDragOver(tab.id, i, e)}
      ondragover={(e) => onTabDragOver(tab.id, i, e)}
      ondrop={(e) => onDrop(i, tab.id, e)}
      ondragend={() => {
        dragIdx = null;
        dragTabId = null;
        paneDropTabId = null;
        endPaneDrag();
      }}
      class:ring-1={paneDropTabId === tab.id}
      class:ring-[var(--color-accent-text)]={paneDropTabId === tab.id}
      onpointerdown={(e) => {
        if (e.button === 0) activateTab(tab.id);
      }}
      oncontextmenu={(e) => showTabMenu(tab, i, e)}
      ondblclick={(e) => { e.stopPropagation(); void renameTab(tab); }}
      onpointerenter={() => onTabHover(tab)}
      onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') activateTab(tab.id); }}
      class="tab-shell group flex items-center gap-2 px-3 py-1.5 rounded-t-md cursor-pointer text-[12.5px] border-t border-l border-r
             {isActive
               ? 'bg-[var(--color-bg)] border-[var(--color-border-soft)] text-[var(--color-fg)]'
               : 'bg-transparent border-transparent text-[var(--color-fg-muted)] hover:text-[var(--color-fg)] hover:bg-[var(--color-surface-hover)]'}
             {dragIdx === i ? 'opacity-60 ring-1 ring-[var(--color-accent-text)]' : ''}"
    >
      <Icon size={13} class={isActive ? 'text-[var(--color-accent-text)]' : ''} />
      <span class="truncate max-w-[180px]" title={tabs.displayTitle(tab)}>{tabs.displayTitle(tab)}</span>
      {#if tab.kind !== 'transfer' && tab.panes.length > 1}
        <span class="text-[12px] px-1 rounded bg-[var(--color-panel-2)] text-[var(--color-fg-muted)]">
          {tab.panes.length}
        </span>
      {/if}
      {#if !isActive && tab.kind !== 'transfer'}
        {@const act = tabs.tabActivity(tab)}
        {#if act === 'bell'}
          <span class="w-1.5 h-1.5 rounded-full bg-[var(--color-danger)] animate-pulse" title={i18n.t('tabbar.bell')}></span>
        {:else if act === 'output'}
          <span class="w-1.5 h-1.5 rounded-full bg-[var(--color-accent-text)]" title={i18n.t('tabbar.newOutput')}></span>
        {/if}
      {/if}
      <button
        type="button"
        title={tab.kind === 'transfer' ? i18n.t('tabbar.closeTransferTab') : i18n.t('tabbar.closeTab')}
        aria-label={tab.kind === 'transfer' ? i18n.t('tabbar.closeTransferTab') : i18n.t('tabbar.closeTab')}
        class="tab-close-btn opacity-55 group-hover:opacity-100 group-focus-within:opacity-100 hover:text-[var(--color-danger)] -mr-1 p-0.5"
        onclick={(e) => closeTab(tab, e)}
      >
        <X size={12} />
      </button>
    </div>
  {/each}
  </div>
  {#if tabs.tabs.length === 0}
    <div class="text-[var(--color-fg-muted)] px-3 py-1.5 text-[12px] italic shrink-0">
      {i18n.t('tabbar.noOpenSessions')}
    </div>
  {/if}
  <button type="button" title={i18n.t('tabbar.newTab')} aria-label={i18n.t('tabbar.newTab')}
          class="tab-new-button btn-ghost p-1 shrink-0" onclick={() => onAddTab?.()}>
    <Plus size={14} />
  </button>
  <button type="button" title={i18n.t('tabbar.newTransfer')} aria-label={i18n.t('tabbar.newTransfer')}
          class="tab-new-button btn-ghost p-1 shrink-0" onclick={() => onAddTransferTab?.()}>
    <ArrowLeftRight size={14} />
  </button>
  {#if tabs.tabs.length > 0}
    <div class="tab-actions ml-auto flex items-center gap-1 pr-1 shrink-0">
      <button type="button" title={i18n.t('tabbar.tabList')} aria-label={i18n.t('tabbar.tabList')}
              class="btn-ghost p-1" onclick={toggleTabList}>
        <ListTree size={14} />
      </button>
      <button type="button" title={i18n.t('action.splitLeft')} aria-label={i18n.t('action.splitLeft')}
              class="btn-ghost p-1" onclick={(e) => { e.stopPropagation(); onSplitLeft?.(); }}>
        <PanelLeft size={14} />
      </button>
      <button type="button" title={i18n.t('tabbar.splitRight')} aria-label={i18n.t('tabbar.splitRight')}
              class="btn-ghost p-1" onclick={(e) => splitActive('row', e)}>
        <Columns2 size={14} />
      </button>
      <button type="button" title={i18n.t('action.splitUp')} aria-label={i18n.t('action.splitUp')}
              class="btn-ghost p-1" onclick={(e) => { e.stopPropagation(); onSplitUp?.(); }}>
        <PanelTop size={14} />
      </button>
      <button type="button" title={i18n.t('tabbar.splitDown')} aria-label={i18n.t('tabbar.splitDown')}
              class="btn-ghost p-1" onclick={(e) => splitActive('col', e)}>
        <Rows2 size={14} />
      </button>
      <button type="button" title={i18n.t('tabbar.openSftpCurrent')} aria-label={i18n.t('tabbar.openSftpCurrent')}
              class="btn-ghost p-1" onclick={() => onOpenSftp?.()}>
        <FolderOpen size={14} />
      </button>
    </div>
  {/if}
</div>

{#if tabListOpen}
  <div
    role="presentation"
    data-aerotab-menu-open=""
    class="fixed inset-0 z-[calc(var(--z-menu)-1)] bg-black/20"
    onclick={() => { tabListOpen = false; }}
  ></div>
  <div
    use:workspaceMenu={closeMenu}
    data-aerotab-tab-list=""
    data-aerotab-context-menu=""
    data-aerotab-menu-open=""
    class="panel fixed right-2 top-10 w-[min(360px,calc(100vw-16px))] max-h-[min(520px,calc(100vh-64px))] overflow-y-auto py-1 text-[12px]"
    style="z-index: var(--z-menu);"
    role="menu"
  >
    <div class="px-3 py-1.5 text-[12px] uppercase tracking-wide text-[var(--color-fg-muted)]">
      {i18n.t('tabbar.tabListCount', { count: tabs.tabs.length })}
    </div>
    {#each tabs.tabs as tab, i (tab.id)}
      {@const first = tabs.firstPane(tab)}
      {@const Icon = tab.kind === 'transfer' ? ArrowLeftRight : iconFor(first ? first.kind : 'Local')}
      {@const isActive = tabs.activeId === tab.id}
      {@const act = tabs.tabActivity(tab)}
      <button
        type="button"
        role="menuitem"
        class="ctx-item w-full gap-2 {isActive ? 'text-[var(--color-accent-text)] bg-[var(--color-panel-2)]' : ''}"
        onclick={() => { tabListOpen = false; activateTab(tab.id); }}
      >
        <Icon size={13} class="shrink-0" />
        <span class="min-w-0 flex-1 truncate text-left">{i + 1}. {tabs.displayTitle(tab)}</span>
        {#if tab.panes.length > 1}
          <span class="shrink-0 text-[12px] text-[var(--color-fg-muted)]">{tab.panes.length}</span>
        {/if}
        {#if act === 'bell'}
          <span class="shrink-0 w-1.5 h-1.5 rounded-full bg-[var(--color-danger)]"></span>
        {:else if act === 'output'}
          <span class="shrink-0 w-1.5 h-1.5 rounded-full bg-[var(--color-accent-text)]"></span>
        {/if}
      </button>
    {/each}
  </div>
{/if}

{#if menuOpen && menuTab}
  <div
    bind:this={menuEl}
    use:workspaceMenu={closeMenu}
    data-aerotab-context-menu=""
    data-aerotab-menu-open=""
    class="panel fixed min-w-[180px] p-1 text-[length:var(--text-compact)]"
    style="left: {menuX}px; top: {menuY}px; z-index: var(--z-menu);"
    role="menu"
  >
    <button type="button" class="ctx-item" role="menuitem"
            onclick={() => { const t = menuTab!; closeMenu(); void renameTab(t); }}>
      <Pencil size={15} /> {i18n.t('tabbar.renameTab')}
    </button>
    {#if menuTab.customTitle?.trim()}
      <button type="button" class="ctx-item" role="menuitem"
              onclick={() => { const t = menuTab!; closeMenu(); resetTabTitle(t); }}>
        <RotateCcw size={15} /> {i18n.t('tabbar.resetTabTitle')}
      </button>
    {/if}
    <div class="my-1 border-t border-[var(--color-border-soft)]"></div>
    <button type="button" class="ctx-item" role="menuitem"
            onclick={() => { const t = menuTab!; closeMenu(); void closeTab(t); }}>
      <X size={15} /> {menuTab.kind === 'transfer' ? i18n.t('tabbar.closeTransferTab') : i18n.t('tabbar.closeTab')}
    </button>
    <button type="button" class="ctx-item" role="menuitem"
            onclick={() => { const id = menuTab!.id; closeMenu(); onCloseOthers?.(id); }}>
      <XCircle size={15} /> {i18n.t('tabbar.closeOthers')}
    </button>
    <button type="button" class="ctx-item" role="menuitem"
            onclick={() => { const idx = menuTabIndex; closeMenu(); onCloseToRight?.(idx); }}
            disabled={menuTabIndex >= tabs.tabs.length - 1}>
      <PanelLeft size={15} /> {i18n.t('tabbar.closeToRight')}
    </button>
    <button type="button" class="ctx-item" role="menuitem"
            onclick={() => { closeMenu(); onCloseAll?.(); }}>
      <XCircle size={15} /> {i18n.t('tabbar.closeAll')}
    </button>
    {#if menuTab.kind === 'terminal'}
      <div class="my-1 border-t border-[var(--color-border-soft)]"></div>
      <button type="button" class="ctx-item" role="menuitem"
              onclick={() => { const t = menuTab!; closeMenu(); onDuplicateTab?.(t); }}>
        <Copy size={15} /> {i18n.t('tabbar.duplicateTab')}
      </button>
      <button type="button" class="ctx-item" role="menuitem"
              onclick={() => { const t = menuTab!; closeMenu(); activateTab(t.id); onOpenSftp?.(); }}
              disabled={!menuTab.panes.some((p) => p.kind === 'Ssh' || p.profileId || p.sshProfile)}>
        <FolderOpen size={15} /> {i18n.t('tabbar.openSftpTab')}
      </button>
      {@const mergeTargets = tabs.tabs.filter((t) => t.kind === 'terminal' && t.id !== menuTab!.id)}
      {#if mergeTargets.length > 0}
        <div class="my-1 border-t border-[var(--color-border-soft)]"></div>
        <div class="px-2.5 py-1 text-[11px] font-medium text-[var(--color-fg-muted)]">
          {i18n.t('tabbar.mergeIntoTab')}
        </div>
        <div class="max-h-40 overflow-y-auto">
          {#each mergeTargets as target (target.id)}
            <button
              type="button"
              class="ctx-item"
              role="menuitem"
              onclick={() => {
                const srcId = menuTab!.id;
                const dstId = target.id;
                closeMenu();
                if (tabs.mergeTabIntoTab(srcId, dstId)) activateTab(dstId);
              }}
            >
              <Columns2 size={14} />
              <span class="truncate max-w-[180px]">{tabs.displayTitle(target)}</span>
            </button>
          {/each}
        </div>
      {/if}
    {/if}
  </div>
{/if}


<style>
  .tabbar-shell {
    min-width: 0;
    gap: 4px;
    padding: 5px 8px 0;
    background: var(--color-panel);
    border-bottom: 1px solid var(--color-border-soft);
    font-size: var(--text-compact);
  }
  .tab-strip {
    scrollbar-width: thin;
  }
  .tab-actions {
    position: sticky;
    right: 0;
    margin-bottom: 4px;
    padding-left: 6px;
    border-left: 1px solid var(--color-border-soft);
    background: var(--color-panel);
  }
  .tab-shell {
    position: relative;
    flex: 0 1 auto;
    min-width: 108px;
    min-height: 32px;
    max-width: 240px;
    font-size: var(--text-compact);
    font-weight: 500;
    border-radius: var(--radius-sm) var(--radius-sm) 0 0;
    transition:
      background-color var(--duration-fast) ease,
      color var(--duration-fast) ease,
      border-color var(--duration-fast) ease;
  }
  .tab-shell[aria-selected='true'] {
    background: var(--color-bg);
    color: var(--color-fg);
    border-color: var(--color-border-soft);
    border-bottom-color: var(--color-bg);
    box-shadow: inset 0 2px 0 var(--color-accent-text);
  }
  .tab-shell > span:not(.truncate) {
    font-size: var(--text-meta);
  }
  .tab-shell > button {
    min-width: 22px;
    min-height: 22px;
    display: inline-grid;
    place-items: center;
    border-radius: var(--radius-xs);
  }
  .tab-shell > button:hover {
    background: var(--color-surface-hover);
  }
  .tab-new-button {
    align-self: center;
    margin-bottom: 3px;
  }
  .tab-new-button,
  .tab-actions button {
    min-width: 28px;
    min-height: 28px;
    padding: 4px;
  }
  @media (hover: none) {
    .tab-close-btn {
      opacity: 1;
    }
  }
  :global(.workspace-menu) {
    padding: 4px;
    max-height: calc(100vh - 16px);
    max-height: calc(100dvh - 16px);
    overflow-y: auto;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
    background: var(--color-surface-raised);
    color: var(--color-fg);
    font-size: var(--text-compact);
    line-height: 1.45;
    box-shadow: var(--shadow-panel);
  }
  :global(.workspace-menu button) {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-height: 30px;
    padding: 5px 9px;
    border-radius: var(--radius-xs);
    text-align: left;
    font-size: inherit;
    transition: background-color var(--duration-fast) ease, color var(--duration-fast) ease;
  }
  :global(.workspace-menu button:hover:not(:disabled)),
  :global(.workspace-menu button:focus-visible) {
    background: var(--color-surface-hover);
  }
  :global(.workspace-menu button:focus-visible) {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: -2px;
  }
  :global(.workspace-menu button:disabled) {
    opacity: 0.5;
    cursor: not-allowed;
  }
  :global(.workspace-menu svg) {
    flex-shrink: 0;
  }
  :global(.workspace-menu kbd) {
    margin-left: auto;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }
  .tab-shell:focus-visible,
  .tabbar-shell button:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: -2px;
  }
  @media (max-width: 900px) {
    .tab-actions {
      gap: 0;
      padding-left: 4px;
    }
    .tab-actions button {
      min-width: 26px;
    }
    .tab-shell {
      min-width: 96px;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .tab-shell {
      transition: none;
    }
  }
</style>
