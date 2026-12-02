<script lang="ts">
  import { onMount, onDestroy, untrack } from 'svelte';
  import { Plus, RefreshCw, Play, Square, Save, Trash2, FileCode } from '@lucide/svelte';
  import HostSelect from './HostSelect.svelte';
  import { profileChoices } from './HostChoiceList.svelte';
  import type { RpcClient } from '../lib/rpc';
  import type { StoredProfile } from '../lib/types';
  import { ScriptRunner, scriptPayload, type ScriptInput, type SavedScript, type ScriptTask, type ScriptConfirmation } from '../lib/scripts';
  import { scriptsText as t } from '../lib/scriptsMessages';

  let { rpc, profiles, onError }: { rpc: RpcClient; profiles: StoredProfile[]; onError: (message: string) => void } = $props();
  let scripts = $state<SavedScript[]>([]);
  let draft = $state<ScriptInput | null>(null);
  let version = $state(0);
  let saved = $state('');
  let busy = $state(false);
  let error = $state('');
  let timeout = $state(30);
  let targetId = $state('');
  let confirmation = $state<ScriptConfirmation | null>(null);
  let task = $state<ScriptTask | null>(null);
  let tasks = $state<ScriptTask[]>([]);
  let deletePending = $state(false);
  let alive = true;
  let polling = $state(false);
  let timer: ReturnType<typeof setInterval> | undefined;

  const runner = new ScriptRunner(untrack(() => rpc));
  const dirty = $derived(draft !== null && JSON.stringify(scriptPayload(draft)) !== saved);
  const hostChoices = $derived(profileChoices(profiles, true));

  function report(cause: unknown) {
    error = cause instanceof Error ? cause.message : String(cause);
    onError(error);
  }
  async function action(work: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await work();
    } catch (cause) {
      report(cause);
    } finally {
      busy = false;
    }
  }
  async function load() {
    scripts = await rpc.call<SavedScript[]>('scripts.list');
    tasks = await rpc.call<ScriptTask[]>('scripts.tasks');
    if (!task && tasks.length) {
      task = tasks[tasks.length - 1] ?? null;
      runner.task = task;
    }
  }
  function dismiss() {
    runner.dismiss();
    confirmation = null;
    deletePending = false;
  }
  function choose(script: SavedScript) {
    if (dirty) {
      report(t('unsaved'));
      return;
    }
    dismiss();
    draft = scriptPayload(script);
    version = script.version;
    saved = JSON.stringify(scriptPayload(script));
    targetId = script.profile_id ?? '';
  }
  function create() {
    if (dirty) {
      report(t('unsaved'));
      return;
    }
    dismiss();
    draft = { id: crypto.randomUUID(), name: '', command: '', description: '', profile_id: null };
    version = 0;
    saved = '';
    targetId = '';
  }
  async function save() {
    if (!draft) return;
    const result = await rpc.call<SavedScript>('scripts.put', { script: scriptPayload(draft), expectedVersion: version });
    saved = JSON.stringify(scriptPayload(result));
    draft = scriptPayload(result);
    version = result.version;
    dismiss();
    await load();
  }
  async function prepare() {
    if (!draft || dirty) {
      report(t('unsaved'));
      return;
    }
    if (!hostChoices.some((p) => p.id === targetId)) {
      report(t('missing'));
      return;
    }
    confirmation = await runner.prepare(draft.id, targetId, timeout);
  }
  async function run() {
    confirmation = null;
    task = await runner.confirm();
    if (task) tasks = [...tasks, task];
  }
  async function refreshTask() {
    if (!task || task.status !== 'running' || polling) return;
    polling = true;
    try {
      const result = await runner.refresh();
      if (alive) task = result;
    } catch (cause) {
      if (alive) report(cause);
    } finally {
      polling = false;
    }
  }
  onMount(() => {
    void action(load);
    timer = setInterval(() => {
      void refreshTask();
    }, 750);
  });
  // Unmount stops observation, not execution. Reopening lists retained tasks.
  onDestroy(() => {
    alive = false;
    clearInterval(timer);
    runner.dismiss();
  });
</script>

<section class="ws-shell scripts-workspace" aria-label={t('title')}>
  <header class="ws-header">
    <div class="ws-header-text">
      <h1>{t('title')}</h1>
      <p>{t('warning')}</p>
    </div>
    <div class="ws-header-actions">
      <button type="button" class="btn-secondary" disabled={busy} onclick={() => action(load)}>
        <RefreshCw size={13} aria-hidden="true" />
        <span>{t('refresh')}</span>
      </button>
      <button type="button" class="btn-primary" disabled={busy || dirty} onclick={create}>
        <Plus size={14} aria-hidden="true" />
        <span>{t('new')}</span>
      </button>
    </div>
  </header>

  {#if error}
    <div class="ws-banner ws-banner--danger banner-margin" role="alert">{error}</div>
  {/if}

  <div class="layout">
    <nav class="script-list" aria-label={t('title')}>
      {#each scripts as script (script.id)}
        <button
          type="button"
          class="script-item"
          class:active={draft?.id === script.id}
          disabled={busy}
          onclick={() => choose(script)}
        >
          <FileCode size={14} aria-hidden="true" />
          <span class="script-item-name">{script.name}</span>
        </button>
      {:else}
        <p class="list-empty">{t('empty')}</p>
      {/each}
    </nav>

    <main class="editor-pane">
      {#if draft}
        <div class="ws-card fields">
          <label class="field-label">
            <span>{t('name')}</span>
            <input class="input" maxlength="256" bind:value={draft.name} disabled={busy || !!confirmation} />
          </label>
          <label class="field-label">
            <span>{t('description')}</span>
            <textarea class="input" rows="2" maxlength="16384" bind:value={draft.description} disabled={busy || !!confirmation}></textarea>
          </label>
          <label class="field-label">
            <span>{t('command')}</span>
            <textarea class="input command" rows="8" maxlength="65536" bind:value={draft.command} disabled={busy || !!confirmation} spellcheck="false"></textarea>
          </label>
          <div class="field-label">
            <span>{t('target')}</span>
            <HostSelect
              choices={hostChoices}
              value={draft.profile_id ?? ''}
              label={t('target')}
              emptyLabel={t('none')}
              missingLabel={t('missing')}
              disabled={busy || !!confirmation}
              onChange={(id) => {
                if (draft) draft.profile_id = id || null;
              }}
            />
          </div>

          <div class="actions">
            <button
              type="button"
              class="btn-primary"
              disabled={busy || !dirty || !draft.name.trim() || !draft.command.trim() || !!confirmation}
              onclick={() => action(save)}
            >
              <Save size={13} aria-hidden="true" />
              <span>{t('save')}</span>
            </button>
            {#if dirty}
              <span class="ws-badge ws-badge--accent" role="status">{t('dirty')}</span>
              <button
                type="button"
                class="btn-secondary"
                disabled={busy}
                onclick={() => {
                  draft = null;
                  saved = '';
                  dismiss();
                }}
              >
                {t('discard')}
              </button>
            {/if}
            <button
              type="button"
              class="btn-danger remove-btn"
              disabled={busy || version === 0 || !!confirmation}
              onclick={() => (deletePending = true)}
            >
              <Trash2 size={13} aria-hidden="true" />
              <span>{t('remove')}</span>
            </button>
          </div>
        </div>

        {#if deletePending}
          <div class="ws-banner ws-banner--danger" role="alert">
            <span class="confirm-grow">{t('deleteConfirm')}</span>
            <button
              type="button"
              class="btn-danger"
              disabled={busy}
              onclick={() =>
                action(async () => {
                  if (!draft) return;
                  await rpc.call('scripts.delete', { id: draft.id, expectedVersion: version });
                  draft = null;
                  saved = '';
                  dismiss();
                  await load();
                })}
            >
              {t('remove')}
            </button>
            <button type="button" class="btn-secondary" disabled={busy} onclick={dismiss}>{t('cancel')}</button>
          </div>
        {/if}

        <div class="ws-card run-controls">
          <div class="field-label run-target">
            <span>{t('target')}</span>
            <HostSelect
              choices={hostChoices}
              value={targetId}
              label={t('target')}
              placeholder={t('select')}
              missingLabel={t('missing')}
              disabled={busy || !!confirmation}
              onChange={(id) => {
                targetId = id;
              }}
            />
          </div>
          <label class="field-label run-timeout">
            <span>{t('timeout')}</span>
            <input class="input" type="number" min="1" max="300" bind:value={timeout} disabled={busy || !!confirmation} />
          </label>
          <button
            type="button"
            class="btn-primary"
            disabled={busy || dirty || version === 0 || !targetId || !!confirmation || task?.status === 'running'}
            onclick={() => action(prepare)}
          >
            <Play size={13} aria-hidden="true" />
            <span>{t('run')}</span>
          </button>
        </div>

        {#if confirmation}
          <div class="ws-card confirm-run" role="alert">
            <p class="confirm-title">{t('confirmation')}</p>
            <strong>{confirmation.script_name} → {confirmation.target}</strong>
            <p class="confirm-meta">{t('timeout')}: {confirmation.timeout_seconds}s</p>
            <pre class="code-out">{confirmation.command}</pre>
            <div class="actions">
              <button type="button" class="btn-primary" disabled={busy} onclick={() => action(run)}>{t('confirm')}</button>
              <button type="button" class="btn-secondary" disabled={busy} onclick={dismiss}>{t('cancel')}</button>
            </div>
          </div>
        {/if}
      {:else}
        <div class="ws-empty select-empty">
          <p>{t('select')}</p>
        </div>
      {/if}

      <section class="ws-card task" aria-label={t('output')}>
        <div class="task-header">
          <h3>{t('output')}</h3>
          {#if tasks.length}
            <select
              class="select task-select"
              aria-label={t('output')}
              value={task?.id ?? ''}
              disabled={busy || polling}
              onchange={(event) => {
                task = tasks.find((entry) => entry.id === event.currentTarget.value) ?? null;
                runner.task = task;
              }}
            >
              {#each tasks as entry (entry.id)}
                <option value={entry.id}>{entry.target} · {entry.id.slice(0, 8)}</option>
              {/each}
            </select>
          {/if}
        </div>

        {#if task}
          <div class="task-status-row">
            <span class="ws-badge" class:ws-badge--live={task.status === 'running'} role="status">
              {task.target} · {t(task.status)}{task.exit_code !== null ? ` · ${t('exit')}: ${task.exit_code}` : ''}
            </span>
            {#if task.status === 'running'}
              <button
                type="button"
                class="btn-danger"
                disabled={busy}
                onclick={() =>
                  action(async () => {
                    task = await runner.cancel();
                  })}
              >
                <Square size={12} aria-hidden="true" />
                <span>{t('stop')}</span>
              </button>
            {/if}
          </div>
          {#if task.error}
            <p class="error-text" role="alert">{task.error}</p>
          {/if}
          <h4>{t('stdout')}</h4>
          <pre class="code-out">{task.stdout}</pre>
          <h4>{t('stderr')}</h4>
          <pre class="code-out">{task.stderr}</pre>
        {:else}
          <p class="list-empty">{t('idle')}</p>
        {/if}
      </section>
    </main>
  </div>
</section>

<style>
  .banner-margin {
    margin: 12px 20px 0;
  }

  .layout {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(190px, 240px) minmax(0, 1fr);
    overflow: hidden;
  }

  .script-list {
    overflow-y: auto;
    padding: 12px 10px;
    background: var(--color-bg-soft);
    border-right: 1px solid var(--color-border-soft);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .script-item {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-height: 34px;
    padding: 6px 10px;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--color-fg-muted);
    font: inherit;
    font-size: var(--text-compact);
    text-align: left;
    cursor: pointer;
    transition: background-color var(--duration-fast) ease, color var(--duration-fast) ease, border-color var(--duration-fast) ease;
  }

  .script-item:hover:not(:disabled) {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }

  .script-item.active {
    background: var(--color-surface-selected);
    border-color: color-mix(in oklab, var(--color-accent) 45%, var(--color-border-soft));
    color: var(--color-accent-text);
    font-weight: 600;
  }

  .script-item :global(svg) {
    flex-shrink: 0;
  }

  .script-item-name {
    overflow-wrap: anywhere;
  }

  .list-empty {
    margin: 8px 6px;
    color: var(--color-fg-muted);
    font-size: var(--text-compact);
  }

  .editor-pane {
    min-width: 0;
    overflow-y: auto;
    padding: 16px 20px 24px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .fields {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .field-label {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: var(--text-meta);
    font-weight: 500;
    color: var(--color-fg-muted);
  }

  textarea.input {
    resize: vertical;
  }

  .command,
  .code-out {
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    line-height: 1.5;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    padding-top: 4px;
  }

  .remove-btn {
    margin-left: auto;
  }

  .confirm-grow {
    margin-right: auto;
  }

  .run-controls {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: 12px;
  }

  .run-target {
    flex: 1 1 220px;
  }

  .run-timeout {
    width: 110px;
  }

  .confirm-run {
    border-color: var(--color-accent);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .confirm-title {
    margin: 0;
    font-weight: 600;
    color: var(--color-accent-text);
  }

  .confirm-meta {
    margin: 0;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }

  .select-empty {
    min-height: 120px;
  }

  .task {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .task-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .task-header h3 {
    margin: 0;
    font-size: var(--text-section);
    font-weight: 600;
  }

  .task-select {
    width: auto;
    min-width: 200px;
  }

  .task-status-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .task h4 {
    margin: 4px 0 0;
    font-size: var(--text-meta);
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--color-fg-muted);
  }

  .code-out {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 280px;
    overflow: auto;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--color-border-soft);
    background: var(--color-bg);
    color: var(--color-fg);
  }

  .error-text {
    margin: 0;
    color: var(--color-danger);
    font-size: var(--text-compact);
  }

  @media (max-width: 720px) {
    .layout {
      grid-template-columns: 1fr;
    }
    .script-list {
      max-height: 180px;
      border-right: 0;
      border-bottom: 1px solid var(--color-border-soft);
    }
  }
</style>
