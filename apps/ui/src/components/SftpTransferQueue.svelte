<script lang="ts">
  import {
    CheckCircle2, CircleX, Clock3, Copy, FolderOpen, Loader2, Pause, Play, RotateCw, Trash2, X,
  } from '@lucide/svelte';
  import { i18n } from '../lib/i18n.svelte';
  import { tauriInvoke } from '../lib/rpc';
  import { isDesktopRuntime } from '../lib/webCapabilities';
  import SftpContextMenu, { type SftpMenuItem } from './SftpContextMenu.svelte';

  export type TransferQueueStatus = 'queued' | 'running' | 'pausing' | 'paused' | 'done' | 'error' | 'canceled';

  export interface TransferQueueItem {
    id: string;
    name: string;
    status: TransferQueueStatus;
    percent: number;
    summary: string;
    timeLabel?: string;
    sourcePath?: string;
    destPath?: string;
    localRevealPath?: string;
    kindLabel?: string;
    directionLabel?: string;
    modeLabel?: string;
    routeLabel?: string;
  }

  interface Props {
    variant?: 'compact' | 'full';
    queueView?: 'active' | 'history';
    tasks: TransferQueueItem[];
    selectedIds?: Set<string>;
    showToolbar?: boolean;
    maxHeight?: string;
    onSelectAll?: () => void;
    onInvertSelection?: () => void;
    onClearSelection?: () => void;
    onSetSelection?: (ids: Set<string>) => void;
    onPauseSelected?: () => void;
    onResumeSelected?: () => void;
    onCancelSelected?: () => void;
    onRetrySelected?: () => void;
    onRemoveSelected?: () => void;
    onCancelAll?: () => void;
    onClearFinished?: () => void;
    onClearAll?: () => void;
    onRetryFailed?: () => void;
    onClearHistory?: () => void;
    onToggleSelect?: (id: string) => void;
    onPause?: (id: string) => void;
    onResume?: (id: string) => void;
    onCancel?: (id: string) => void;
    onRetry?: (id: string) => void;
    onDelete?: (id: string) => void;
    onOpenTransferCenter?: () => void;
  }

  let {
    variant = 'compact',
    queueView = 'active',
    tasks,
    selectedIds = new Set<string>(),
    showToolbar = true,
    maxHeight,
    onSelectAll,
    onInvertSelection,
    onClearSelection,
    onSetSelection,
    onPauseSelected,
    onResumeSelected,
    onCancelSelected,
    onRetrySelected,
    onRemoveSelected,
    onCancelAll,
    onClearFinished,
    onClearAll,
    onRetryFailed,
    onClearHistory,
    onToggleSelect,
    onPause,
    onResume,
    onCancel,
    onRetry,
    onDelete,
    onOpenTransferCenter,
  }: Props = $props();

  function statusIcon(status: TransferQueueStatus) {
    if (status === 'queued') return Clock3;
    if (status === 'paused') return Pause;
    if (status === 'running') return Loader2;
    if (status === 'done') return CheckCircle2;
    return CircleX;
  }

  function statusClass(status: TransferQueueStatus): string {
    if (status === 'running') return 'text-[var(--color-accent)] animate-spin';
    if (status === 'paused') return 'text-[var(--color-warning)]';
    if (status === 'done') return 'text-[var(--color-success)]';
    if (status === 'error' || status === 'canceled') return 'text-[var(--color-danger)]';
    return 'text-[var(--color-fg-muted)]';
  }

  const isActive = $derived(queueView === 'active');
  const selectedTasks = $derived(tasks.filter((t) => selectedIds.has(t.id)));
  const hasSelectedPausable = $derived(selectedTasks.some((t) => t.status === 'queued' || t.status === 'running'));
  const hasSelectedResumable = $derived(selectedTasks.some((t) => t.status === 'paused'));
  const hasSelectedCancelable = $derived(
    selectedTasks.some((t) => t.status === 'queued' || t.status === 'running' || t.status === 'paused'),
  );
  const hasSelectedRetryable = $derived(selectedTasks.some((t) => t.status === 'error' || t.status === 'canceled'));

  let lastAnchorId = $state<string | null>(null);
  let menuOpen = $state(false);
  let menuX = $state(0);
  let menuY = $state(0);
  let menuTask = $state<TransferQueueItem | null>(null);

  function closeQueueMenu() {
    menuOpen = false;
    menuTask = null;
  }

  function applySelectionRange(targetId: string, ev: MouseEvent) {
    if (ev.shiftKey && lastAnchorId && onSetSelection) {
      const from = tasks.findIndex((t) => t.id === lastAnchorId);
      const to = tasks.findIndex((t) => t.id === targetId);
      if (from >= 0 && to >= 0) {
        const [start, end] = from < to ? [from, to] : [to, from];
        onSetSelection(new Set(tasks.slice(start, end + 1).map((t) => t.id)));
        return;
      }
    }
    if ((ev.ctrlKey || ev.metaKey || !onSetSelection) && onToggleSelect) {
      onToggleSelect(targetId);
      lastAnchorId = targetId;
      return;
    }
    onSetSelection?.(new Set([targetId]));
    lastAnchorId = targetId;
  }

  function handleRowClick(ev: MouseEvent, id: string) {
    if (!onToggleSelect && !onSetSelection) return;
    const target = ev.target instanceof Element ? ev.target : null;
    if (target?.closest('button, input, a, label')) return;
    applySelectionRange(id, ev);
  }

  function openQueueContextMenu(ev: MouseEvent, task: TransferQueueItem) {
    ev.preventDefault();
    ev.stopPropagation();
    if (!selectedIds.has(task.id)) {
      if (onSetSelection) {
        onSetSelection(new Set([task.id]));
      } else if (onToggleSelect) {
        onToggleSelect(task.id);
      }
      lastAnchorId = task.id;
    }
    menuTask = task;
    menuX = ev.clientX;
    menuY = ev.clientY;
    menuOpen = true;
  }

  const queueMenuItems = $derived.by((): SftpMenuItem[] => {
    const task = menuTask;
    if (!task) return [];
    const selected = selectedTasks.length > 0 && selectedIds.has(task.id) ? selectedTasks : [task];
    const multi = selected.length > 1;
    const list: SftpMenuItem[] = [];

    if (multi) {
      if (hasSelectedPausable && onPauseSelected) {
        list.push({
          kind: 'action',
          id: 'q-pause-selected',
          label: `${i18n.t('transfer.pauseSelected')} (${selected.length})`,
          icon: Pause,
          onSelect: () => onPauseSelected?.(),
        });
      }
      if (hasSelectedResumable && onResumeSelected) {
        list.push({
          kind: 'action',
          id: 'q-resume-selected',
          label: `${i18n.t('transfer.resumeSelected')} (${selected.length})`,
          icon: Play,
          onSelect: () => onResumeSelected?.(),
        });
      }
      if (hasSelectedCancelable && onCancelSelected) {
        list.push({
          kind: 'action',
          id: 'q-cancel-selected',
          label: `${i18n.t('transfer.cancelSelected')} (${selected.length})`,
          icon: X,
          onSelect: () => onCancelSelected?.(),
        });
      }
      if (hasSelectedRetryable && onRetrySelected) {
        list.push({
          kind: 'action',
          id: 'q-retry-selected',
          label: `${i18n.t('transfer.retrySelected')} (${selected.length})`,
          icon: RotateCw,
          onSelect: () => onRetrySelected?.(),
        });
      }
      if (onRemoveSelected) {
        if (list.length > 0) list.push({ kind: 'separator', id: 'q-sep-m' });
        list.push({
          kind: 'action',
          id: 'q-remove-selected',
          label: `${i18n.t('sftp.transferRemoveSelected')} (${selected.length})`,
          icon: Trash2,
          danger: true,
          onSelect: () => onRemoveSelected?.(),
        });
      }
    } else {
      if ((task.status === 'queued' || task.status === 'running') && onPause) {
        list.push({
          kind: 'action',
          id: 'q-pause',
          label: i18n.t('sftp.pauseTransfer'),
          icon: Pause,
          onSelect: () => onPause?.(task.id),
        });
      }
      if (task.status === 'paused' && onResume) {
        list.push({
          kind: 'action',
          id: 'q-resume',
          label: i18n.t('sftp.resumeTransfer'),
          icon: Play,
          onSelect: () => onResume?.(task.id),
        });
      }
      if ((task.status === 'queued' || task.status === 'running' || task.status === 'paused') && onCancel) {
        list.push({
          kind: 'action',
          id: 'q-cancel',
          label: i18n.t('sftp.cancelTransfer'),
          icon: X,
          onSelect: () => onCancel?.(task.id),
        });
      }
      if ((task.status === 'error' || task.status === 'canceled') && onRetry) {
        list.push({
          kind: 'action',
          id: 'q-retry',
          label: i18n.t('transfer.resumeContinue'),
          icon: RotateCw,
          onSelect: () => onRetry?.(task.id),
        });
      }
      if (task.localRevealPath && isDesktopRuntime()) {
        if (list.length > 0) list.push({ kind: 'separator', id: 'q-sep-nav' });
        list.push({
          kind: 'action',
          id: 'q-reveal',
          label: i18n.t('transfer.revealLocal'),
          icon: FolderOpen,
          onSelect: () => { void tauriInvoke('local_reveal_path', { path: task.localRevealPath }); },
        });
      }
      if (task.sourcePath || task.destPath) {
        list.push({
          kind: 'submenu',
          id: 'q-copy',
          label: i18n.t('sftp.copyLocation'),
          icon: Copy,
          items: [
            ...(task.sourcePath
              ? [{
                  kind: 'action' as const,
                  id: 'q-copy-src',
                  label: i18n.t('transfer.copySourcePath'),
                  onSelect: () => { void navigator.clipboard?.writeText(task.sourcePath!); },
                }]
              : []),
            ...(task.destPath
              ? [{
                  kind: 'action' as const,
                  id: 'q-copy-dst',
                  label: i18n.t('transfer.copyDestPath'),
                  onSelect: () => { void navigator.clipboard?.writeText(task.destPath!); },
                }]
              : []),
          ],
        });
      }
      if (onDelete) {
        if (list.length > 0) list.push({ kind: 'separator', id: 'q-sep-del' });
        list.push({
          kind: 'action',
          id: 'q-delete',
          label: i18n.t('common.delete'),
          icon: Trash2,
          danger: true,
          onSelect: () => onDelete?.(task.id),
        });
      }
    }
    return list;
  });
</script>

<div
  class="sftp-transfer-queue border-t border-[var(--color-border-soft)] bg-[var(--color-panel)] flex flex-col min-h-0"
  style:max-height={maxHeight}
>
  {#if showToolbar}
    <div class="queue-toolbar sticky top-0 z-10 flex flex-wrap items-center gap-2 px-3 py-1.5 border-b border-[var(--color-border-soft)]">
      <span class="uppercase tracking-[0.12em] text-[var(--color-fg-muted)]">
        {isActive ? i18n.t('transfer.queueActive') : i18n.t('transfer.history')}
      </span>
      <span class="text-[var(--color-fg-muted)]">{tasks.length}</span>

      {#if onToggleSelect && tasks.length > 0}
        {#if onSelectAll}
          <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onSelectAll}>{i18n.t('sftp.transferSelectAll')}</button>
        {/if}
        {#if onInvertSelection}
          <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onInvertSelection}>{i18n.t('sftp.transferInvert')}</button>
        {/if}
      {/if}

      {#if selectedIds.size > 0}
        <span class="queue-selection-badge text-[var(--color-accent)]">
          {i18n.t('transfer.selectedCount', { count: selectedIds.size })}
        </span>
        {#if onClearSelection}
          <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onClearSelection}>{i18n.t('sftp.transferClearSelection')}</button>
        {/if}
        {#if hasSelectedPausable && onPauseSelected}
          <button type="button" class="text-[var(--color-warning)] hover:underline" onclick={onPauseSelected}>{i18n.t('transfer.pauseSelected')}</button>
        {/if}
        {#if hasSelectedResumable && onResumeSelected}
          <button type="button" class="text-[var(--color-accent)] hover:underline" onclick={onResumeSelected}>{i18n.t('transfer.resumeSelected')}</button>
        {/if}
        {#if hasSelectedCancelable && onCancelSelected}
          <button type="button" class="text-[var(--color-danger)] hover:underline" onclick={onCancelSelected}>{i18n.t('transfer.cancelSelected')}</button>
        {/if}
        {#if hasSelectedRetryable && onRetrySelected}
          <button type="button" class="text-[var(--color-accent)] hover:underline" onclick={onRetrySelected}>{i18n.t('transfer.retrySelected')}</button>
        {/if}
        {#if onRemoveSelected}
          <button type="button" class="text-[var(--color-danger)] hover:underline" onclick={onRemoveSelected}>{i18n.t('sftp.transferRemoveSelected')}</button>
        {/if}
      {/if}

      {#if isActive && variant === 'compact'}
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onCancelAll}>{i18n.t('sftp.cancelAll')}</button>
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onClearFinished}>{i18n.t('common.clearFinished')}</button>
        {#if onOpenTransferCenter}
          <button type="button" class="text-[var(--color-accent)] hover:underline" onclick={onOpenTransferCenter}>{i18n.t('transfer.openCenter')}</button>
        {/if}
        {#if onClearAll}
          <button type="button" class="ml-auto text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onClearAll}>{i18n.t('sftp.transferClearAll')}</button>
        {/if}
      {:else if isActive}
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onCancelAll}>{i18n.t('sftp.cancelAll')}</button>
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onClearFinished}>{i18n.t('transfer.clearCompleted')}</button>
        {#if onRetryFailed}
          <button type="button" class="ml-auto text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onRetryFailed}>{i18n.t('transfer.retryFailed')}</button>
        {/if}
      {:else}
        {#if onRetryFailed}
          <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onRetryFailed}>{i18n.t('transfer.retryFailed')}</button>
        {/if}
        {#if onClearHistory}
          <button type="button" class="ml-auto text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onClearHistory}>{i18n.t('transfer.clearHistory')}</button>
        {/if}
      {/if}
    </div>
  {/if}

  <div class="flex-1 min-h-0 overflow-y-auto divide-y divide-[var(--color-border-soft)]">
    {#if tasks.length === 0}
      <div class="px-4 py-6 text-[12px] text-[var(--color-fg-muted)] text-center">{i18n.t('transfer.queueEmpty')}</div>
    {:else}
      {#each tasks as task (task.id)}
        {@const Icon = statusIcon(task.status)}
        <div
          class="queue-task px-3 py-2 {selectedIds.has(task.id) ? 'bg-[var(--color-panel-2)]' : ''}"
          data-status={task.status}
          role="presentation"
          onclick={(ev) => handleRowClick(ev, task.id)}
          oncontextmenu={(ev) => openQueueContextMenu(ev, task)}
        >
          <div class="flex items-center gap-2 min-w-0">
            {#if onToggleSelect}
              <input
                type="checkbox"
                class="shrink-0"
                checked={selectedIds.has(task.id)}
                onchange={() => onToggleSelect?.(task.id)}
                aria-label={i18n.t('transfer.selectTask', { name: task.name })}
              />
            {/if}
            <Icon size={13} class={`shrink-0 ${statusClass(task.status)}`} />
            <div class="min-w-0 flex-1">
              <div class="flex items-center gap-2 min-w-0">
                {#if task.directionLabel}
                  <span class="uppercase text-[12px] text-[var(--color-fg-muted)] shrink-0">{task.directionLabel}</span>
                {/if}
                {#if task.modeLabel}
                  <span class="uppercase text-[12px] text-[var(--color-accent)] shrink-0">{task.modeLabel}</span>
                {/if}
                {#if task.kindLabel}
                  <span class="uppercase text-[12px] text-[var(--color-fg-muted)] shrink-0">{task.kindLabel}</span>
                {/if}
                <span class="queue-task-name truncate text-[var(--color-fg)]" title={task.name}>{task.name}</span>
                {#if task.timeLabel}
                  <span class="ml-auto text-[11px] font-mono text-[var(--color-fg-muted)] shrink-0">{task.timeLabel}</span>
                {/if}
                <span class="{task.timeLabel ? 'ml-2' : 'ml-auto'} text-[12px] text-[var(--color-fg-muted)] shrink-0">{task.percent}%</span>
              </div>
              {#if task.routeLabel}
                <div class="mt-0.5 truncate text-[12px] font-mono text-[var(--color-fg-muted)]" title={task.routeLabel}>{task.routeLabel}</div>
              {/if}
              <progress
                class="queue-progress mt-1"
                value={task.percent}
                max={100}
                aria-label={task.name}
              ></progress>
              <div class="queue-task-summary mt-1 text-[var(--color-fg-muted)]" title={task.summary}>{task.summary}</div>
            </div>
            {#if task.status === 'queued' || task.status === 'running' || task.status === 'paused'}
              {#if task.status === 'paused' && onResume}
                <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-accent)]" title={i18n.t('sftp.resumeTransfer')} aria-label={i18n.t('sftp.resumeTransfer')} onclick={() => onResume?.(task.id)}><Play size={12} /></button>
              {:else if onPause}
                <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-warning)]" title={i18n.t('sftp.pauseTransfer')} aria-label={i18n.t('sftp.pauseTransfer')} onclick={() => onPause?.(task.id)}><Pause size={12} /></button>
              {/if}
              {#if onCancel}
                <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-danger)]" title={i18n.t('sftp.cancelTransfer')} aria-label={i18n.t('sftp.cancelTransfer')} onclick={() => onCancel?.(task.id)}><X size={12} /></button>
              {/if}
              {#if onDelete}
                <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-danger)]" title={i18n.t('common.delete')} aria-label={i18n.t('common.delete')} onclick={() => onDelete?.(task.id)}><Trash2 size={12} /></button>
              {/if}
            {:else}
              {#if (task.status === 'error' || task.status === 'canceled') && onRetry}
                <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-accent)]" title={i18n.t('transfer.resumeContinue')} aria-label={i18n.t('transfer.resumeContinue')} onclick={() => onRetry?.(task.id)}><RotateCw size={12} /></button>
              {/if}
              {#if onDelete}
                <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-danger)]" title={i18n.t('common.delete')} aria-label={i18n.t('common.delete')} onclick={() => onDelete?.(task.id)}><Trash2 size={12} /></button>
              {/if}
            {/if}
          </div>
        </div>
      {/each}
    {/if}
  </div>
</div>

<SftpContextMenu
  open={menuOpen}
  x={menuX}
  y={menuY}
  items={queueMenuItems}
  onClose={closeQueueMenu}
/>

<style>
  .sftp-transfer-queue { font-size: var(--text-compact, 14px); line-height: 1.5; }
  .queue-toolbar { background: var(--color-surface-raised); gap: 6px 10px; }
  .queue-toolbar > span:first-child { font-weight: 600; color: var(--color-fg); letter-spacing: 0; }
  .queue-toolbar > span:nth-child(2) { padding: 1px 6px; border-radius: 4px; background: var(--color-panel-2); font-size: var(--text-meta, 12px); font-variant-numeric: tabular-nums; }
  .queue-selection-badge { padding: 1px 6px; border-radius: 4px; background: var(--color-panel-2); font-size: var(--text-meta, 12px); font-weight: 600; }
  .queue-toolbar button { min-height: 28px; border-radius: 4px; padding: 2px 4px; }
  .queue-toolbar button:hover { background: var(--color-panel-2); }
  .queue-task { padding: 12px; border-left: 2px solid transparent; cursor: pointer; }
  .queue-task[data-status='running'] { border-left-color: var(--color-accent); }
  .queue-task[data-status='error'] { border-left-color: var(--color-danger); }
  .queue-task[data-status='paused'] { border-left-color: var(--color-warning); }
  .queue-task-name { font-size: var(--text-ui, 16px); font-weight: 500; }
  .queue-task-summary { font-size: var(--text-compact, 14px); overflow-wrap: anywhere; }
  .queue-task[data-status='error'] .queue-task-summary { color: var(--color-danger); }
  .queue-progress {
    appearance: none;
    border: 0 solid;
    overflow: clip;
    display: block;
    width: 100%;
    height: 4px;
    border-radius: 1e5px;
    background: var(--color-panel-2);
    --progress-bar-fill: var(--color-accent);
  }
  .queue-progress::-webkit-progress-bar {
    background: transparent;
  }
  .queue-progress::-webkit-progress-value {
    background: var(--progress-bar-fill);
    border-radius: 1e5px;
    transition: inline-size 150ms;
  }
  .queue-progress::-moz-progress-bar {
    background: var(--progress-bar-fill);
    border-radius: 1e5px;
    transition: inline-size 150ms;
  }
  .queue-task[data-status='done'] .queue-progress { --progress-bar-fill: var(--color-success); }
  .queue-task[data-status='paused'] .queue-progress { --progress-bar-fill: var(--color-warning); }
  .queue-task[data-status='error'] .queue-progress { --progress-bar-fill: var(--color-danger); }
  .queue-task button { min-width: 30px; min-height: 30px; display: inline-flex; align-items: center; justify-content: center; border-radius: 5px; }
  .queue-task button:hover { background: var(--color-panel-2); }
  .queue-task input { width: 15px; height: 15px; accent-color: var(--color-accent); cursor: pointer; }
  button:focus-visible { outline: 2px solid var(--color-accent); outline-offset: -2px; }
  @media (prefers-reduced-motion: reduce) {
    .queue-progress::-webkit-progress-value { transition: none; }
    .queue-progress::-moz-progress-bar { transition: none; }
  }
</style>
