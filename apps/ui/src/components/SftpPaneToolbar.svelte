<script lang="ts">
  import { tick } from 'svelte';
  import {
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ChevronDown,
    ChevronRight,
    Copy,
    FilePlus,
    Folder,
    FolderPlus,
    FolderUp,
    History,
    Link2,
    Pin,
    RefreshCw,
    Search,
    Shield,
    SquareTerminal,
    Upload,
    X,
  } from '@lucide/svelte';
  import { i18n } from '../lib/i18n.svelte';
  import { portal } from '../lib/portal';
  import { workspaceMenu } from '../lib/workspaceMenu';
  import { clampMenuToViewport } from '../lib/contextMenuPosition';
  import SftpContextMenu, { type SftpMenuItem } from './SftpContextMenu.svelte';

  interface Breadcrumb {
    label: string;
    path: string;
  }

  interface Props {
    cwd: string;
    displayPath?: string;
    breadcrumbs: Breadcrumb[];
    canBack: boolean;
    canForward: boolean;
    loading: boolean;
    pinned: boolean;
    pinnedPaths: string[];
    recentPaths: string[];
    filterOpen: boolean;
    filterQuery: string;
    isRemote?: boolean;
    sudoMode?: boolean;
    canOpenTerminal?: boolean;
    canOpenNewTab?: boolean;
    canCreateFile?: boolean;
    showUploads?: boolean;
    onBack: () => void;
    onForward: () => void;
    onGoUp: () => void;
    onNavigate: (path: string) => void;
    onRefresh: () => void;
    onTogglePin?: () => void;
    onToggleFilter: () => void;
    onFilterChange: (query: string) => void;
    onOpenTerminal?: () => void;
    onOpenNewTab?: () => void;
    onToggleSudo?: () => void;
    onCopyFullPath: () => void;
    onCopyName: () => void;
    onNewFile: () => void;
    onNewDir: () => void;
    onNewSymlink?: () => void;
    onUploadFile?: () => void;
    onUploadFolder?: () => void;
  }

  let {
    cwd,
    displayPath,
    breadcrumbs,
    canBack,
    canForward,
    loading,
    pinned,
    pinnedPaths,
    recentPaths,
    filterOpen,
    filterQuery,
    isRemote = false,
    sudoMode = false,
    canOpenTerminal = false,
    canOpenNewTab = false,
    canCreateFile = true,
    showUploads = false,
    onBack,
    onForward,
    onGoUp,
    onNavigate,
    onRefresh,
    onTogglePin,
    onToggleFilter,
    onFilterChange,
    onOpenTerminal,
    onOpenNewTab,
    onToggleSudo,
    onCopyFullPath,
    onCopyName,
    onNewFile,
    onNewDir,
    onNewSymlink,
    onUploadFile,
    onUploadFolder,
  }: Props = $props();

  let editingPath = $state(false);
  let pathDraft = $state('');
  let pathInputEl = $state<HTMLInputElement | null>(null);
  let filterInputEl = $state<HTMLInputElement | null>(null);

  let historyOpen = $state(false);
  let historyBtnEl = $state<HTMLButtonElement | null>(null);
  let historyMenuEl = $state<HTMLDivElement | null>(null);
  let historyX = $state(0);
  let historyY = $state(0);

  let dirMenuOpen = $state(false);
  let dirMenuBtnEl = $state<HTMLButtonElement | null>(null);
  let dirMenuX = $state(0);
  let dirMenuY = $state(0);

  export async function startPathEdit() {
    pathDraft = cwd === '__drives__' ? '' : cwd;
    editingPath = true;
    await tick();
    pathInputEl?.focus();
    pathInputEl?.select();
  }

  export async function focusFilter() {
    if (!filterOpen) onToggleFilter();
    await tick();
    filterInputEl?.focus();
    filterInputEl?.select();
  }

  function restorePaneFocus(fromEl: HTMLElement | null) {
    fromEl?.closest<HTMLElement>('[role="listbox"][tabindex]')?.focus({ preventScroll: true });
  }

  function commitPathEdit() {
    const next = pathDraft.trim();
    editingPath = false;
    if (!next || next === cwd) return;
    onNavigate(next);
  }

  async function toggleHistoryMenu() {
    if (historyOpen) {
      historyOpen = false;
      return;
    }
    const rect = historyBtnEl?.getBoundingClientRect();
    historyX = rect ? Math.round(rect.left) : 16;
    historyY = rect ? Math.round(rect.bottom + 4) : 48;
    historyOpen = true;
    await tick();
    const clamped = clampMenuToViewport(historyX, historyY, historyMenuEl);
    historyX = clamped.x;
    historyY = clamped.y;
  }

  function openDirMenu() {
    const rect = dirMenuBtnEl?.getBoundingClientRect();
    dirMenuX = rect ? Math.round(rect.left) : 16;
    dirMenuY = rect ? Math.round(rect.bottom + 4) : 48;
    dirMenuOpen = true;
  }

  const dirMenuItems = $derived.by((): SftpMenuItem[] => {
    const list: SftpMenuItem[] = [];
    if (canOpenNewTab && onOpenNewTab) {
      list.push({
        kind: 'action',
        id: 'dir-new-tab',
        label: i18n.t('sftp.openInNewTab'),
        icon: Folder,
        shortcut: 'Shift+Enter',
        onSelect: () => onOpenNewTab?.(),
      });
    }
    if (canOpenTerminal && onOpenTerminal) {
      list.push({
        kind: 'action',
        id: 'dir-terminal',
        label: i18n.t('sftp.openInTerminal'),
        icon: SquareTerminal,
        shortcut: 'Ctrl+T',
        onSelect: () => onOpenTerminal?.(),
      });
    }
    if (isRemote && onToggleSudo) {
      list.push({
        kind: 'action',
        id: 'dir-sudo',
        label: sudoMode ? i18n.t('sftp.exitRoot') : i18n.t('sftp.openAsRoot'),
        icon: Shield,
        shortcut: 'Shift+R',
        checked: sudoMode,
        onSelect: () => onToggleSudo?.(),
      });
    }
    if (list.length > 0) list.push({ kind: 'separator', id: 'dir-sep-1' });
    list.push({
      kind: 'submenu',
      id: 'dir-copy-loc',
      label: i18n.t('sftp.copyLocation'),
      icon: Copy,
      items: [
        {
          kind: 'action',
          id: 'dir-copy-full',
          label: displayPath || cwd || '/',
          shortcut: 'Ctrl+Alt+C',
          onSelect: onCopyFullPath,
        },
        {
          kind: 'action',
          id: 'dir-copy-name',
          label: i18n.t('sftp.copyName'),
          shortcut: 'Ctrl+Shift+C',
          onSelect: onCopyName,
        },
      ],
    });
    if (canCreateFile) {
      const newChildren: SftpMenuItem[] = [
        {
          kind: 'action',
          id: 'dir-new-file',
          label: i18n.t('sftp.newFile'),
          icon: FilePlus,
          onSelect: onNewFile,
        },
        {
          kind: 'action',
          id: 'dir-new-folder',
          label: i18n.t('sftp.newFolder'),
          icon: FolderPlus,
          onSelect: onNewDir,
        },
      ];
      if (isRemote && onNewSymlink) {
        newChildren.push({
          kind: 'action',
          id: 'dir-new-symlink',
          label: i18n.t('sftp.newSymlink'),
          icon: Link2,
          onSelect: () => onNewSymlink?.(),
        });
      }
      list.push({
        kind: 'submenu',
        id: 'dir-new',
        label: i18n.t('sftp.newMenu'),
        icon: FolderPlus,
        items: newChildren,
      });
    }
    if (showUploads && (onUploadFile || onUploadFolder)) {
      list.push({ kind: 'separator', id: 'dir-sep-2' });
      if (onUploadFile) {
        list.push({
          kind: 'action',
          id: 'dir-upload-file',
          label: i18n.t('common.upload'),
          icon: Upload,
          onSelect: () => onUploadFile?.(),
        });
      }
      if (onUploadFolder) {
        list.push({
          kind: 'action',
          id: 'dir-upload-folder',
          label: i18n.t('common.uploadFolder'),
          icon: FolderUp,
          onSelect: () => onUploadFolder?.(),
        });
      }
    }
    return list;
  });
</script>

<div class="sftp-toolbar-wrap">
  <div class="sftp-toolbar">
    <div class="tb-pill">
      <button
        type="button"
        class="tb-btn"
        disabled={!canBack || loading}
        onclick={onBack}
        title={i18n.t('sftp.back')}
        aria-label={i18n.t('sftp.back')}
      >
        <ArrowLeft size={13} />
      </button>
      <button
        type="button"
        class="tb-btn"
        disabled={!canForward || loading}
        onclick={onForward}
        title={i18n.t('sftp.forward')}
        aria-label={i18n.t('sftp.forward')}
      >
        <ArrowRight size={13} />
      </button>
      <button
        type="button"
        class="tb-btn"
        disabled={loading}
        onclick={onGoUp}
        title={i18n.t('common.up')}
        aria-label={i18n.t('common.up')}
      >
        <ArrowUp size={13} />
      </button>
    </div>

    <div class="tb-path-box" title={displayPath ?? cwd}>
      {#if editingPath}
        <input
          bind:this={pathInputEl}
          class="tb-path-input"
          type="text"
          bind:value={pathDraft}
          aria-label={i18n.t('sftp.pathInput')}
          onkeydown={(ev) => {
            ev.stopPropagation();
            if (ev.key === 'Enter') {
              ev.preventDefault();
              const pane = ev.currentTarget.closest<HTMLElement>('[role="listbox"][tabindex]');
              commitPathEdit();
              pane?.focus({ preventScroll: true });
            } else if (ev.key === 'Escape') {
              ev.preventDefault();
              const el = ev.currentTarget;
              editingPath = false;
              restorePaneFocus(el);
            }
          }}
          onblur={() => { editingPath = false; }}
        />
      {:else}
        <div
          class="tb-crumbs"
          role="presentation"
          onclick={(ev) => {
            if (ev.target === ev.currentTarget) void startPathEdit();
          }}
        >
          {#each breadcrumbs as bc, i (bc.path)}
            {#if i > 0}<ChevronRight size={11} class="tb-crumb-sep" />{/if}
            <button
              type="button"
              class="tb-crumb"
              onclick={() => onNavigate(bc.path)}
              ondblclick={() => { void startPathEdit(); }}
            >
              {bc.label}
            </button>
          {/each}
          <button
            type="button"
            class="tb-crumb-edit-hit"
            aria-label={i18n.t('sftp.editPath')}
            onclick={() => { void startPathEdit(); }}
          ></button>
        </div>
      {/if}
      <button
        bind:this={historyBtnEl}
        type="button"
        class="tb-btn tb-history-btn"
        title={i18n.t('sftp.historyAndPins')}
        aria-label={i18n.t('sftp.historyAndPins')}
        aria-expanded={historyOpen}
        onclick={() => { void toggleHistoryMenu(); }}
      >
        <History size={13} />
      </button>
    </div>

    <div class="tb-pill">
      <button
        type="button"
        class="tb-btn"
        class:active={filterOpen || Boolean(filterQuery)}
        onclick={() => {
          if (filterOpen && !filterQuery) onToggleFilter();
          else void focusFilter();
        }}
        title={`${i18n.t('sftp.filter')} (Ctrl+F)`}
        aria-label={i18n.t('sftp.filter')}
        aria-pressed={filterOpen || Boolean(filterQuery)}
      >
        <Search size={13} />
      </button>
      {#if onTogglePin}
        <button
          type="button"
          class="tb-btn"
          class:active={pinned}
          onclick={onTogglePin}
          title={pinned ? i18n.t('sftp.unpinDir') : i18n.t('sftp.pinDir')}
          aria-label={pinned ? i18n.t('sftp.unpinDir') : i18n.t('sftp.pinDir')}
          aria-pressed={pinned}
        >
          <Pin size={13} />
        </button>
      {/if}
      <button
        type="button"
        class="tb-btn"
        onclick={onRefresh}
        title={`${i18n.t('common.refresh')} (F5)`}
        aria-label={i18n.t('common.refresh')}
      >
        <RefreshCw size={13} class={loading ? 'animate-spin' : ''} />
      </button>
      {#if canOpenTerminal && onOpenTerminal}
        <button
          type="button"
          class="tb-btn"
          onclick={onOpenTerminal}
          title={`${i18n.t('sftp.openInTerminal')} (Ctrl+T)`}
          aria-label={i18n.t('sftp.openInTerminal')}
        >
          <SquareTerminal size={13} />
        </button>
      {/if}
      <button
        bind:this={dirMenuBtnEl}
        type="button"
        class="tb-btn tb-dir-btn"
        onclick={openDirMenu}
        title={i18n.t('sftp.directoryActions')}
        aria-label={i18n.t('sftp.directoryActions')}
        aria-expanded={dirMenuOpen}
      >
        <Folder size={13} />
        <ChevronDown size={11} />
      </button>
    </div>
  </div>

  {#if filterOpen || filterQuery}
    <div class="sftp-filter-bar">
      <Search size={12} class="text-[var(--color-fg-muted)] shrink-0" />
      <input
        bind:this={filterInputEl}
        type="text"
        class="sftp-filter-input"
        value={filterQuery}
        placeholder={i18n.t('sftp.filterPlaceholder')}
        aria-label={i18n.t('sftp.filterPlaceholder')}
        oninput={(ev) => onFilterChange(ev.currentTarget.value)}
        onkeydown={(ev) => {
          ev.stopPropagation();
          if (ev.key === 'Escape') {
            ev.preventDefault();
            const el = ev.currentTarget;
            onFilterChange('');
            if (filterOpen) onToggleFilter();
            restorePaneFocus(el);
          }
        }}
      />
      {#if filterQuery}
        <button
          type="button"
          class="tb-btn"
          aria-label={i18n.t('common.clear')}
          onclick={() => onFilterChange('')}
        >
          <X size={12} />
        </button>
      {/if}
    </div>
  {/if}
</div>

{#if historyOpen}
  <div use:portal class="contents">
    <div
      role="presentation"
      data-aerotab-menu-open=""
      class="fixed inset-0 z-[118]"
      onmousedown={() => { historyOpen = false; }}
    ></div>
    <div
      bind:this={historyMenuEl}
      use:workspaceMenu={() => { historyOpen = false; }}
      data-aerotab-menu-open=""
      role="menu"
      tabindex="-1"
      class="panel sftp-history-menu fixed z-[119] min-w-[240px] max-w-[360px] py-1"
      style={`left:${historyX}px;top:${historyY}px;`}
      onmousedown={(ev) => ev.stopPropagation()}
    >
      {#if pinnedPaths.length > 0}
        <div class="hist-head">{i18n.t('sftp.pinnedDirs')}</div>
        {#each pinnedPaths as path (path)}
          <button
            type="button"
            class="hist-item"
            onclick={() => {
              historyOpen = false;
              onNavigate(path);
            }}
          >
            <Pin size={12} class="text-[var(--color-accent)] shrink-0" />
            <span class="truncate font-mono">{path}</span>
          </button>
        {/each}
      {/if}
      {#if recentPaths.length > 0}
        {#if pinnedPaths.length > 0}<div class="hist-sep" role="separator"></div>{/if}
        <div class="hist-head">{i18n.t('sftp.recentDirs')}</div>
        {#each recentPaths as path (path)}
          <button
            type="button"
            class="hist-item"
            onclick={() => {
              historyOpen = false;
              onNavigate(path);
            }}
          >
            <History size={12} class="text-[var(--color-fg-muted)] shrink-0" />
            <span class="truncate font-mono">{path}</span>
          </button>
        {/each}
      {/if}
      {#if pinnedPaths.length === 0 && recentPaths.length === 0}
        <div class="px-3 py-2 text-[12px] text-[var(--color-fg-muted)]">{i18n.t('sftp.noHistory')}</div>
      {/if}
    </div>
  </div>
{/if}

<SftpContextMenu
  open={dirMenuOpen}
  x={dirMenuX}
  y={dirMenuY}
  items={dirMenuItems}
  isContextMenu={false}
  onClose={() => { dirMenuOpen = false; }}
/>

<style>
  .sftp-toolbar-wrap {
    display: flex;
    flex-direction: column;
    border-bottom: 1px solid var(--color-border-soft);
    background: var(--color-bg-soft);
    flex-shrink: 0;
  }
  .sftp-toolbar {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 6px;
    min-height: 36px;
    min-width: 0;
  }
  .tb-pill {
    display: inline-flex;
    align-items: center;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-panel);
    overflow: hidden;
    flex-shrink: 0;
  }
  .tb-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 2px;
    min-width: 26px;
    height: 26px;
    padding: 0 5px;
    background: transparent;
    border: none;
    color: var(--color-fg-muted);
    cursor: pointer;
    transition: background-color var(--duration-fast) ease, color var(--duration-fast) ease;
  }
  .tb-btn:hover:not(:disabled) {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }
  .tb-btn:disabled {
    opacity: 0.38;
    cursor: default;
  }
  .tb-btn.active {
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
  }
  .tb-btn:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: -2px;
  }
  .tb-dir-btn {
    padding: 0 6px;
  }
  .tb-path-box {
    flex: 1 1 120px;
    min-width: 0;
    height: 28px;
    display: flex;
    align-items: center;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-panel);
    padding: 0 2px 0 6px;
    gap: 4px;
  }
  .tb-path-box:focus-within {
    border-color: var(--color-accent);
  }
  .tb-crumbs {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 2px;
    overflow-x: auto;
    scrollbar-width: none;
    font-family: var(--font-mono);
    font-size: var(--text-meta);
  }
  .tb-crumbs::-webkit-scrollbar {
    display: none;
  }
  .tb-crumb {
    flex-shrink: 0;
    max-width: 160px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    padding: 2px 4px;
    border-radius: var(--radius-xs);
    background: transparent;
    border: none;
    color: var(--color-fg-muted);
    font: inherit;
    cursor: pointer;
  }
  .tb-crumb:hover {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }
  .tb-crumb:last-of-type {
    color: var(--color-fg);
    font-weight: 500;
  }
  .tb-crumb-edit-hit {
    flex: 1 0 18px;
    height: 22px;
    background: transparent;
    border: none;
    cursor: text;
  }
  :global(.tb-crumb-sep) {
    flex-shrink: 0;
    color: var(--color-border);
  }
  .tb-path-input {
    flex: 1;
    min-width: 0;
    height: 22px;
    background: transparent;
    border: none;
    color: var(--color-fg);
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    outline: none;
  }
  .tb-history-btn {
    border-left: 1px solid var(--color-border-soft);
    border-radius: 0;
    height: 26px;
  }
  .sftp-filter-bar {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 8px;
    border-top: 1px solid var(--color-border-soft);
    background: var(--color-panel);
  }
  .sftp-filter-input {
    flex: 1;
    min-width: 0;
    background: transparent;
    border: none;
    color: var(--color-fg);
    font-size: var(--text-compact);
    outline: none;
  }
  .sftp-history-menu {
    background: var(--color-panel);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-sm);
    box-shadow: var(--shadow-lg);
    max-height: 320px;
    overflow-y: auto;
    font-size: var(--text-meta);
  }
  .hist-head {
    padding: 4px 10px 2px;
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--color-fg-subtle);
  }
  .hist-sep {
    height: 1px;
    margin: 4px 6px;
    background: var(--color-border-soft);
  }
  .hist-item {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 10px;
    background: transparent;
    border: none;
    color: var(--color-fg);
    text-align: left;
    cursor: pointer;
  }
  .hist-item:hover,
  .hist-item:focus-visible {
    background: var(--color-surface-selected);
    outline: none;
  }
</style>
