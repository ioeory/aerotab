<script lang="ts">
  import { onMount } from 'svelte';
  import { Copy, FileText, Save, RotateCcw, Download, Upload, Trash2, Archive } from '@lucide/svelte';
  import type { RpcClient } from '../../../lib/rpc';
  import type { SettingEntry } from '../../../lib/types';
  import { i18n } from '../../../lib/i18n.svelte';
  import { appConfirm } from '../../../lib/confirm.svelte';
  import { applyStoredSettingsToUi } from '../../../lib/applyStoredSettings';
  import { notifyProfilesChanged } from '../../../lib/profileEvents';
  import { getNotesStore } from '../../../lib/notes.svelte';

  interface Props {
    rpc: RpcClient;
    onError: (msg: string) => void;
    onChanged?: () => void;
  }
  let { rpc, onError, onChanged }: Props = $props();

  let yamlText = $state('');
  let originalText = $state('');
  let busy = $state(false);
  let status = $state<string | null>(null);
  let replaceMode = $state(false);
  let settingsEntries = $state<SettingEntry[]>([]);
  let keysBusy = $state(false);
  let keysStatus = $state('');
  let dirty = $derived(yamlText !== originalText);

  // Full backup (settings + hotkeys + profiles + notes) state.
  let expSettings = $state(true);
  let expHotkeys = $state(true);
  let expProfiles = $state(true);
  let expNotes = $state(true);
  let expSecrets = $state(false);
  let backupBusy = $state(false);
  let backupStatus = $state<string | null>(null);

  interface BackupPreview {
    schemaVersion: number;
    appVersion: string;
    exportedAt: number;
    redactedSecrets: boolean;
    counts: { settings: number; hotkeys: number; profiles: number; notes: number; folders: number };
    conflicts: { settings: number; hotkeys: number; profiles: number; notes: number };
  }
  let importBundle = $state<unknown | null>(null);
  let importFileName = $state('');
  let importPreview = $state<BackupPreview | null>(null);
  let impSettings = $state(true);
  let impHotkeys = $state(true);
  let impProfiles = $state(true);
  let impNotes = $state(true);
  let importMode = $state<'merge' | 'overwrite' | 'replace'>('merge');

  async function exportBackupBundle() {
    backupBusy = true;
    backupStatus = null;
    try {
      const res = await rpc.call<{
        bundle: unknown;
        counts: { settings: number; hotkeys: number; profiles: number; notes: number; folders: number };
      }>('backup.export', {
        includeSettings: expSettings,
        includeHotkeys: expHotkeys,
        includeProfiles: expProfiles,
        includeNotes: expNotes,
        includeSecrets: expSecrets,
      });
      const json = JSON.stringify(res.bundle, null, 2);
      const blob = new Blob([json], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      const stamp = new Date().toISOString().slice(0, 10).replace(/-/g, '');
      a.href = url;
      a.download = `aerotab-backup-${stamp}.json`;
      a.click();
      URL.revokeObjectURL(url);
      backupStatus = i18n.t('backup.exportDone', {
        profiles: res.counts.profiles,
        settings: res.counts.settings,
        notes: res.counts.notes,
      });
    } catch (e) {
      onError(`backup export: ${(e as Error).message}`);
    } finally {
      backupBusy = false;
    }
  }

  function handleImportBackupFile(ev: Event) {
    const input = ev.target as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    backupBusy = true;
    backupStatus = null;
    const reader = new FileReader();
    reader.onload = async () => {
      try {
        const parsed = JSON.parse(String(reader.result ?? ''));
        const preview = await rpc.call<BackupPreview>('backup.preview', { bundle: parsed });
        importBundle = parsed;
        importFileName = file.name;
        importPreview = preview;
        impSettings = preview.counts.settings > 0;
        impHotkeys = preview.counts.hotkeys > 0;
        impProfiles = preview.counts.profiles > 0;
        impNotes = preview.counts.notes > 0 || preview.counts.folders > 0;
      } catch (e) {
        importBundle = null;
        importPreview = null;
        onError(`backup preview: ${(e as Error).message}`);
      } finally {
        backupBusy = false;
      }
    };
    reader.readAsText(file);
  }

  function clearImportPreview() {
    importBundle = null;
    importFileName = '';
    importPreview = null;
  }

  async function applyBackupImport() {
    if (!importBundle || !importPreview) return;
    if (importMode === 'replace') {
      const ok = await appConfirm(i18n.t('backup.replaceConfirm'), {
        danger: true,
        confirmLabel: i18n.t('backup.importBtn'),
      });
      if (!ok) return;
    }
    backupBusy = true;
    backupStatus = null;
    try {
      const res = await rpc.call<{
        applied: {
          settings: number;
          hotkeys: number;
          profilesAdded: number;
          profilesUpdated: number;
          profilesSkipped: number;
          notesAdded: number;
          notesUpdated: number;
          notesSkipped: number;
        };
      }>('backup.import', {
        bundle: JSON.parse(JSON.stringify(importBundle)),
        includeSettings: impSettings,
        includeHotkeys: impHotkeys,
        includeProfiles: impProfiles,
        includeNotes: impNotes,
        mode: importMode,
      });
      clearImportPreview();
      if (impSettings || impHotkeys) {
        await applyStoredSettingsToUi(rpc).catch(() => {});
        onChanged?.();
        await reload();
      }
      if (impProfiles) {
        notifyProfilesChanged();
      }
      if (impNotes) {
        await getNotesStore(rpc).refresh().catch(() => {});
      }
      backupStatus = i18n.t('backup.importDone', {
        profilesAdded: res.applied.profilesAdded,
        profilesUpdated: res.applied.profilesUpdated,
        settings: res.applied.settings + res.applied.hotkeys,
        notesAdded: res.applied.notesAdded,
        notesUpdated: res.applied.notesUpdated,
      });
    } catch (e) {
      onError(`backup import: ${(e as Error).message}`);
    } finally {
      backupBusy = false;
    }
  }

  function settingSummary(value: unknown): string {
    if (value == null) return String(value);
    if (typeof value === 'string') return value;
    try {
      const text = JSON.stringify(value);
      return text.length > 120 ? `${text.slice(0, 120)}…` : text;
    } catch {
      return String(value);
    }
  }

  async function loadSettingsEntries() {
    keysBusy = true;
    try {
      const entries = await rpc.call<SettingEntry[]>('settings.all', {});
      settingsEntries = entries.sort((a, b) => a.key.localeCompare(b.key));
      keysStatus = `${settingsEntries.length} key${settingsEntries.length === 1 ? '' : 's'}`;
    } catch (e) {
      onError(`settings all: ${(e as Error).message}`);
    } finally {
      keysBusy = false;
    }
  }

  async function reload() {
    busy = true;
    status = null;
    try {
      const r = await rpc.call<{ yaml: string }>('settings.dumpYaml', {});
      yamlText = r.yaml ?? '';
      originalText = yamlText;
      await loadSettingsEntries();
    } catch (e) {
      onError(`dump yaml: ${(e as Error).message}`);
    } finally {
      busy = false;
    }
  }

  async function save() {
    busy = true;
    status = null;
    try {
      const r = await rpc.call<{ written: number }>('settings.loadYaml', {
        yaml: yamlText,
        replace: replaceMode,
      });
      originalText = yamlText;
      status = `Wrote ${r.written} key${r.written === 1 ? '' : 's'}.`;
      onChanged?.();
      await loadSettingsEntries();
    } catch (e) {
      onError(`load yaml: ${(e as Error).message}`);
    } finally {
      busy = false;
    }
  }

  function discard() {
    yamlText = originalText;
    status = 'Discarded changes.';
  }

  function downloadFile() {
    const blob = new Blob([yamlText], { type: 'text/yaml' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'aerotab-config.yaml';
    a.click();
    URL.revokeObjectURL(url);
  }

  function uploadFile(ev: Event) {
    const input = ev.target as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      yamlText = String(reader.result ?? '');
      status = `Loaded ${file.name} into editor — review then Save.`;
    };
    reader.readAsText(file);
    input.value = '';
  }

  async function copySetting(entry: SettingEntry) {
    try {
      await navigator.clipboard.writeText(JSON.stringify(entry.value, null, 2));
      keysStatus = `copied ${entry.key}`;
    } catch (e) {
      onError(`copy setting: ${(e as Error).message}`);
    }
  }

  async function removeSetting(entry: SettingEntry) {
    if (!(await appConfirm(i18n.t('configFile.removeKeyConfirm', { key: entry.key }), { danger: true, confirmLabel: i18n.t('common.delete') }))) return;
    keysBusy = true;
    try {
      const r = await rpc.call<{ removed: boolean }>('settings.remove', { key: entry.key });
      keysStatus = r.removed ? `removed ${entry.key}` : `${entry.key} was not present`;
      onChanged?.();
      await reload();
    } catch (e) {
      onError(`remove setting: ${(e as Error).message}`);
    } finally {
      keysBusy = false;
    }
  }

  onMount(reload);
</script>

<div class="settings-section">
  <h2 class="flex items-center gap-2"><Archive size={16} /> {i18n.t('backup.title')}</h2>
  <p class="text-[12.5px] text-[var(--color-fg-muted)] mb-3">{i18n.t('backup.desc')}</p>

  <div class="backup-card">
    <div class="backup-col">
      <div class="backup-col-title">{i18n.t('backup.exportSection')}</div>
      <div class="backup-checks">
        <label class="backup-check"><input type="checkbox" bind:checked={expSettings} /> {i18n.t('backup.optSettings')}</label>
        <label class="backup-check"><input type="checkbox" bind:checked={expHotkeys} /> {i18n.t('backup.optHotkeys')}</label>
        <label class="backup-check"><input type="checkbox" bind:checked={expProfiles} /> {i18n.t('backup.optProfiles')}</label>
        <label class="backup-check"><input type="checkbox" bind:checked={expNotes} /> {i18n.t('backup.optNotes')}</label>
        {#if expProfiles}
          <label class="backup-check danger"><input type="checkbox" bind:checked={expSecrets} /> {i18n.t('backup.optSecrets')}</label>
        {/if}
      </div>
      <button
        class="btn-primary mt-2"
        onclick={exportBackupBundle}
        disabled={backupBusy || (!expSettings && !expHotkeys && !expProfiles && !expNotes)}
      >
        <Download size={14} /> {i18n.t('backup.exportBtn')}
      </button>
    </div>

    <div class="backup-col">
      <div class="backup-col-title">{i18n.t('backup.importSection')}</div>
      <label class="btn-secondary cursor-pointer">
        <Upload size={14} /> {i18n.t('backup.chooseFile')}
        <input type="file" accept=".json,application/json" class="hidden" onchange={handleImportBackupFile} disabled={backupBusy} />
      </label>

      {#if importPreview}
        <div class="backup-preview">
          <div class="text-[12px] font-medium text-[var(--color-fg)] truncate" title={importFileName}>{importFileName}</div>
          <div class="text-[11.5px] text-[var(--color-fg-muted)] mt-1">
            {i18n.t('backup.previewSummary', {
              version: importPreview.appVersion || String(importPreview.schemaVersion),
              profiles: importPreview.counts.profiles,
              profileConflicts: importPreview.conflicts.profiles,
              settings: importPreview.counts.settings,
              settingConflicts: importPreview.conflicts.settings,
              notes: importPreview.counts.notes,
              noteConflicts: importPreview.conflicts.notes,
            })}
          </div>
          {#if importPreview.redactedSecrets}
            <div class="text-[11px] text-[var(--color-fg-muted)] mt-1">{i18n.t('backup.previewRedacted')}</div>
          {/if}
          <div class="backup-checks mt-2">
            {#if importPreview.counts.settings > 0}
              <label class="backup-check"><input type="checkbox" bind:checked={impSettings} /> {i18n.t('backup.optSettings')} ({importPreview.counts.settings})</label>
            {/if}
            {#if importPreview.counts.hotkeys > 0}
              <label class="backup-check"><input type="checkbox" bind:checked={impHotkeys} /> {i18n.t('backup.optHotkeys')}</label>
            {/if}
            {#if importPreview.counts.profiles > 0}
              <label class="backup-check"><input type="checkbox" bind:checked={impProfiles} /> {i18n.t('backup.optProfiles')} ({importPreview.counts.profiles})</label>
            {/if}
            {#if importPreview.counts.notes > 0 || importPreview.counts.folders > 0}
              <label class="backup-check"><input type="checkbox" bind:checked={impNotes} /> {i18n.t('backup.optNotes')} ({importPreview.counts.notes})</label>
            {/if}
          </div>
          <label class="flex items-center gap-2 mt-2 text-[12px]">
            <span class="text-[var(--color-fg-muted)]">{i18n.t('backup.modeLabel')}</span>
            <select class="backup-select" bind:value={importMode}>
              <option value="merge">{i18n.t('backup.modeMerge')}</option>
              <option value="overwrite">{i18n.t('backup.modeOverwrite')}</option>
              <option value="replace">{i18n.t('backup.modeReplace')}</option>
            </select>
          </label>
          <div class="flex items-center gap-2 mt-2.5">
            <button
              class="btn-primary"
              onclick={applyBackupImport}
              disabled={backupBusy || (!impSettings && !impHotkeys && !impProfiles && !impNotes)}
            >
              <Upload size={14} /> {i18n.t('backup.importBtn')}
            </button>
            <button class="btn-secondary" onclick={clearImportPreview} disabled={backupBusy}>
              {i18n.t('backup.clearPreview')}
            </button>
          </div>
        </div>
      {/if}
    </div>
  </div>
  {#if backupStatus}
    <div class="mt-2 mb-4 text-[12px] text-[var(--color-accent)]">{backupStatus}</div>
  {/if}

  <h2 class="flex items-center gap-2 mt-5"><FileText size={16} /> Config file</h2>
  <p class="text-[12.5px] text-[var(--color-fg-muted)] mb-3">
    The full settings document in YAML. Edit any value and click <strong>Save</strong>
    to apply. When <em>Replace all</em> is enabled, keys missing from the
    document will be removed.
  </p>

  <div class="flex items-center gap-2 mb-2 flex-wrap">
    <button class="btn-primary" onclick={save} disabled={busy || !dirty}>
      <Save size={14} /> Save
    </button>
    <button class="btn-secondary" onclick={discard} disabled={busy || !dirty}>
      <RotateCcw size={14} /> Discard
    </button>
    <button class="btn-secondary" onclick={reload} disabled={busy}>
      <RotateCcw size={14} /> Reload
    </button>
    <button class="btn-secondary" onclick={downloadFile} disabled={busy}>
      <Download size={14} /> Export
    </button>
    <label class="btn-secondary cursor-pointer">
      <Upload size={14} /> Import
      <input type="file" accept=".yaml,.yml,text/yaml" class="hidden" onchange={uploadFile} />
    </label>
    <label class="flex items-center gap-1.5 text-[12px] ml-auto">
      <input type="checkbox" bind:checked={replaceMode} />
      Replace all (remove missing keys)
    </label>
  </div>

  <textarea
    class="config-editor"
    bind:value={yamlText}
    spellcheck="false"
    placeholder="# settings store is empty"
  ></textarea>

  <div class="mt-2 text-[11.5px] text-[var(--color-fg-muted)] flex items-center gap-3">
    {#if dirty}<span class="text-[var(--color-accent)]">Unsaved changes</span>{/if}
    {#if status}<span>{status}</span>{/if}
  </div>

  <div class="section-h mt-5">Settings keys</div>
  <div class="flex items-center gap-2 mb-2">
    <button class="btn-secondary" onclick={loadSettingsEntries} disabled={keysBusy}>
      <RotateCcw size={14} /> Refresh keys
    </button>
    {#if keysStatus}<span class="text-[11.5px] text-[var(--color-fg-muted)]">{keysStatus}</span>{/if}
  </div>
  <div class="settings-key-list">
    {#if settingsEntries.length === 0}
      <div class="settings-key-empty">No settings keys stored.</div>
    {:else}
      {#each settingsEntries as entry (entry.key)}
        <div class="settings-key-row">
          <div class="min-w-0 flex-1">
            <div class="text-[12px] text-[var(--color-fg)] font-mono truncate">{entry.key}</div>
            <div class="text-[10.5px] text-[var(--color-fg-muted)] truncate">{settingSummary(entry.value)}</div>
          </div>
          <button class="btn-secondary !px-2" onclick={() => copySetting(entry)} disabled={keysBusy}
                  title="Copy value" aria-label="Copy value">
            <Copy size={12} />
          </button>
          <button class="btn-secondary danger !px-2" onclick={() => removeSetting(entry)} disabled={keysBusy}
                  title="Remove setting" aria-label="Remove setting">
            <Trash2 size={12} />
          </button>
        </div>
      {/each}
    {/if}
  </div>
</div>

<style>
  .config-editor {
    width: 100%;
    min-height: 460px;
    padding: 10px 12px;
    font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
    font-size: 12.5px;
    line-height: 1.45;
    background: var(--color-bg-soft);
    color: var(--color-fg);
    border: 1px solid var(--color-border);
    border-radius: 6px;
    resize: vertical;
    tab-size: 2;
  }
  .config-editor:focus {
    outline: none;
    border-color: var(--color-accent);
  }
  .btn-primary,
  .btn-secondary {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 10px;
    font-size: 12px;
    border-radius: 4px;
    border: 1px solid var(--color-border);
  }
  .btn-primary {
    background: var(--color-accent);
    color: #fff;
    border-color: var(--color-accent);
  }
  .btn-primary:disabled,
  .btn-secondary:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  .btn-secondary {
    background: var(--color-bg-soft);
    color: var(--color-fg);
  }
  .btn-secondary.danger { color: var(--color-danger); }
  .settings-key-list {
    border: 1px solid var(--color-border-soft);
    border-radius: 6px;
    overflow: hidden;
  }
  .settings-key-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 7px 8px;
    border-top: 1px solid var(--color-border-soft);
    background: var(--color-panel-2);
  }
  .settings-key-row:first-child { border-top: 0; }
  .settings-key-empty {
    padding: 10px;
    color: var(--color-fg-muted);
    font-style: italic;
  }
  .backup-card {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: 14px;
    padding: 12px;
    border: 1px solid var(--color-border);
    border-radius: 6px;
    background: var(--color-bg-soft);
    margin-bottom: 8px;
  }
  .backup-col {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    min-width: 0;
  }
  .backup-col-title {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--color-fg);
    margin-bottom: 8px;
  }
  .backup-checks {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12px;
    color: var(--color-fg);
  }
  .backup-check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
  }
  .backup-check.danger {
    color: var(--color-danger);
  }
  .backup-preview {
    width: 100%;
    margin-top: 10px;
    padding: 10px;
    border: 1px solid var(--color-border-soft);
    border-radius: 5px;
    background: var(--color-panel-2);
  }
  .backup-select {
    flex: 1;
    min-width: 0;
    padding: 3px 6px;
    font-size: 12px;
    border-radius: 4px;
    border: 1px solid var(--color-border);
    background: var(--color-bg-soft);
    color: var(--color-fg);
  }
</style>
