<script lang="ts">
  import {
    Server,
    SquareTerminal,
    FolderOpen,
    Settings,
    PanelLeftClose,
    PanelLeftOpen,
    Palette,
    Activity,
    KeyRound,
    Network,
    ArrowLeftRight,
    FileCode,
    NotebookPen,
    ShieldCheck,
    ScrollText,
  } from '@lucide/svelte';
  import { i18n } from '../lib/i18n.svelte';
  import logoUrl from '../assets/logo.png';
  import Splitter from './Splitter.svelte';
  import type { WorkspacePage } from '../lib/workspacePages';

  let width = $state(172);

  const resources = [
    { id: 'monitoring', icon: Activity },
    { id: 'keychain', icon: KeyRound },
    { id: 'proxies', icon: Network },
    { id: 'forwarding', icon: ArrowLeftRight },
    { id: 'scripts', icon: FileCode },
    { id: 'notes', icon: NotebookPen },
    { id: 'knownHosts', icon: ShieldCheck },
    { id: 'logs', icon: ScrollText },
  ] as const;

  let {
    page,
    expanded,
    sessionCount,
    mobileOpen = false,
    onCloseMobile,
    onNavigate,
    onToggle,
    onSettings,
    onAppearance,
  }: {
    page: WorkspacePage;
    expanded: boolean;
    sessionCount: number;
    mobileOpen?: boolean;
    onCloseMobile?: () => void;
    onNavigate: (page: WorkspacePage) => void;
    onToggle: () => void;
    onSettings: () => void;
    onAppearance: () => void;
  } = $props();

  const showLabels = $derived(expanded || mobileOpen);

  function handleNavigate(next: WorkspacePage) {
    onNavigate(next);
    onCloseMobile?.();
  }
</script>

{#if mobileOpen}
  <div
    class="mobile-nav-backdrop"
    aria-hidden="true"
    onclick={() => onCloseMobile?.()}
  ></div>
{/if}

<nav
  style={`--primary-nav-width:${width}px`}
  class:collapsed={!expanded}
  class:mobile-open={mobileOpen}
  class="primary-nav"
  aria-label={i18n.t('shell.navigation')}
  data-aerotab-focus-zone="navigation"
>
  <div class="brand">
    <img src={logoUrl} alt="" class="brand-logo" width="22" height="22" />
    {#if showLabels}
      <strong class="brand-name">AeroTab<span class="brand-dot">.</span></strong>
    {/if}
  </div>

  <div class="nav-scroll">
    <div class="nav-group">
      <button
        type="button"
        class="nav-btn"
        class:active={page === 'hosts'}
        aria-current={page === 'hosts' ? 'page' : undefined}
        aria-label={i18n.t('shell.hosts')}
        title={i18n.t('shell.hosts')}
        onclick={() => handleNavigate('hosts')}
      >
        <Server size={16} strokeWidth={1.85} aria-hidden="true" />
        {#if showLabels}<span class="nav-label">{i18n.t('shell.hosts')}</span>{/if}
      </button>

      <button
        type="button"
        class="nav-btn"
        class:active={page === 'sessions'}
        aria-current={page === 'sessions' ? 'page' : undefined}
        aria-label={i18n.t('shell.sessions')}
        title={i18n.t('shell.sessions')}
        onclick={() => handleNavigate('sessions')}
      >
        <SquareTerminal size={16} strokeWidth={1.85} aria-hidden="true" />
        {#if showLabels}
          <span class="nav-label">{i18n.t('shell.sessions')}</span>
          <small class="nav-count">{sessionCount}</small>
        {/if}
      </button>

      <button
        type="button"
        class="nav-btn"
        class:active={page === 'files'}
        aria-current={page === 'files' ? 'page' : undefined}
        aria-label={i18n.t('shell.files')}
        title={`${i18n.t('shell.files')} (Ctrl+2)`}
        onclick={() => handleNavigate('files')}
      >
        <FolderOpen size={16} strokeWidth={1.85} aria-hidden="true" />
        {#if showLabels}<span class="nav-label">{i18n.t('shell.files')}</span>{/if}
      </button>
    </div>

    <div class="nav-divider" role="separator"></div>

    <div class="nav-group">
      {#each resources as item (item.id)}
        <button
          type="button"
          class="nav-btn"
          class:active={page === item.id}
          aria-current={page === item.id ? 'page' : undefined}
          aria-label={i18n.t(`shell.${item.id}`)}
          title={i18n.t(`shell.${item.id}`)}
          onclick={() => handleNavigate(item.id)}
        >
          <item.icon size={16} strokeWidth={1.85} aria-hidden="true" />
          {#if showLabels}<span class="nav-label">{i18n.t(`shell.${item.id}`)}</span>{/if}
        </button>
      {/each}
    </div>
  </div>

  <div class="nav-bottom">
    <button
      type="button"
      class="nav-btn"
      aria-label={i18n.t('shell.appearance')}
      title={i18n.t('shell.appearance')}
      onclick={() => { onAppearance(); onCloseMobile?.(); }}
    >
      <Palette size={16} strokeWidth={1.85} aria-hidden="true" />
      {#if showLabels}<span class="nav-label">{i18n.t('shell.appearance')}</span>{/if}
    </button>

    <button
      type="button"
      class="nav-btn"
      aria-label={i18n.t('shell.settings')}
      title={i18n.t('shell.settings')}
      onclick={() => { onSettings(); onCloseMobile?.(); }}
    >
      <Settings size={16} strokeWidth={1.85} aria-hidden="true" />
      {#if showLabels}<span class="nav-label">{i18n.t('shell.settings')}</span>{/if}
    </button>

    <button
      type="button"
      class="nav-btn desktop-toggle-btn"
      aria-label={i18n.t(expanded ? 'app.footer.hideSidebar' : 'app.footer.showSidebar')}
      title={i18n.t(expanded ? 'app.footer.hideSidebar' : 'app.footer.showSidebar')}
      onclick={onToggle}
    >
      {#if expanded}
        <PanelLeftClose size={16} strokeWidth={1.85} aria-hidden="true" />
        <span class="nav-label">{i18n.t('shell.collapse')}</span>
      {:else}
        <PanelLeftOpen size={16} strokeWidth={1.85} aria-hidden="true" />
      {/if}
    </button>
  </div>
</nav>

{#if expanded}
  <div class="nav-resizer">
    <Splitter value={width} min={148} max={280} label={i18n.t('shell.navigation')} onChange={(v) => (width = v)} storageKey="primary-nav" />
  </div>
{/if}

<style>
  .primary-nav {
    width: var(--primary-nav-width, 172px);
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    padding: 12px 8px 8px;
    background: var(--color-panel);
    border-right: 1px solid var(--color-border-soft);
    gap: 10px;
    overflow: hidden;
    user-select: none;
  }

  .primary-nav.collapsed {
    width: 52px;
    padding-inline: 6px;
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 4px 8px 6px;
    min-height: 32px;
    white-space: nowrap;
  }

  .brand-logo {
    width: 22px;
    height: 22px;
    border-radius: var(--radius-xs);
    object-fit: contain;
    flex-shrink: 0;
  }

  .brand-name {
    font-size: 15px;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--color-fg);
  }

  .brand-dot {
    color: var(--color-accent-text);
  }

  .nav-scroll {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .nav-group,
  .nav-bottom {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .nav-divider {
    height: 1px;
    margin: 2px 6px;
    background: var(--color-border-soft);
    opacity: 0.7;
    flex-shrink: 0;
  }

  .nav-bottom {
    margin-top: auto;
    padding-top: 8px;
    border-top: 1px solid var(--color-border-soft);
  }

  .nav-btn {
    position: relative;
    display: flex;
    align-items: center;
    gap: 9px;
    min-height: 32px;
    padding: 6px 9px;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--color-fg-muted);
    font: inherit;
    font-size: var(--text-compact);
    font-weight: 500;
    cursor: pointer;
    text-align: left;
    white-space: nowrap;
    transition:
      background-color var(--duration-fast) ease,
      color var(--duration-fast) ease,
      border-color var(--duration-fast) ease;
  }

  .nav-btn :global(svg) {
    flex-shrink: 0;
  }

  .nav-label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .nav-btn:hover {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }

  .nav-btn.active {
    background: var(--color-surface-selected);
    color: var(--color-accent-text);
    font-weight: 600;
  }

  .nav-btn.active::before {
    content: "";
    position: absolute;
    left: 0;
    top: 6px;
    bottom: 6px;
    width: 2.5px;
    border-radius: 0 2px 2px 0;
    background: var(--color-accent-text);
  }

  .nav-btn:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: -2px;
  }

  .nav-count {
    margin-left: auto;
    font-size: var(--text-meta);
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
    background: var(--color-panel-2);
    color: var(--color-fg-muted);
    padding: 0 6px;
    min-width: 20px;
    text-align: center;
    border-radius: 999px;
    border: 1px solid var(--color-border-soft);
  }

  .nav-btn.active .nav-count {
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
    border-color: color-mix(in oklab, var(--color-accent-text) 35%, var(--color-border-soft));
  }

  .collapsed .nav-btn {
    justify-content: center;
    padding: 7px;
  }

  .collapsed .brand {
    padding: 4px 0 6px;
    justify-content: center;
  }

  .nav-resizer {
    display: flex;
  }

  .mobile-nav-backdrop {
    display: none;
  }

  @media (max-width: 900px) and (min-width: 641px) {
    .nav-resizer {
      display: none;
    }
    .primary-nav {
      width: 52px;
      padding-inline: 6px;
    }
    .primary-nav .brand-name,
    .primary-nav .nav-label,
    .primary-nav .nav-count {
      display: none;
    }
    .primary-nav .nav-btn {
      justify-content: center;
      padding: 7px;
    }
    .primary-nav .brand {
      padding: 4px 0 6px;
      justify-content: center;
    }
  }

  @media (max-width: 640px) {
    .nav-resizer,
    .desktop-toggle-btn {
      display: none;
    }
    .mobile-nav-backdrop {
      display: block;
      position: fixed;
      inset: 0;
      z-index: calc(var(--z-float) - 1);
      background: var(--color-overlay, rgba(0, 0, 0, 0.55));
      backdrop-filter: blur(2px);
    }
    .primary-nav {
      position: fixed;
      inset-block: 0;
      inset-inline-start: 0;
      z-index: var(--z-float);
      width: min(232px, 80vw);
      padding: 16px 10px calc(12px + env(safe-area-inset-bottom));
      transform: translateX(-100%);
      transition: transform var(--duration-base) var(--ease-out);
      box-shadow: var(--shadow-lg);
    }
    .primary-nav.collapsed {
      width: min(232px, 80vw);
      padding-inline: 10px;
    }
    .primary-nav.collapsed .nav-btn,
    .primary-nav.collapsed .brand {
      justify-content: flex-start;
    }
    .primary-nav.mobile-open {
      transform: translateX(0);
    }
    .nav-btn {
      min-height: 40px;
    }
  }

  @media (forced-colors: active) {
    .nav-btn.active {
      border-color: Highlight;
    }
    .nav-btn.active::before {
      background: Highlight;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .primary-nav {
      transition: none;
    }
  }
</style>
