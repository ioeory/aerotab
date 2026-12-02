<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { Search, X } from '@lucide/svelte';
  import { i18n } from '../lib/i18n.svelte';
  import { scheduleModalFieldFocus } from '../lib/modalFocus';

  export interface Action {
    id: string;
    title: string;
    subtitle?: string;
    keywords?: string[];
    shortcut?: string;
    run: () => void | Promise<void>;
  }

  interface Props {
    actions: Action[];
    onClose: () => void;
  }
  let { actions, onClose }: Props = $props();

  let query = $state('');
  let selected = $state(0);
  let inputEl: HTMLInputElement | null = $state(null);
  let listEl: HTMLUListElement | null = $state(null);

  const filtered = $derived(
    actions.filter((a) => {
      const q = query.trim().toLowerCase();
      if (!q) return true;
      const haystack = [a.title, a.subtitle ?? '', ...(a.keywords ?? [])].join(' ').toLowerCase();
      return haystack.includes(q);
    }),
  );

  const activeOptionId = $derived(filtered[selected] ? `cmd-opt-${selected}` : undefined);

  $effect(() => {
    void filtered;
    selected = 0;
  });

  $effect(() => {
    const idx = selected;
    void filtered.length;
    void tick().then(() => {
      if (!listEl || idx < 0) return;
      const row = listEl.querySelector<HTMLElement>(`[data-palette-index="${idx}"]`);
      row?.scrollIntoView({ block: 'nearest' });
    });
  });

  function onKey(e: KeyboardEvent) {
    if (e.key === 'ArrowDown') {
      selected = Math.min(selected + 1, Math.max(0, filtered.length - 1));
      e.preventDefault();
    } else if (e.key === 'ArrowUp') {
      selected = Math.max(selected - 1, 0);
      e.preventDefault();
    } else if (e.key === 'Enter') {
      const a = filtered[selected];
      if (a) {
        onClose();
        void a.run();
      }
      e.preventDefault();
    } else if (e.key === 'Escape') {
      onClose();
      e.preventDefault();
    }
  }

  onMount(() => {
    scheduleModalFieldFocus(() => inputEl?.focus());
  });
</script>

<div
  data-aerotab-modal=""
  role="dialog"
  aria-modal="true"
  aria-label={i18n.t('commandPalette.aria')}
  tabindex="-1"
  class="palette-backdrop"
  onclick={onClose}
  onkeydown={onKey}
>
  <div
    class="palette-shell panel"
    onclick={(e) => e.stopPropagation()}
    role="presentation"
  >
    <div class="palette-search">
      <Search size={15} class="palette-search-icon" aria-hidden="true" />
      <input
        bind:this={inputEl}
        bind:value={query}
        type="text"
        role="combobox"
        aria-expanded="true"
        aria-controls="command-palette-listbox"
        aria-activedescendant={activeOptionId}
        aria-label={i18n.t('commandPalette.placeholder')}
        placeholder={i18n.t('commandPalette.placeholder')}
        class="palette-input"
      />
      <kbd class="kbd">Esc</kbd>
      <button
        type="button"
        class="btn-ghost palette-close"
        onclick={onClose}
        aria-label={i18n.t('common.close')}
      >
        <X size={14} aria-hidden="true" />
      </button>
    </div>

    <ul
      id="command-palette-listbox"
      bind:this={listEl}
      class="palette-list"
      role="listbox"
    >
      {#each filtered as a, i (a.id)}
        <li
          id={`cmd-opt-${i}`}
          role="option"
          aria-selected={i === selected}
          data-palette-index={i}
          tabindex="-1"
          class="palette-item list-item"
          class:list-item-active={i === selected}
          onmouseenter={() => (selected = i)}
          onkeydown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              onClose();
              void a.run();
              e.preventDefault();
            }
          }}
          onclick={() => {
            onClose();
            void a.run();
          }}
        >
          <div class="palette-item-text">
            <div class="palette-item-title">{a.title}</div>
            {#if a.subtitle}
              <div class="palette-item-subtitle">{a.subtitle}</div>
            {/if}
          </div>
          {#if a.shortcut}
            <kbd class="kbd shrink-0">{a.shortcut}</kbd>
          {/if}
        </li>
      {/each}
      {#if filtered.length === 0}
        <li class="palette-empty">
          <div class="palette-empty-title">{i18n.t('common.noMatches')}</div>
          <div class="palette-empty-hint">{i18n.t('commandPalette.noMatchesHint')}</div>
        </li>
      {/if}
    </ul>
  </div>
</div>

<style>
  .palette-backdrop {
    position: fixed;
    inset: 0;
    z-index: var(--z-palette);
    background: var(--color-overlay, rgba(0, 0, 0, 0.55));
    backdrop-filter: blur(3px);
    display: grid;
    place-items: start center;
    padding: 11vh 16px 16px;
  }

  .palette-shell {
    width: 100%;
    max-width: 560px;
    overflow: hidden;
    border-color: var(--color-border);
    box-shadow: var(--shadow-lg);
    border-radius: var(--radius-lg);
  }

  .palette-search {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    border-bottom: 1px solid var(--color-border-soft);
    background: var(--color-bg-soft);
  }

  .palette-search :global(.palette-search-icon) {
    color: var(--color-fg-muted);
    flex-shrink: 0;
  }

  .palette-input {
    flex: 1;
    min-width: 0;
    border: 0;
    background: transparent;
    color: var(--color-fg);
    font: inherit;
    font-size: var(--text-ui);
    line-height: 1.4;
    padding: 2px 0;
  }

  .palette-input:focus {
    outline: none;
  }

  .palette-input::placeholder {
    color: var(--color-fg-muted);
    opacity: 0.78;
  }

  .palette-close {
    padding: 4px;
    min-width: 26px;
    min-height: 26px;
  }

  .palette-list {
    list-style: none;
    margin: 0;
    padding: 6px;
    max-height: min(52vh, 420px);
    overflow-y: auto;
    overscroll-behavior: contain;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .palette-item {
    font-size: var(--text-compact);
    padding: 7px 10px;
    border: 1px solid transparent;
  }

  .palette-item.list-item-active {
    border-color: color-mix(in oklab, var(--color-accent) 35%, var(--color-border-soft));
  }

  .palette-item-text {
    flex: 1;
    min-width: 0;
  }

  .palette-item-title {
    color: var(--color-fg);
    font-weight: 500;
    overflow-wrap: anywhere;
  }

  .palette-item-subtitle {
    margin-top: 1px;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    overflow-wrap: anywhere;
  }

  .palette-empty {
    padding: 24px 12px;
    text-align: center;
    color: var(--color-fg-muted);
    font-size: var(--text-compact);
  }

  .palette-empty-title {
    color: var(--color-fg);
    font-weight: 500;
  }

  .palette-empty-hint {
    margin-top: 4px;
    font-size: var(--text-meta);
  }
</style>
