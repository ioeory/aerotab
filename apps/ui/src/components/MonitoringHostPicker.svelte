<script lang="ts">
  import { X } from '@lucide/svelte';
  import type { StoredProfile } from '../lib/types';
  import { monitoringMessage as m } from '../lib/monitoringMessages';
  import HostChoiceList, { profileChoices } from './HostChoiceList.svelte';

  let {
    profiles,
    selected = [],
    onConfirm,
    onClose,
  }: {
    profiles: StoredProfile[];
    selected?: string[];
    onConfirm: (ids: string[]) => void;
    onClose: () => void;
  } = $props();

  let chosen = $state<string[]>((() => [...selected])());
  let root: HTMLElement;
  const choices = $derived(profileChoices(profiles).map((choice) => ({ ...choice, disabled: choice.profile?.kind !== 'ssh' })));
  const supported = $derived(new Set(profiles.filter((p) => p.kind === 'ssh').map((p) => p.id)));
  const validChosen = $derived(chosen.filter((id) => supported.has(id)));

  function keydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      onClose();
    }
    if (event.key !== 'Tab') return;
    const nodes = [...root.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled)')];
    if (event.shiftKey && document.activeElement === nodes[0]) {
      event.preventDefault();
      nodes.at(-1)?.focus();
    } else if (!event.shiftKey && document.activeElement === nodes.at(-1)) {
      event.preventDefault();
      nodes[0]?.focus();
    }
  }

  $effect(() => {
    const previous = document.activeElement;
    root?.querySelector<HTMLInputElement>('input')?.focus();
    return () => {
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus();
    };
  });
</script>

<div class="picker-backdrop" role="presentation" onclick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
  <div class="picker" role="dialog" aria-modal="true" aria-label={m('picker')} tabindex="-1" bind:this={root} onkeydown={keydown}>
    <header class="picker-header">
      <h1>{m('picker')}</h1>
      <button type="button" class="btn-ghost picker-close" onclick={onClose} aria-label={m('cancel')}>
        <X size={15} aria-hidden="true" />
      </button>
    </header>
    <div class="groups">
      <HostChoiceList {choices} selected={chosen} onChange={(ids) => { chosen = ids; }} groupSelection roomy />
    </div>
    <footer class="picker-footer">
      <span class="picker-count">{m('selected')}: {validChosen.length}</span>
      <button type="button" class="btn-secondary" onclick={onClose}>{m('cancel')}</button>
      <button type="button" class="btn-primary" onclick={() => onConfirm(validChosen)}>{m('confirm')}</button>
    </footer>
  </div>
</div>

<style>
  .picker-backdrop {
    position: absolute;
    inset: 0;
    background: var(--color-overlay, rgba(0, 0, 0, 0.55));
    backdrop-filter: blur(2px);
    z-index: var(--z-drawer);
    display: flex;
    justify-content: flex-end;
  }

  .picker {
    width: min(440px, 100%);
    height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--color-panel);
    color: var(--color-fg);
    border-left: 1px solid var(--color-border);
    box-shadow: var(--shadow-lg);
  }

  .picker-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 14px 18px;
    background: var(--color-bg-soft);
    border-bottom: 1px solid var(--color-border-soft);
  }

  .picker-header h1 {
    font-size: var(--text-section);
    font-weight: 600;
    margin: 0;
  }

  .picker-close {
    width: 28px;
    height: 28px;
    padding: 0;
  }

  .groups {
    overflow: auto;
    overscroll-behavior: contain;
    flex: 1;
    min-height: 0;
    padding: 14px 18px;
  }

  .picker-footer {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px 18px;
    background: var(--color-bg-soft);
    border-top: 1px solid var(--color-border-soft);
    font-size: var(--text-compact);
  }

  .picker-count {
    flex: 1;
    color: var(--color-fg-muted);
    font-variant-numeric: tabular-nums;
  }
</style>
