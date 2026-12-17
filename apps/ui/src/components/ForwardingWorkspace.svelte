<script lang="ts">
  import { onMount } from 'svelte';
  import { Plus, RefreshCw, Play, Square, Save, Trash2 } from '@lucide/svelte';
  import HostSelect from './HostSelect.svelte';
  import { profileChoices } from './HostChoiceList.svelte';
  import type { StoredProfile } from '../lib/types';
  import { newForwardingRule, networkError, type NetworkRpc, type ForwardingRule, type ForwardingInstance } from '../lib/networkResources';
  import { networkMessages, networkLocale, type NetworkLocale } from '../lib/networkMessages';

  let { rpc, profiles, onError, locale = networkLocale() }: { rpc: NetworkRpc; profiles: StoredProfile[]; onError: (message: string) => void; locale?: NetworkLocale } = $props();
  const m = $derived(networkMessages[locale]);
  let rules = $state<ForwardingRule[]>([]);
  let instances = $state<ForwardingInstance[]>([]);
  let draft = $state<ForwardingRule | null>(null);
  let busy = $state(false);
  let error = $state('');
  let confirmDelete = $state(false);
  const hostChoices = $derived(profileChoices(profiles, true));
  const instance = $derived(instances.find((item) => item.rule_id === draft?.id));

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
    const [nextRules, nextInstances] = await Promise.all([
      rpc.call<ForwardingRule[]>('forwarding.list'),
      rpc.call<ForwardingInstance[]>('forwarding.running'),
    ]);
    rules = nextRules;
    instances = nextInstances;
  }
  function edit(rule: ForwardingRule) {
    draft = JSON.parse(JSON.stringify(rule));
    confirmDelete = false;
    error = '';
  }
  async function save() {
    await perform(async () => {
      if (!draft || !draft.name.trim() || !draft.profile_id) throw Error(m.invalid);
      await rpc.call('forwarding.save', { rule: draft });
      await refresh();
    });
  }
  async function toggle() {
    await perform(async () => {
      if (!draft) return;
      await rpc.call(instance ? 'forwarding.stop' : 'forwarding.start', { id: draft.id });
      await refresh();
    });
  }
  async function remove() {
    await perform(async () => {
      if (!draft) return;
      await rpc.call('forwarding.delete', { id: draft.id });
      draft = null;
      await refresh();
    });
  }
  onMount(() => {
    void perform(refresh);
    const onForwardingChanged = () => { void perform(refresh); };
    document.addEventListener('aerotab:forwarding-changed', onForwardingChanged);
    return () => document.removeEventListener('aerotab:forwarding-changed', onForwardingChanged);
  });
</script>

<section class="ws-shell network-workspace" aria-label={m.forwarding}>
  <header class="ws-header">
    <div class="ws-header-text">
      <h1>{m.forwarding}</h1>
      <p>{m.rulesWarning}</p>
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
          draft = newForwardingRule(profiles.find((profile) => profile.kind === 'ssh')?.id);
          confirmDelete = false;
        }}
      >
        <Plus size={14} aria-hidden="true" />
        <span>{m.add}</span>
      </button>
    </div>
  </header>

  <div class="columns">
    <nav class="rule-list" aria-label={m.forwarding}>
      {#each rules as rule (rule.id)}
        {@const activeInstance = instances.some((item) => item.rule_id === rule.id)}
        <button type="button" class="rule-item" class:selected={draft?.id === rule.id} disabled={busy} onclick={() => edit(rule)}>
          <div class="rule-item-head">
            <strong>{rule.name}</strong>
            <span class="ws-badge" class:ws-badge--live={activeInstance}>{activeInstance ? m.running : m.stopped}</span>
          </div>
          <small>{m[rule.kind]}</small>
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
          class="ws-card rule-form"
          onsubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          <label class="field">
            <span>{m.name}</span>
            <input class="input" required maxlength="256" bind:value={draft.name} disabled={busy} />
          </label>
          <div class="field">
            <span>{m.profile}</span>
            <HostSelect
              choices={hostChoices}
              value={draft.profile_id}
              label={m.profile}
              placeholder={m.missingProfile}
              missingLabel={m.missingProfile}
              disabled={busy}
              onChange={(id) => {
                if (draft) draft.profile_id = id;
              }}
            />
          </div>
          <label class="field">
            <span>{m.kind}</span>
            <select class="select" bind:value={draft.kind} disabled={busy}>
              <option value="local">{m.local}</option>
              <option value="remote">{m.remote}</option>
              <option value="dynamic">{m.dynamic}</option>
            </select>
          </label>
          <div class="pair">
            <label class="field">
              <span>{m.bindHost}</span>
              <input class="input mono" required bind:value={draft.bind_host} disabled={busy} />
            </label>
            <label class="field">
              <span>{m.bindPort}</span>
              <input class="input mono" required type="number" min="0" max="65535" bind:value={draft.bind_port} disabled={busy} />
            </label>
          </div>
          {#if !['127.0.0.1', '::1'].includes(draft.bind_host)}
            <p class="ws-banner ws-banner--warn">{m.nonLoopback}</p>
          {/if}
          {#if draft.kind !== 'dynamic'}
            <div class="pair">
              <label class="field">
                <span>{m.targetHost}</span>
                <input class="input mono" required bind:value={draft.target_host} disabled={busy} />
              </label>
              <label class="field">
                <span>{m.targetPort}</span>
                <input class="input mono" required type="number" min="1" max="65535" bind:value={draft.target_port} disabled={busy} />
              </label>
            </div>
          {/if}
          <div class="actions">
            <button type="submit" class="btn-primary" disabled={busy}>
              <Save size={13} aria-hidden="true" />
              <span>{m.save}</span>
            </button>
            <button
              type="button"
              class={instance ? 'btn-danger' : 'btn-secondary'}
              disabled={busy || !rules.some((r) => r.id === draft?.id)}
              onclick={toggle}
            >
              {#if instance}
                <Square size={12} aria-hidden="true" />
                <span>{m.stop}</span>
              {:else}
                <Play size={12} aria-hidden="true" />
                <span>{m.start}</span>
              {/if}
            </button>
            <button type="button" class="btn-secondary" disabled={busy} onclick={() => { draft = null; }}>{m.cancel}</button>
            <button
              type="button"
              class="btn-danger remove-btn"
              disabled={busy || !!instance || !rules.some((r) => r.id === draft?.id)}
              onclick={() => { confirmDelete = true; }}
            >
              <Trash2 size={13} aria-hidden="true" />
              <span>{m.remove}</span>
            </button>
          </div>
        </form>

        {#if instance}
          <p role="status" class="ws-banner ws-banner--accent mono-status">
            {m.runtime}: {instance.tunnel.bind_host}:{instance.tunnel.bind_port} · {instance.tunnel.status}
          </p>
        {/if}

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

  .rule-list {
    overflow-y: auto;
    padding: 12px 10px;
    background: var(--color-bg-soft);
    border-right: 1px solid var(--color-border-soft);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .rule-item {
    display: flex;
    flex-direction: column;
    gap: 4px;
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

  .rule-item:hover:not(:disabled) {
    background: var(--color-surface-hover);
  }

  .rule-item.selected {
    background: var(--color-surface-selected);
    border-color: color-mix(in oklab, var(--color-accent) 45%, var(--color-border-soft));
  }

  .rule-item-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
  }

  .rule-item strong {
    font-size: var(--text-compact);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .rule-item small {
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

  .rule-form {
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

  .mono,
  .mono-status {
    font-family: var(--font-mono);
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
    .rule-list {
      max-height: 180px;
      border-right: 0;
      border-bottom: 1px solid var(--color-border-soft);
    }
    .pair {
      grid-template-columns: 1fr;
    }
  }
</style>
