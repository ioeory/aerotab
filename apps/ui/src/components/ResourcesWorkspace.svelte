<script lang="ts">
  import { onMount } from 'svelte';
  import { Plus, RefreshCw, Download, Trash2, Pencil } from '@lucide/svelte';
  import type { RpcClient } from '../lib/rpc';
  import type { KnownHostEntry, StoredProfile } from '../lib/types';
  import VaultSection from './settings/sections/VaultSection.svelte';
  import { diagnostics, exportDiagnosticPack, type DiagnosticCategory, type DiagnosticLevel } from '../lib/diagnostics.svelte';
  import { hostKeyFingerprint, notifyResource, subscribeResource } from '../lib/resourceEvents';
  import { resourceText as t } from '../lib/resourceMessages';
  import { appConfirm } from '../lib/confirm.svelte';

  interface Props {
    rpc: RpcClient;
    profiles: StoredProfile[];
    onError: (message: string) => void;
    section?: 'vault' | 'known-hosts' | 'logs';
    buildId?: string;
    coreVersion?: string | null;
  }
  let { rpc, profiles: _profiles, onError, section = 'vault', buildId = 'resources', coreVersion = null }: Props = $props();
  let hosts = $state<(KnownHostEntry & { fingerprint: string })[]>([]);
  let busy = $state(false);
  let loaded = $state(false);
  let loadError = $state('');
  let editor = $state(false);
  let host = $state('');
  let publicKey = $state('');
  let confirmed = $state(false);
  let expected = $state<KnownHostEntry | null>(null);
  let proposedFingerprint = $state('');
  let category = $state<DiagnosticCategory | ''>('');
  let level = $state<DiagnosticLevel | ''>('');
  const categories: DiagnosticCategory[] = ['connection', 'sync', 'transfer', 'profile', 'workspace', 'settings', 'update', 'app'];
  const levels: DiagnosticLevel[] = ['info', 'warn', 'error'];
  const events = $derived(
    diagnostics.events
      .filter((event) => (!category || event.category === category) && (!level || event.level === level))
      .toReversed(),
  );
  let generation = 0;

  async function refresh() {
    const request = ++generation;
    busy = true;
    loadError = '';
    try {
      const list = await rpc.call<KnownHostEntry[]>('ssh.knownHosts.list', {});
      const rows = await Promise.all(list.map(async (entry) => ({ ...entry, fingerprint: await hostKeyFingerprint(entry.key_b64).catch(() => '—') })));
      if (request === generation) {
        hosts = rows;
        loaded = true;
      }
    } catch (error) {
      if (request === generation) {
        loaded = false;
        loadError = String(error);
        onError(loadError);
      }
    } finally {
      if (request === generation) busy = false;
    }
  }
  function begin(entry?: KnownHostEntry) {
    ++fingerprintGeneration;
    expected = entry ? { ...entry } : null;
    host = entry?.host ?? '';
    publicKey = '';
    confirmed = false;
    proposedFingerprint = '';
    editor = true;
  }
  let fingerprintGeneration = 0;
  async function preview(value: string) {
    publicKey = value;
    confirmed = false;
    proposedFingerprint = '';
    const request = ++fingerprintGeneration;
    const parts = value.trim().split(/\s+/);
    const fingerprint = await hostKeyFingerprint(parts[1] ?? '').catch(() => '');
    if (request === fingerprintGeneration) proposedFingerprint = fingerprint;
  }
  async function save() {
    if (!confirmed || busy || !loaded) return;
    const parts = publicKey.trim().split(/\s+/);
    if (!host.trim() || parts.length < 2 || !proposedFingerprint) {
      onError(t('invalidKey'));
      return;
    }
    busy = true;
    try {
      await rpc.call('ssh.knownHosts.put', {
        host: host.trim(),
        key_type: parts[0],
        key_b64: parts[1],
        expected: expected ? { key_type: expected.key_type, key_b64: expected.key_b64 } : null,
      });
      editor = false;
      publicKey = '';
      notifyResource('knownHosts');
    } catch (error) {
      onError(String(error));
    } finally {
      busy = false;
    }
  }
  async function remove(entry: KnownHostEntry) {
    if (!(await appConfirm(`${entry.host}\n${t('confirmDelete')}`, { danger: true, confirmLabel: t('remove') }))) return;
    busy = true;
    try {
      await rpc.call('ssh.knownHosts.remove', { host: entry.host });
      notifyResource('knownHosts');
    } catch (error) {
      onError(String(error));
    } finally {
      busy = false;
    }
  }
  async function clear() {
    if (await appConfirm(t('confirmClear'), { danger: true, confirmLabel: t('clear') })) diagnostics.clear();
  }
  async function exportLogs() {
    try {
      await exportDiagnosticPack(buildId, coreVersion);
    } catch (error) {
      onError(String(error));
    }
  }
  onMount(() => {
    void refresh();
    const stop = subscribeResource('knownHosts', () => {
      void refresh();
    });
    return () => {
      stop();
      ++generation;
      ++fingerprintGeneration;
    };
  });
</script>

<section class="ws-shell resource-workspace" aria-label={section === 'vault' ? t('vault') : section === 'logs' ? t('logs') : t('knownHosts')}>
  {#if section === 'vault'}
    <div class="vault-scroll">
      <div class="vault-container">
        <VaultSection {rpc} {onError} />
      </div>
    </div>
  {:else if section === 'known-hosts'}
    <header class="ws-header">
      <div class="ws-header-text">
        <h1>{t('knownHosts')}</h1>
        <p>{t('trustHint')}</p>
      </div>
      <div class="ws-header-actions">
        <button type="button" class="btn-secondary" onclick={refresh} disabled={busy}>
          <RefreshCw size={13} aria-hidden="true" />
          <span>{t('refresh')}</span>
        </button>
        <button type="button" class="btn-primary" onclick={() => begin()} disabled={busy || !loaded}>
          <Plus size={14} aria-hidden="true" />
          <span>{t('add')}</span>
        </button>
      </div>
    </header>

    <div class="ws-body">
      {#if loadError}
        <div class="ws-banner ws-banner--danger" role="alert">{loadError}</div>
      {/if}

      {#if editor}
        <form
          class="ws-card host-form"
          onsubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          <label class="field">
            <span>{t('host')}</span>
            <input class="input mono" bind:value={host} oninput={() => { confirmed = false; }} disabled={!!expected || busy} required placeholder="example.com:22" />
          </label>
          <label class="field">
            <span>{t('key')}</span>
            <textarea class="input mono" bind:value={publicKey} oninput={(event) => void preview(event.currentTarget.value)} rows="3" disabled={busy} required></textarea>
          </label>
          <p class="fingerprint-preview">
            <span>{t('fingerprint')}:</span>
            <code>{proposedFingerprint || '—'}</code>
          </p>
          <label class="confirm-row">
            <input type="checkbox" bind:checked={confirmed} disabled={!proposedFingerprint || busy} />
            <span>{t('confirmTrust')}</span>
          </label>
          <div class="form-actions">
            <button type="submit" class="btn-primary" disabled={!confirmed || !proposedFingerprint || busy}>{expected ? t('replace') : t('save')}</button>
            <button type="button" class="btn-secondary" onclick={() => { editor = false; publicKey = ''; }} disabled={busy}>{t('cancel')}</button>
          </div>
        </form>
      {/if}

      {#if hosts.length === 0 && loaded}
        <div class="ws-empty">
          <p>{t('empty')}</p>
        </div>
      {:else}
        <ul class="host-list">
          {#each hosts as entry (entry.host)}
            <li class="ws-card host-row">
              <div class="host-meta">
                <div class="host-title-row">
                  <strong>{entry.host}</strong>
                  <span class="ws-badge mono">{entry.key_type}</span>
                </div>
                <code class="fingerprint">{entry.fingerprint}</code>
              </div>
              <div class="row-actions">
                <button type="button" class="btn-secondary" onclick={() => begin(entry)} disabled={busy}>
                  <Pencil size={13} aria-hidden="true" />
                  <span>{t('replace')}</span>
                </button>
                <button type="button" class="btn-danger" onclick={() => remove(entry)} disabled={busy}>
                  <Trash2 size={13} aria-hidden="true" />
                  <span>{t('remove')}</span>
                </button>
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {:else}
    <header class="ws-header">
      <div class="ws-header-text">
        <h1>{t('logs')}</h1>
        <p>{t('logsHint')}</p>
      </div>
      <div class="ws-header-actions">
        <button type="button" class="btn-secondary" onclick={exportLogs}>
          <Download size={13} aria-hidden="true" />
          <span>{t('export')}</span>
        </button>
        <button type="button" class="btn-danger" onclick={clear} disabled={!diagnostics.events.length}>
          <Trash2 size={13} aria-hidden="true" />
          <span>{t('clear')}</span>
        </button>
      </div>
    </header>

    <div class="ws-toolbar">
      <label class="filter-label">
        <span>{t('category')}</span>
        <select class="filter-select" bind:value={category}>
          <option value="">{t('all')}</option>
          {#each categories as value}
            <option {value}>{value}</option>
          {/each}
        </select>
      </label>
      <label class="filter-label">
        <span>{t('level')}</span>
        <select class="filter-select" bind:value={level}>
          <option value="">{t('all')}</option>
          {#each levels as value}
            <option {value}>{value}</option>
          {/each}
        </select>
      </label>
    </div>

    <div class="ws-body">
      {#if !events.length}
        <div class="ws-empty">
          <p>{t('empty')}</p>
        </div>
      {:else}
        <div class="logs">
          {#each events as event (event.id)}
            <details class="log-entry">
              <summary class="log-summary">
                <time class="log-time" datetime={event.ts}>{new Date(event.ts).toLocaleString()}</time>
                <span class="ws-badge">{event.category}</span>
                <span class="ws-badge" class:ws-badge--danger={event.level === 'error'}>{event.level}</span>
                <span class="message">{event.message}</span>
              </summary>
              <dl class="log-detail">
                <dt>{t('details')}</dt>
                <dd>
                  <code class="log-source">{event.source}</code>
                  <pre class="log-pre">{event.message}</pre>
                </dd>
              </dl>
            </details>
          {/each}
        </div>
      {/if}
    </div>
  {/if}
</section>

<style>
  .vault-scroll {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 20px 24px 32px;
  }

  .vault-container {
    max-width: 820px;
    margin-inline: auto;
  }

  .ws-body {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 16px 20px 24px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .host-form {
    max-width: 780px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: var(--text-meta);
    font-weight: 500;
    color: var(--color-fg-muted);
  }

  .mono {
    font-family: var(--font-mono);
  }

  .fingerprint-preview {
    margin: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }

  .fingerprint-preview code {
    font-family: var(--font-mono);
    color: var(--color-fg);
    overflow-wrap: anywhere;
  }

  .confirm-row {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--text-compact);
    color: var(--color-fg);
    cursor: pointer;
  }

  .form-actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .host-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-width: 960px;
  }

  .host-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    padding: 12px 14px;
  }

  .host-meta {
    flex: 1 1 280px;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .host-title-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .host-title-row strong {
    font-family: var(--font-mono);
    font-size: var(--text-compact);
    font-weight: 600;
    color: var(--color-fg);
  }

  .fingerprint {
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    overflow-wrap: anywhere;
  }

  .row-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .filter-label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }

  .filter-select {
    min-height: 30px;
    padding: 4px 8px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-bg);
    color: var(--color-fg);
    font: inherit;
    font-size: var(--text-compact);
  }

  .logs {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .log-entry {
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-panel);
    padding: 8px 12px;
  }

  .log-summary {
    cursor: pointer;
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: var(--text-meta);
  }

  .log-time {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
    color: var(--color-fg-muted);
    flex-shrink: 0;
  }

  .message {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex: 1;
    color: var(--color-fg);
  }

  .log-detail {
    margin: 10px 0 0;
    padding-top: 8px;
    border-top: 1px solid var(--color-border-soft);
  }

  .log-detail dt {
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--color-fg-muted);
    margin-bottom: 4px;
  }

  .log-detail dd {
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .log-source {
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    color: var(--color-accent-text);
  }

  .log-pre {
    margin: 0;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    padding: 8px 10px;
    border-radius: var(--radius-xs);
    background: var(--color-bg);
    border: 1px solid var(--color-border-soft);
  }
</style>
