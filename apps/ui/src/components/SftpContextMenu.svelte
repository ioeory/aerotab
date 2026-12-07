<script module lang="ts">
  import type { Component } from 'svelte';

  export type SftpMenuItem =
    | { kind: 'separator'; id: string }
    | {
        kind: 'action';
        id: string;
        label: string;
        icon?: Component<any>;
        shortcut?: string;
        danger?: boolean;
        disabled?: boolean;
        checked?: boolean;
        onSelect: () => void;
      }
    | {
        kind: 'submenu';
        id: string;
        label: string;
        icon?: Component<any>;
        disabled?: boolean;
        items: SftpMenuItem[];
      };
</script>

<script lang="ts">
  import { tick } from 'svelte';
  import { ChevronRight, Check } from '@lucide/svelte';
  import { portal } from '../lib/portal';
  import { workspaceMenu } from '../lib/workspaceMenu';
  import { clampMenuToViewport } from '../lib/contextMenuPosition';

  interface Props {
    open: boolean;
    x: number;
    y: number;
    items: SftpMenuItem[];
    isContextMenu?: boolean;
    onClose: () => void;
  }

  let { open, x, y, items, isContextMenu = true, onClose }: Props = $props();

  let rootEl = $state<HTMLDivElement | null>(null);
  let subEl = $state<HTMLDivElement | null>(null);
  let posX = $state(0);
  let posY = $state(0);
  let activeSubId = $state<string | null>(null);
  let subX = $state(0);
  let subY = $state(0);
  let triggerBtn = $state<HTMLButtonElement | null>(null);

  const activeSubmenu = $derived.by(() => {
    if (!activeSubId) return null;
    const found = items.find((item) => item.kind === 'submenu' && item.id === activeSubId);
    return found?.kind === 'submenu' ? found : null;
  });

  $effect(() => {
    if (!open) {
      activeSubId = null;
      triggerBtn = null;
      return;
    }
    posX = x;
    posY = y;
    void tick().then(() => {
      if (!rootEl) return;
      const clamped = clampMenuToViewport(x, y, rootEl);
      posX = clamped.x;
      posY = clamped.y;
    });
  });

  async function openSubmenu(item: Extract<SftpMenuItem, { kind: 'submenu' }>, btn: HTMLButtonElement, focusFirst = false) {
    if (item.disabled) return;
    activeSubId = item.id;
    triggerBtn = btn;
    const rect = btn.getBoundingClientRect();
    subX = rect.right + 2;
    subY = rect.top;
    await tick();
    if (!subEl) return;
    const pad = 8;
    const subW = subEl.offsetWidth || 180;
    const subH = subEl.offsetHeight || 160;
    let nextX = rect.right + 2;
    if (nextX + subW > window.innerWidth - pad) {
      nextX = Math.max(pad, rect.left - subW - 2);
    }
    const nextY = Math.max(pad, Math.min(rect.top, window.innerHeight - subH - pad));
    subX = nextX;
    subY = nextY;
    if (focusFirst) {
      const first = subEl.querySelector<HTMLButtonElement>('button:not(:disabled)');
      first?.focus({ preventScroll: true });
    }
  }

  function closeSubmenu(restoreFocus = false) {
    activeSubId = null;
    if (restoreFocus) {
      triggerBtn?.focus({ preventScroll: true });
    }
  }

  function closeMenu() {
    if (subEl && subEl.contains(document.activeElement)) {
      rootEl?.focus({ preventScroll: true });
    }
    onClose();
  }

  function onRootKeydown(ev: KeyboardEvent) {
    const active = document.activeElement as HTMLButtonElement | null;
    if (!active || !rootEl?.contains(active)) return;
    if (ev.key === 'ArrowRight') {
      const subId = active.dataset.submenuId;
      if (!subId) return;
      const found = items.find((item) => item.kind === 'submenu' && item.id === subId);
      if (found?.kind === 'submenu' && !found.disabled) {
        ev.preventDefault();
        ev.stopPropagation();
        void openSubmenu(found, active, true);
      }
    }
  }

  function onSubKeydown(ev: KeyboardEvent) {
    ev.stopPropagation();
    if (ev.key === 'Tab') {
      closeMenu();
      return;
    }
    if (ev.key === 'Escape' || ev.key === 'ArrowLeft') {
      ev.preventDefault();
      closeSubmenu(true);
      return;
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(ev.key) || !subEl) return;
    ev.preventDefault();
    const btns = Array.from(subEl.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'));
    if (btns.length === 0) return;
    const cur = btns.indexOf(document.activeElement as HTMLButtonElement);
    const next =
      ev.key === 'Home'
        ? 0
        : ev.key === 'End'
          ? btns.length - 1
          : (cur + (ev.key === 'ArrowDown' ? 1 : -1) + btns.length) % btns.length;
    btns[next]?.focus({ preventScroll: true });
  }
</script>

{#if open}
  <div use:portal class="contents">
    <div
      role="presentation"
      data-aerotab-menu-open=""
      class="fixed inset-0 z-[118]"
      onmousedown={closeMenu}
      oncontextmenu={(ev) => {
        ev.preventDefault();
        closeMenu();
      }}
    ></div>

    <div
      bind:this={rootEl}
      use:workspaceMenu={onClose}
      data-aerotab-context-menu={isContextMenu ? '' : undefined}
      data-aerotab-menu-open=""
      role="menu"
      tabindex="-1"
      class="panel sftp-menu fixed z-[119] min-w-[216px] max-w-[300px] py-1"
      style={`left:${posX}px;top:${posY}px;`}
      onkeydown={onRootKeydown}
      onmousedown={(ev) => ev.stopPropagation()}
    >
      {#each items as item (item.id)}
        {#if item.kind === 'separator'}
          <div class="sftp-menu-sep" role="separator"></div>
        {:else if item.kind === 'submenu'}
          <button
            type="button"
            class="sftp-menu-item"
            class:active-sub={activeSubId === item.id}
            data-submenu-id={item.id}
            aria-haspopup="menu"
            aria-expanded={activeSubId === item.id}
            disabled={item.disabled}
            onmouseenter={(ev) => { void openSubmenu(item, ev.currentTarget); }}
            onclick={(ev) => {
              ev.stopPropagation();
              void openSubmenu(item, ev.currentTarget, true);
            }}
          >
            <span class="sftp-menu-icon">
              {#if item.icon}
                {@const Icon = item.icon}
                <Icon size={14} strokeWidth={1.85} />
              {/if}
            </span>
            <span class="sftp-menu-label">{item.label}</span>
            <ChevronRight size={13} class="sftp-menu-chevron" />
          </button>
        {:else}
          <button
            type="button"
            class="sftp-menu-item"
            class:danger={item.danger}
            disabled={item.disabled}
            onmouseenter={() => { activeSubId = null; }}
            onclick={(ev) => {
              ev.stopPropagation();
              if (item.disabled) return;
              onClose();
              item.onSelect();
            }}
          >
            <span class="sftp-menu-icon">
              {#if item.checked}
                <Check size={13} strokeWidth={2.2} />
              {:else if item.icon}
                {@const Icon = item.icon}
                <Icon size={14} strokeWidth={1.85} />
              {/if}
            </span>
            <span class="sftp-menu-label">{item.label}</span>
            {#if item.shortcut}
              <kbd class="sftp-menu-kbd">{item.shortcut}</kbd>
            {/if}
          </button>
        {/if}
      {/each}
    </div>

    {#if activeSubmenu}
      <div
        bind:this={subEl}
        data-aerotab-menu-open=""
        data-aerotab-context-menu={isContextMenu ? '' : undefined}
        role="menu"
        tabindex="-1"
        class="panel sftp-menu fixed z-[120] min-w-[180px] max-w-[280px] py-1"
        style={`left:${subX}px;top:${subY}px;`}
        onkeydown={onSubKeydown}
        onmousedown={(ev) => ev.stopPropagation()}
      >
        {#each activeSubmenu.items as subItem (subItem.id)}
          {#if subItem.kind === 'separator'}
            <div class="sftp-menu-sep" role="separator"></div>
          {:else if subItem.kind === 'action'}
            <button
              type="button"
              role="menuitem"
              class="sftp-menu-item"
              class:danger={subItem.danger}
              disabled={subItem.disabled}
              onclick={(ev) => {
                ev.stopPropagation();
                if (subItem.disabled) return;
                closeMenu();
                subItem.onSelect();
              }}
            >
              <span class="sftp-menu-icon">
                {#if subItem.checked}
                  <Check size={13} strokeWidth={2.2} />
                {:else if subItem.icon}
                  {@const Icon = subItem.icon}
                  <Icon size={14} strokeWidth={1.85} />
                {/if}
              </span>
              <span class="sftp-menu-label">{subItem.label}</span>
              {#if subItem.shortcut}
                <kbd class="sftp-menu-kbd">{subItem.shortcut}</kbd>
              {/if}
            </button>
          {/if}
        {/each}
      </div>
    {/if}
  </div>
{/if}

<style>
  .sftp-menu {
    background: var(--color-panel);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-sm);
    box-shadow: var(--shadow-lg);
    max-height: calc(100vh - 16px);
    overflow-y: auto;
    font-size: var(--text-compact);
    color: var(--color-fg);
  }
  .sftp-menu-sep {
    height: 1px;
    margin: 4px 6px;
    background: var(--color-border-soft);
  }
  .sftp-menu-item {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 10px;
    background: transparent;
    border: none;
    color: var(--color-fg);
    font: inherit;
    text-align: left;
    cursor: pointer;
    white-space: nowrap;
  }
  .sftp-menu-item:hover:not(:disabled),
  .sftp-menu-item:focus-visible:not(:disabled),
  .sftp-menu-item.active-sub:not(:disabled) {
    background: var(--color-surface-selected);
    outline: none;
  }
  .sftp-menu-item:disabled {
    opacity: 0.42;
    cursor: default;
  }
  .sftp-menu-item.danger:not(:disabled) {
    color: var(--color-danger);
  }
  .sftp-menu-item.danger:hover:not(:disabled) {
    background: var(--color-danger-soft);
  }
  .sftp-menu-icon {
    width: 15px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--color-fg-muted);
    flex-shrink: 0;
  }
  .sftp-menu-item.danger .sftp-menu-icon {
    color: var(--color-danger);
  }
  .sftp-menu-label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sftp-menu-kbd {
    margin-left: 14px;
    font-family: var(--font-sans);
    font-size: 11px;
    color: var(--color-fg-muted);
    background: transparent;
    border: none;
    padding: 0;
  }
  :global(.sftp-menu-chevron) {
    margin-left: 10px;
    color: var(--color-fg-muted);
    flex-shrink: 0;
  }
</style>
