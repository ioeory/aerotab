<script lang="ts">
  import { onMount, onDestroy, untrack } from 'svelte';
  import { Plus, RefreshCw, Play, Square, Save, Trash2, FileCode, Server, Shield, SlidersHorizontal, X } from '@lucide/svelte';
  import HostChoiceList, { profileChoices } from './HostChoiceList.svelte';
  import type { RpcClient } from '../lib/rpc';
  import type { StoredProfile } from '../lib/types';
  import {
    ScriptRunner,
    extractCommandPlaceholders,
    normalizeProfileIds,
    scriptPayload,
    type ScriptInput,
    type SavedScript,
    type ScriptTask,
    type ScriptConfirmation,
  } from '../lib/scripts';
  import { scriptsText as t } from '../lib/scriptsMessages';

  let { rpc, profiles, onError }: { rpc: RpcClient; profiles: StoredProfile[]; onError: (message: string) => void } = $props();
  let scripts = $state<SavedScript[]>([]);
  let draft = $state<ScriptInput | null>(null);
  let version = $state(0);
  let saved = $state('');
  let busy = $state(false);
  let error = $state('');
  let timeout = $state(30);
  let targetIds = $state<string[]>([]);
  let useSudo = $state(false);
  let sudoPassword = $state('');
  let runArgs = $state('');
  let paramValues = $state<Record<string, string>>({});
  let bindPickerOpen = $state(false);
  let runPickerOpen = $state(false);
  let confirmation = $state<ScriptConfirmation | null>(null);
  let task = $state<ScriptTask | null>(null);
  let tasks = $state<ScriptTask[]>([]);
  let deletePending = $state(false);
  let alive = true;
  let polling = $state(false);
  let tasksEpoch = 0;
  let timer: ReturnType<typeof setInterval> | undefined;

  const runner = new ScriptRunner(untrack(() => rpc));
  const dirty = $derived(draft !== null && JSON.stringify(scriptPayload(draft)) !== saved);
  const hostChoices = $derived(profileChoices(profiles, true));
  const hostLabelMap = $derived(new Map(hostChoices.map(c => [c.id, c.label])));
  const hasActiveTasks = $derived(tasks.some(entry => entry.status === 'running' || entry.status === 'queued'));
  const undetectedPlaceholders = $derived.by(() => {
    if (!draft) return [];
    const existing = new Set(draft.params.map(p => p.name.trim()));
    return extractCommandPlaceholders(draft.command).filter(name => !existing.has(name));
  });
  const activeBatchTasks = $derived.by(() => {
    if (!task?.batch_id) return task ? [task] : [];
    return tasks.filter(entry => entry.batch_id === task?.batch_id);
  });
  const activeBatchRunning = $derived(
    activeBatchTasks.some(entry => entry.status === 'running' || entry.status === 'queued'),
  );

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

  function syncRunInputsFromScript(script: ScriptInput, syncTargets = true) {
    const bound = normalizeProfileIds(script.profile_id, script.profile_ids);
    if (syncTargets) targetIds = [...bound];
    useSudo = !!script.use_sudo;
    runArgs = script.default_args ?? '';
    const nextParams: Record<string, string> = {};
    for (const p of script.params ?? []) {
      nextParams[p.name] = p.default_value ?? '';
    }
    paramValues = nextParams;
  }

  async function load() {
    const epoch = ++tasksEpoch;
    scripts = await rpc.call<SavedScript[]>('scripts.list');
    const nextTasks = await rpc.call<ScriptTask[]>('scripts.tasks');
    if (epoch !== tasksEpoch) return;
    tasks = nextTasks;
    if (task) {
      const updated = tasks.find(entry => entry.id === task?.id);
      if (updated) {
        task = updated;
        runner.task = updated;
      }
    } else if (tasks.length) {
      task = tasks[tasks.length - 1] ?? null;
      runner.task = task;
    }
  }

  function dismiss() {
    runner.dismiss();
    confirmation = null;
    deletePending = false;
    sudoPassword = '';
  }

  function choose(script: SavedScript) {
    if (dirty) {
      report(t('unsaved'));
      return;
    }
    dismiss();
    const payload = scriptPayload(script);
    draft = payload;
    version = script.version;
    saved = JSON.stringify(payload);
    bindPickerOpen = false;
    runPickerOpen = false;
    syncRunInputsFromScript(payload, true);
  }

  function create() {
    if (dirty) {
      report(t('unsaved'));
      return;
    }
    dismiss();
    draft = {
      id: crypto.randomUUID(),
      name: '',
      command: '',
      description: '',
      profile_id: null,
      profile_ids: [],
      use_sudo: false,
      params: [],
      default_args: '',
    };
    version = 0;
    saved = '';
    targetIds = [];
    useSudo = false;
    runArgs = '';
    paramValues = {};
    bindPickerOpen = false;
    runPickerOpen = false;
  }

  async function save() {
    if (!draft) return;
    const prevSavedBound = saved ? (JSON.parse(saved) as ScriptInput).profile_ids : [];
    const payload = scriptPayload(draft);
    const result = await rpc.call<SavedScript>('scripts.put', { script: payload, expectedVersion: version });
    const normalized = scriptPayload(result);
    saved = JSON.stringify(normalized);
    draft = normalized;
    version = result.version;
    // Keep run targets aligned if user hasn't picked a custom run target override
    const sameAsPrev = JSON.stringify(targetIds) === JSON.stringify(prevSavedBound) || targetIds.length === 0;
    syncRunInputsFromScript(normalized, sameAsPrev);
    dismiss();
    await load();
  }

  function addParam(name = '') {
    if (!draft || draft.params.length >= 32) return;
    draft.params = [...draft.params, { name, label: '', default_value: '', required: false }];
  }

  function importDetectedPlaceholders() {
    if (!draft) return;
    const next = [...draft.params];
    for (const name of undetectedPlaceholders) {
      if (next.length >= 32) break;
      next.push({ name, label: '', default_value: '', required: false });
    }
    draft.params = next;
  }

  function removeParam(index: number) {
    if (!draft) return;
    draft.params = draft.params.filter((_, i) => i !== index);
  }

  function setBoundProfileIds(ids: string[]) {
    if (!draft) return;
    const normalized = normalizeProfileIds(null, ids);
    draft.profile_ids = normalized;
    draft.profile_id = normalized[0] ?? null;
  }

  function removeBoundHost(id: string) {
    if (!draft) return;
    setBoundProfileIds(draft.profile_ids.filter(entry => entry !== id));
  }

  function removeRunTarget(id: string) {
    targetIds = targetIds.filter(entry => entry !== id);
  }

  async function prepare() {
    if (!draft || dirty) {
      report(t('unsaved'));
      return;
    }
    const validIds = targetIds.filter(id => hostChoices.some(p => p.id === id));
    if (!validIds.length) {
      report(t('selectTargets'));
      return;
    }
    const clampedTimeout = Math.max(1, Math.min(3600, Math.round(Number(timeout) || 30)));
    timeout = clampedTimeout;
    confirmation = await runner.prepare(draft.id, validIds, clampedTimeout, {
      use_sudo: useSudo,
      param_values: paramValues,
      args: runArgs,
    });
  }

  async function run() {
    const pw = useSudo && sudoPassword ? sudoPassword : undefined;
    confirmation = null;
    sudoPassword = '';
    tasksEpoch++;
    const created = await runner.confirm(pw);
    if (created.length) {
      tasksEpoch++;
      tasks = [...tasks, ...created];
      task = created[0] ?? null;
      runner.task = task;
    }
  }

  async function refreshTasks() {
    if (!hasActiveTasks || polling) return;
    polling = true;
    const epoch = tasksEpoch;
    try {
      const nextTasks = await rpc.call<ScriptTask[]>('scripts.tasks');
      if (!alive || epoch !== tasksEpoch) return;
      tasks = nextTasks;
      if (task) {
        const updated = nextTasks.find(entry => entry.id === task?.id);
        if (updated) {
          task = updated;
          runner.task = updated;
        }
      }
    } catch (cause) {
      if (alive) report(cause);
    } finally {
      polling = false;
    }
  }

  onMount(() => {
    void action(load);
    timer = setInterval(() => {
      void refreshTasks();
    }, 750);
    const onScriptsChanged = () => { void action(load); };
    document.addEventListener('aerotab:scripts-changed', onScriptsChanged);
    return () => document.removeEventListener('aerotab:scripts-changed', onScriptsChanged);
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
          {#if script.profile_ids?.length}
            <span class="script-item-badge">{script.profile_ids.length}</span>
          {/if}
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
            <div class="section-row">
              <span>{t('target')} ({draft.profile_ids.length})</span>
              <div class="section-actions">
                <button
                  type="button"
                  class="btn-secondary mini-action"
                  disabled={busy || !!confirmation}
                  aria-expanded={bindPickerOpen}
                  onclick={() => { bindPickerOpen = !bindPickerOpen; }}
                >
                  <Server size={12} aria-hidden="true" />
                  <span>{t('editHosts')}</span>
                </button>
                {#if draft.profile_ids.length > 0}
                  <button
                    type="button"
                    class="btn-secondary mini-action"
                    disabled={busy || !!confirmation}
                    onclick={() => setBoundProfileIds([])}
                  >
                    <span>{t('clearHosts')}</span>
                  </button>
                {/if}
              </div>
            </div>
            {#if draft.profile_ids.length > 0}
              <div class="host-chips">
                {#each draft.profile_ids as id (id)}
                  <span class="host-chip" class:missing-chip={!hostLabelMap.has(id)}>
                    <span>{hostLabelMap.get(id) ?? `${t('missing')} (${id.slice(0, 8)})`}</span>
                    <button
                      type="button"
                      class="chip-remove"
                      aria-label={t('remove')}
                      disabled={busy || !!confirmation}
                      onclick={() => removeBoundHost(id)}
                    >
                      <X size={11} aria-hidden="true" />
                    </button>
                  </span>
                {/each}
              </div>
            {:else}
              <p class="subtle-hint">{t('none')}</p>
            {/if}
            {#if bindPickerOpen}
              <div class="host-picker-box">
                <HostChoiceList
                  choices={hostChoices}
                  selected={draft.profile_ids}
                  groupSelection
                  collapsibleGroups
                  selectedFirst
                  disabled={busy || !!confirmation}
                  onChange={setBoundProfileIds}
                />
              </div>
            {/if}
          </div>

          <div class="subpanel">
            <div class="section-row">
              <span class="subpanel-title">
                <SlidersHorizontal size={13} aria-hidden="true" />
                <span>{t('paramsTitle')}</span>
              </span>
              <div class="section-actions">
                {#if undetectedPlaceholders.length > 0}
                  <button
                    type="button"
                    class="btn-secondary mini-action"
                    disabled={busy || !!confirmation}
                    onclick={importDetectedPlaceholders}
                  >
                    <span>+ {t('detectParams')} ({undetectedPlaceholders.join(', ')})</span>
                  </button>
                {/if}
                <button
                  type="button"
                  class="btn-secondary mini-action"
                  disabled={busy || !!confirmation || draft.params.length >= 32}
                  onclick={() => addParam('')}
                >
                  <Plus size={12} aria-hidden="true" />
                  <span>{t('addParam')}</span>
                </button>
              </div>
            </div>
            <p class="subtle-hint">{t('paramsHint')}</p>
            {#if draft.params.length > 0}
              <div class="param-grid">
                {#each draft.params as param, index (index)}
                  <div class="param-row">
                    <input
                      class="input"
                      placeholder={t('paramName')}
                      aria-label={t('paramName')}
                      maxlength="64"
                      bind:value={param.name}
                      disabled={busy || !!confirmation}
                    />
                    <input
                      class="input"
                      placeholder={t('paramLabel')}
                      aria-label={t('paramLabel')}
                      maxlength="128"
                      bind:value={param.label}
                      disabled={busy || !!confirmation}
                    />
                    <input
                      class="input"
                      placeholder={t('paramDefault')}
                      aria-label={t('paramDefault')}
                      maxlength="4096"
                      bind:value={param.default_value}
                      disabled={busy || !!confirmation}
                    />
                    <label class="inline-check">
                      <input type="checkbox" bind:checked={param.required} disabled={busy || !!confirmation} />
                      <span>{t('paramRequired')}</span>
                    </label>
                    <button
                      type="button"
                      class="btn-secondary mini-action"
                      aria-label={t('remove')}
                      disabled={busy || !!confirmation}
                      onclick={() => removeParam(index)}
                    >
                      <X size={12} aria-hidden="true" />
                    </button>
                  </div>
                {/each}
              </div>
            {/if}
            <label class="field-label">
              <span>{t('defaultArgs')}</span>
              <input class="input mono-input" maxlength="4096" placeholder="-c 5 -p 1350" bind:value={draft.default_args} disabled={busy || !!confirmation} />
            </label>
          </div>

          <label class="inline-check">
            <input type="checkbox" bind:checked={draft.use_sudo} disabled={busy || !!confirmation} />
            <Shield size={13} aria-hidden="true" />
            <span>{t('useSudoDefault')}</span>
          </label>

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

        <div class="ws-card run-panel">
          <div class="section-row">
            <span class="field-heading">{t('runTarget')} ({targetIds.length} {t('hostsCount')})</span>
            <div class="section-actions">
              {#if draft.profile_ids.length > 0}
                <button
                  type="button"
                  class="btn-secondary mini-action"
                  disabled={busy || !!confirmation}
                  onclick={() => { targetIds = [...draft!.profile_ids]; }}
                >
                  <span>{t('useBoundHosts')}</span>
                </button>
              {/if}
              <button
                type="button"
                class="btn-secondary mini-action"
                disabled={busy || !!confirmation}
                aria-expanded={runPickerOpen}
                onclick={() => { runPickerOpen = !runPickerOpen; }}
              >
                <Server size={12} aria-hidden="true" />
                <span>{t('runTarget')}</span>
              </button>
              {#if targetIds.length > 0}
                <button
                  type="button"
                  class="btn-secondary mini-action"
                  disabled={busy || !!confirmation}
                  onclick={() => { targetIds = []; }}
                >
                  <span>{t('clearHosts')}</span>
                </button>
              {/if}
            </div>
          </div>

          {#if targetIds.length > 0}
            <div class="host-chips">
              {#each targetIds as id (id)}
                <span class="host-chip" class:missing-chip={!hostLabelMap.has(id)}>
                  <span>{hostLabelMap.get(id) ?? `${t('missing')} (${id.slice(0, 8)})`}</span>
                  <button
                    type="button"
                    class="chip-remove"
                    aria-label={t('remove')}
                    disabled={busy || !!confirmation}
                    onclick={() => removeRunTarget(id)}
                  >
                    <X size={11} aria-hidden="true" />
                  </button>
                </span>
              {/each}
            </div>
          {:else}
            <p class="subtle-hint">{t('selectTargets')}</p>
          {/if}

          {#if runPickerOpen || targetIds.length === 0}
            <div class="host-picker-box">
              <HostChoiceList
                choices={hostChoices}
                selected={targetIds}
                groupSelection
                collapsibleGroups
                selectedFirst
                disabled={busy || !!confirmation}
                onChange={(ids) => { targetIds = ids; }}
              />
            </div>
          {/if}

          {#if draft.params.length > 0 || runArgs || draft.default_args}
            <div class="run-params-box">
              {#if draft.params.length > 0}
                <span class="field-heading">{t('runParams')}</span>
                <div class="run-param-inputs">
                  {#each draft.params as param, index (index)}
                    <label class="field-label">
                      <span>{param.label || param.name}{param.required ? ' *' : ''}</span>
                      <input
                        class="input"
                        placeholder={param.default_value || param.name}
                        value={paramValues[param.name] ?? param.default_value ?? ''}
                        disabled={busy || !!confirmation}
                        oninput={(e) => {
                          paramValues = { ...paramValues, [param.name]: e.currentTarget.value };
                        }}
                      />
                    </label>
                  {/each}
                </div>
              {/if}
              <label class="field-label">
                <span>{t('runArgs')}</span>
                <input
                  class="input mono-input"
                  maxlength="4096"
                  placeholder="-c 5 -p 1350"
                  bind:value={runArgs}
                  disabled={busy || !!confirmation}
                />
              </label>
            </div>
          {:else}
            <label class="field-label">
              <span>{t('runArgs')}</span>
              <input
                class="input mono-input"
                maxlength="4096"
                placeholder="-c 5 -p 1350"
                bind:value={runArgs}
                disabled={busy || !!confirmation}
              />
            </label>
          {/if}

          <div class="run-controls">
            <label class="field-label run-timeout">
              <span>{t('timeout')}</span>
              <input class="input" type="number" min="1" max="3600" bind:value={timeout} disabled={busy || !!confirmation} />
            </label>
            <label class="inline-check run-sudo-toggle">
              <input type="checkbox" bind:checked={useSudo} disabled={busy || !!confirmation} />
              <Shield size={13} aria-hidden="true" />
              <span>{t('useSudoRun')}</span>
            </label>
            <button
              type="button"
              class="btn-primary run-btn"
              disabled={busy || dirty || version === 0 || !targetIds.length || !!confirmation}
              onclick={() => action(prepare)}
            >
              <Play size={13} aria-hidden="true" />
              <span>{t('run')}</span>
            </button>
          </div>
          {#if useSudo}
            <p class="subtle-hint">{t('sudoHint')}</p>
          {/if}
        </div>

        {#if confirmation}
          <div class="ws-card confirm-run" role="alert">
            <p class="confirm-title">{t('confirmation')}</p>
            <strong>
              {confirmation.script_name} → {(confirmation.targets ?? [{ profile_id: confirmation.profile_id, target: confirmation.target }]).map(x => x.target).join(', ')}
            </strong>
            <p class="confirm-meta">
              {t('timeout')}: {confirmation.timeout_seconds}s
              {#if confirmation.use_sudo} · sudo{/if}
            </p>
            <pre class="code-out">{confirmation.command}</pre>
            {#if confirmation.use_sudo}
              <label class="field-label">
                <span>{t('sudoPassword')}</span>
                <input
                  class="input"
                  type="password"
                  autocomplete="off"
                  bind:value={sudoPassword}
                  disabled={busy}
                />
              </label>
            {/if}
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
          <div class="section-actions">
            {#if task?.batch_id && activeBatchRunning}
              <button
                type="button"
                class="btn-danger mini-action"
                disabled={busy}
                onclick={() =>
                  action(async () => {
                    if (!task?.batch_id) return;
                    tasksEpoch++;
                    await runner.cancelBatch(task.batch_id);
                    await load();
                  })}
              >
                <Square size={11} aria-hidden="true" />
                <span>{t('stopBatch')}</span>
              </button>
            {/if}
            {#if tasks.length}
              <select
                class="select task-select"
                aria-label={t('output')}
                value={task?.id ?? ''}
                disabled={busy}
                onchange={(event) => {
                  task = tasks.find((entry) => entry.id === event.currentTarget.value) ?? null;
                  runner.task = task;
                }}
              >
                {#each tasks as entry (entry.id)}
                  <option value={entry.id}>{entry.target} · {t(entry.status)} · {entry.id.slice(0, 8)}</option>
                {/each}
              </select>
            {/if}
          </div>
        </div>

        {#if activeBatchTasks.length > 1}
          <div class="batch-targets" aria-label={t('targetList')}>
            {#each activeBatchTasks as entry (entry.id)}
              <button
                type="button"
                class="batch-target-pill"
                class:active={task?.id === entry.id}
                onclick={() => {
                  task = entry;
                  runner.task = entry;
                }}
              >
                <span>{entry.target}</span>
                <span
                  class="ws-badge"
                  class:ws-badge--live={entry.status === 'running'}
                  class:ws-badge--danger={entry.status === 'failed' || entry.status === 'timed_out'}
                >
                  {t(entry.status)}{entry.exit_code !== null ? ` (${entry.exit_code})` : ''}
                </span>
              </button>
            {/each}
          </div>
        {/if}

        {#if task}
          <div class="task-status-row">
            <span
              class="ws-badge"
              class:ws-badge--live={task.status === 'running'}
              class:ws-badge--danger={task.status === 'failed' || task.status === 'timed_out'}
              role="status"
            >
              {task.target} · {t(task.status)}{task.exit_code !== null ? ` · ${t('exit')}: ${task.exit_code}` : ''}
            </span>
            {#if task.status === 'running' || task.status === 'queued'}
              <button
                type="button"
                class="btn-danger"
                disabled={busy}
                onclick={() =>
                  action(async () => {
                    tasksEpoch++;
                    task = await runner.cancel();
                    await load();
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
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .script-item-badge {
    font-size: 11px;
    padding: 1px 6px;
    border-radius: 999px;
    background: var(--color-panel-2);
    border: 1px solid var(--color-border-soft);
    color: var(--color-fg-muted);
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

  .fields,
  .run-panel {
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

  .field-heading {
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--color-fg-muted);
  }

  .section-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .section-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .mini-action {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 4px 8px;
    font-size: var(--text-meta);
  }

  .host-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .host-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 3px 8px;
    border-radius: 999px;
    border: 1px solid color-mix(in oklab, var(--color-accent) 35%, var(--color-border-soft));
    background: var(--color-accent-soft);
    color: var(--color-fg);
    font-size: var(--text-meta);
  }

  .host-chip.missing-chip {
    border-color: var(--color-danger);
    color: var(--color-danger);
    background: var(--color-danger-soft);
  }

  .chip-remove {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 0;
    padding: 1px;
    border-radius: 999px;
    background: transparent;
    color: inherit;
    cursor: pointer;
    opacity: 0.75;
  }

  .chip-remove:hover:not(:disabled) {
    opacity: 1;
    background: var(--color-surface-hover);
  }

  .host-picker-box {
    padding: 8px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-bg-soft);
  }

  .subpanel,
  .run-params-box {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px 12px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-bg-soft);
  }

  .subpanel-title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--color-fg);
  }

  .subtle-hint {
    margin: 0;
    font-size: 11px;
    color: var(--color-fg-muted);
    font-weight: 400;
  }

  .param-grid {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .param-row {
    display: grid;
    grid-template-columns: minmax(100px, 1fr) minmax(100px, 1fr) minmax(120px, 1.3fr) auto auto;
    gap: 6px;
    align-items: center;
  }

  .run-param-inputs {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: 8px;
  }

  .inline-check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-meta);
    color: var(--color-fg);
    cursor: pointer;
    user-select: none;
  }

  .mono-input {
    font-family: var(--font-mono);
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
    gap: 14px;
  }

  .run-timeout {
    width: 170px;
  }

  .run-sudo-toggle {
    min-height: 32px;
  }

  .run-btn {
    margin-left: auto;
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
    min-width: 220px;
  }

  .batch-targets {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .batch-target-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 8px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--color-border-soft);
    background: var(--color-bg-soft);
    color: var(--color-fg-muted);
    font: inherit;
    font-size: var(--text-meta);
    cursor: pointer;
  }

  .batch-target-pill:hover {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }

  .batch-target-pill.active {
    border-color: var(--color-accent);
    background: var(--color-surface-selected);
    color: var(--color-fg);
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
    .param-row {
      grid-template-columns: 1fr;
    }
  }
</style>
