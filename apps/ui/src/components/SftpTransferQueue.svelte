<script lang="ts">
  import {
    CheckCircle2, CircleX, Clock3, Loader2, Pause, Play, RotateCw, Trash2, X,
  } from '@lucide/svelte';
  import { i18n } from '../lib/i18n.svelte';

  export type TransferQueueStatus = 'queued' | 'running' | 'paused' | 'done' | 'error' | 'canceled';

  export interface TransferQueueItem {
    id: string;
    name: string;
    status: TransferQueueStatus;
    percent: number;
    summary: string;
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
      {#if isActive && variant === 'compact'}
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onSelectAll}>{i18n.t('sftp.transferSelectAll')}</button>
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onInvertSelection}>{i18n.t('sftp.transferInvert')}</button>
        {#if selectedIds.size > 0}
          <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onClearSelection}>{i18n.t('sftp.transferClearSelection')}</button>
          <button type="button" class="text-[var(--color-danger)] hover:underline" onclick={onRemoveSelected}>{i18n.t('sftp.transferRemoveSelected')}</button>
        {/if}
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onCancelAll}>{i18n.t('sftp.cancelAll')}</button>
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onClearFinished}>{i18n.t('common.clearFinished')}</button>
        {#if onOpenTransferCenter}
          <button type="button" class="text-[var(--color-accent)] hover:underline" onclick={onOpenTransferCenter}>{i18n.t('transfer.openCenter')}</button>
        {/if}
        <button type="button" class="ml-auto text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onClearAll}>{i18n.t('sftp.transferClearAll')}</button>
      {:else if isActive}
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onCancelAll}>{i18n.t('sftp.cancelAll')}</button>
        <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onClearFinished}>{i18n.t('transfer.clearCompleted')}</button>
        {#if onRetryFailed}
          <button type="button" class="text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]" onclick={onRetryFailed}>{i18n.t('transfer.retryFailed')}</button>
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
        <div class="queue-task px-3 py-2 {selectedIds.has(task.id) ? 'bg-[var(--color-panel-2)]' : ''}" data-status={task.status}>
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
                <span class="ml-auto text-[12px] text-[var(--color-fg-muted)] shrink-0">{task.percent}%</span>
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
            {#if isActive && (task.status === 'queued' || task.status === 'running' || task.status === 'paused')}
              {#if task.status === 'paused'}
                <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-accent)]" title={i18n.t('sftp.resumeTransfer')} aria-label={i18n.t('sftp.resumeTransfer')} onclick={() => onResume?.(task.id)}><Play size={12} /></button>
              {:else if onPause}
                <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-warning)]" title={i18n.t('sftp.pauseTransfer')} aria-label={i18n.t('sftp.pauseTransfer')} onclick={() => onPause?.(task.id)}><Pause size={12} /></button>
              {/if}
              <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-danger)]" title={i18n.t('sftp.cancelTransfer')} aria-label={i18n.t('sftp.cancelTransfer')} onclick={() => onCancel?.(task.id)}><X size={12} /></button>
            {:else if !isActive && (task.status === 'error' || task.status === 'canceled')}
              <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-accent)]" title={i18n.t('transfer.retry')} aria-label={i18n.t('transfer.retry')} onclick={() => onRetry?.(task.id)}><RotateCw size={12} /></button>
              <button type="button" class="p-1 text-[var(--color-fg-muted)] hover:text-[var(--color-danger)]" title={i18n.t('common.delete')} aria-label={i18n.t('common.delete')} onclick={() => onDelete?.(task.id)}><Trash2 size={12} /></button>
            {/if}
          </div>
        </div>
      {/each}
    {/if}
  </div>
</div>

<style>
  .sftp-transfer-queue { font-size: var(--text-compact, 14px); line-height: 1.5; }
  .queue-toolbar { background: var(--color-surface-raised); gap: 6px 10px; }
  .queue-toolbar > span:first-child { font-weight: 600; color: var(--color-fg); letter-spacing: 0; }
  .queue-toolbar > span:nth-child(2) { padding: 1px 6px; border-radius: 4px; background: var(--color-panel-2); font-size: var(--text-meta, 12px); font-variant-numeric: tabular-nums; }
  .queue-toolbar button { min-height: 28px; border-radius: 4px; padding: 2px 4px; }
  .queue-toolbar button:hover { background: var(--color-panel-2); }
  .queue-task { padding: 12px; border-left: 2px solid transparent; }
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
  .queue-task input { width: 15px; height: 15px; accent-color: var(--color-accent); }
  button:focus-visible { outline: 2px solid var(--color-accent); outline-offset: -2px; }
  @media (prefers-reduced-motion: reduce) {
    .queue-progress::-webkit-progress-value { transition: none; }
    .queue-progress::-moz-progress-bar { transition: none; }
  }
</style>
