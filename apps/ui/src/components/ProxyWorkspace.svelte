<script lang="ts">
  import { onMount } from 'svelte';
  import { Plus, RefreshCw, Save, Trash2, KeyRound } from '@lucide/svelte';
  import HostSelect from './HostSelect.svelte';
  import { profileChoices } from './HostChoiceList.svelte';
  import type { StoredProfile } from '../lib/types';
  import { newProxyResource, proxyConfig, networkError, type NetworkRpc, type ProxyResource, type ProxyConfig, type VaultMeta } from '../lib/networkResources';
  import { networkMessages, networkLocale, type NetworkLocale } from '../lib/networkMessages';

  let { rpc, profiles, onError, locale = networkLocale() }: { rpc: NetworkRpc; profiles: StoredProfile[]; onError: (message: string) => void; locale?: NetworkLocale } = $props();
  const m = $derived(networkMessages[locale]);
  let resources = $state<ProxyResource[]>([]);
  let draft = $state<ProxyResource | null>(null);
  let vault = $state<VaultMeta[]>([]);
  let busy = $state(false);
  let confirmDelete = $state(false);
  let error = $state('');
  const hostChoices = $derived(profileChoices(profiles, true));

  async function perform(action: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await action();
    } catch (e) {
      error = networkError(e);
      onError(error);
    } finally {
      busy = false;
    }
  }
  async function refresh() {
    resources = await rpc.call<ProxyResource[]>('proxy.list');
  }
  function edit(resource: ProxyResource) {
    draft = JSON.parse(JSON.stringify(resource));
    confirmDelete = false;
    error = '';
  }
  function changeKind(kind: ProxyConfig['kind']) {
    if (draft) draft.config = proxyConfig(kind, profiles.find((profile) => profile.kind === 'ssh')?.id);
  }
  async function save() {
    await perform(async () => {
      if (!draft || !draft.name.trim()) throw Error(m.invalid);
      await rpc.call('proxy.save', { resource: draft });
      await refresh();
      confirmDelete = false;
    });
  }
  async function remove() {
    await perform(async () => {
      if (!draft) return;
      await rpc.call('proxy.delete', { id: draft.id });
      draft = null;
      await refresh();
    });
  }
  onMount(() => {
    void perform(refresh);
    const onProxiesChanged = () => { void perform(refresh); };
    document.addEventListener('aerotab:proxies-changed', onProxiesChanged);
    return () => document.removeEventListener('aerotab:proxies-changed', onProxiesChanged);
  });
</script>

<section class="ws-shell network-workspace" aria-label={m.proxies}>
  <header class="ws-header">
    <div class="ws-header-text">
      <h1>{m.proxies}</h1>
      <p>{m.plainWarning}</p>
    </div>
    <div class="ws-header-actions">
      <button type="button" class="btn-secondary" disabled={busy} onclick={() => perform(refresh)}>
        <RefreshCw size={13} aria-hidden="true" />
        <span>{m.refresh}</span>
      </button>
      <button
        type="button"
        class="btn-primary"
        disabled={busy}
        onclick={() => {
          draft = newProxyResource();
          confirmDelete = false;
        }}
      >
        <Plus size={14} aria-hidden="true" />
        <span>{m.add}</span>
      </button>
    </div>
  </header>

  <div class="columns">
    <nav class="proxy-list" aria-label={m.proxies}>
      {#each resources as resource (resource.id)}
        <button type="button" class="proxy-item" class:selected={draft?.id === resource.id} disabled={busy} onclick={() => edit(resource)}>
          <strong>{resource.name}</strong>
          <small>{m[resource.config.kind]}</small>
        </button>
      {:else}
        <p class="list-empty">{m.empty}</p>
      {/each}
    </nav>

    <div class="editor-col">
      {#if error}
        <div role="alert" class="ws-banner ws-banner--danger">{error}</div>
      {/if}
      {#if busy}
        <p role="status" class="busy-hint">{m.busy}</p>
      {/if}

      {#if draft}
        <form
          class="ws-card proxy-form"
          onsubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          <label class="field">
            <span>{m.name}</span>
            <input class="input" required maxlength="256" bind:value={draft.name} disabled={busy} />
          </label>
          <label class="field">
            <span>{m.kind}</span>
            <select
              class="select"
              value={draft.config.kind}
              disabled={busy}
              onchange={(event) => changeKind(event.currentTarget.value as ProxyConfig['kind'])}
            >
              <option value="socks5">{m.socks5}</option>
              <option value="http_connect">{m.http_connect}</option>
              <option value="ssh_jump">{m.ssh_jump}</option>
            </select>
          </label>

          {#if draft.config.kind === 'ssh_jump'}
            <div class="field">
              <span>{m.profile}</span>
              <HostSelect
                choices={hostChoices}
                value={draft.config.profile_id}
                label={m.profile}
                placeholder={m.missingProfile}
                missingLabel={m.missingProfile}
                disabled={busy}
                onChange={(id) => {
                  if (draft?.config.kind === 'ssh_jump') draft.config.profile_id = id;
                }}
              />
            </div>
          {:else}
            <div class="pair">
              <label class="field">
                <span>{m.host}</span>
                <input class="input mono" required bind:value={draft.config.host} disabled={busy} />
              </label>
              <label class="field">
                <span>{m.port}</span>
                <input class="input mono" required type="number" min="1" max="65535" bind:value={draft.config.port} disabled={busy} />
              </label>
            </div>
            <div class="vault-row">
              <label class="field vault-select">
                <span>{m.vault}</span>
                <select class="select" bind:value={draft.config.vault_entry_id} disabled={busy}>
                  <option value={null}>{m.noAuth}</option>
                  {#if draft.config.vault_entry_id && !vault.some((entry) => entry.id === (draft?.config as { vault_entry_id?: string }).vault_entry_id)}
                    <option value={draft.config.vault_entry_id}>{draft.config.vault_entry_id}</option>
                  {/if}
                  {#each vault.filter((entry) => entry.kind === 'password') as entry (entry.id)}
                    <option value={entry.id}>{entry.label} — {entry.username ?? ''}</option>
                  {/each}
                </select>
              </label>
              <button
                type="button"
                class="btn-secondary"
                disabled={busy}
                onclick={() =>
                  perform(async () => {
                    vault = await rpc.call<VaultMeta[]>('vault.list');
                  })}
              >
                <KeyRound size={13} aria-hidden="true" />
                <span>{m.loadVault}</span>
              </button>
            </div>
            <p class="vault-hint">{m.vaultWarning}</p>
          {/if}

          <div class="actions">
            <button type="submit" class="btn-primary" disabled={busy}>
              <Save size={13} aria-hidden="true" />
              <span>{m.save}</span>
            </button>
            <button type="button" class="btn-secondary" disabled={busy} onclick={() => { draft = null; }}>{m.cancel}</button>
            <button
              type="button"
              class="btn-danger remove-btn"
              disabled={busy || !resources.some((r) => r.id === draft?.id)}
              onclick={() => { confirmDelete = true; }}
            >
              <Trash2 size={13} aria-hidden="true" />
              <span>{m.remove}</span>
            </button>
          </div>
        </form>

        {#if confirmDelete}
          <div role="alert" class="ws-banner ws-banner--danger">
            <span class="confirm-grow">{m.deleteWarning}</span>
            <button type="button" class="btn-danger" disabled={busy} onclick={remove}>{m.confirmDelete}</button>
            <button type="button" class="btn-secondary" disabled={busy} onclick={() => { confirmDelete = false; }}>{m.cancel}</button>
          </div>
        {/if}
      {:else}
        <div class="ws-empty">
          <p>{m.select}</p>
        </div>
      {/if}
    </div>
  </div>
</section>

<style>
  .columns {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(210px, 270px) minmax(0, 1fr);
    overflow: hidden;
  }

  .proxy-list {
    overflow-y: auto;
    padding: 12px 10px;
    background: var(--color-bg-soft);
    border-right: 1px solid var(--color-border-soft);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .proxy-item {
    display: flex;
    flex-direction: column;
    gap: 3px;
    width: 100%;
    padding: 9px 10px;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--color-fg);
    text-align: left;
    font: inherit;
    cursor: pointer;
    transition: background-color var(--duration-fast) ease, border-color var(--duration-fast) ease;
  }

  .proxy-item:hover:not(:disabled) {
    background: var(--color-surface-hover);
  }

  .proxy-item.selected {
    background: var(--color-surface-selected);
    border-color: color-mix(in oklab, var(--color-accent) 45%, var(--color-border-soft));
  }

  .proxy-item strong {
    font-size: var(--text-compact);
    font-weight: 600;
  }

  .proxy-item small {
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }

  .list-empty {
    margin: 8px 6px;
    color: var(--color-fg-muted);
    font-size: var(--text-compact);
  }

  .editor-col {
    overflow-y: auto;
    padding: 18px 20px 24px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    max-width: 720px;
    width: 100%;
  }

  .proxy-form {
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

  .pair {
    display: grid;
    grid-template-columns: 1fr 140px;
    gap: 10px;
  }

  .mono {
    font-family: var(--font-mono);
  }

  .vault-row {
    display: flex;
    align-items: flex-end;
    gap: 8px;
    flex-wrap: wrap;
  }

  .vault-select {
    flex: 1 1 220px;
  }

  .vault-hint {
    margin: 0;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    line-height: 1.5;
  }

  .actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    padding-top: 6px;
  }

  .remove-btn {
    margin-left: auto;
  }

  .confirm-grow {
    margin-right: auto;
  }

  .busy-hint {
    margin: 0;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }

  @media (max-width: 700px) {
    .columns {
      grid-template-columns: 1fr;
    }
    .proxy-list {
      max-height: 180px;
      border-right: 0;
      border-bottom: 1px solid var(--color-border-soft);
    }
    .pair {
      grid-template-columns: 1fr;
    }
  }
</style>
