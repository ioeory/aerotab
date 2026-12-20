<script lang="ts">
  // Window-local preview transaction. Only Apply / Save persists the override;
  // cancel and section teardown restore the existing terminal palette.

  import { onMount, onDestroy } from 'svelte';
  import type { RpcClient } from '../../../lib/rpc';
  import {
    createTerminalPalettePrefsDraft,
    normalizeTerminalColorSchemePrefs,
    setTerminalPaletteCombinedPreview,
    type TerminalColorSchemePrefs,
    type TerminalPaletteDraftState,
  } from '../../../lib/terminalPalettePreview';
  import { COLOR_SCHEMES, colorSchemeByName, isLightColorScheme, type ColorScheme } from '../../../lib/colorSchemes';
  import { BUILTIN_THEMES, themeMode, xtermPalette } from '../../../lib/theme';
  import { saveSettingsTransaction } from '../../../lib/settingsTransaction';
  import { i18n } from '../../../lib/i18n.svelte';
  import { settingsCoord } from '../../../lib/settingsStore.svelte';

  interface Props {
    rpc: RpcClient;
    onError: (msg: string) => void;
  }
  let { rpc, onError }: Props = $props();

  let selected = $state<string>('');
  let prefs = $state<TerminalColorSchemePrefs>(normalizeTerminalColorSchemePrefs(null));
  let activeSlot = $state<'light' | 'dark'>('light');
  let query = $state('');
  let toneFilter = $state<'all' | 'light' | 'dark'>('all');
  let currentUiMode = $state<'light' | 'dark'>('dark');

  function syncUiMode() {
    if (typeof document === 'undefined') return;
    const mode = document.documentElement.dataset.themeMode;
    currentUiMode = mode === 'light' ? 'light' : 'dark';
  }

  const slotValue = $derived(
    prefs.autoSwitchByMode
      ? (activeSlot === 'light' ? prefs.lightScheme : prefs.darkScheme)
      : selected,
  );

  function displaySchemeLabel(scheme: ColorScheme): string {
    const key = `settings.colorScheme.${scheme.name}`;
    const localized = i18n.t(key);
    return localized === key ? scheme.label : localized;
  }

  const previewScheme = $derived.by(() => {
    const targetName = prefs.autoSwitchByMode
      ? (activeSlot === 'light' ? prefs.lightScheme : prefs.darkScheme)
      : selected;
    const cs = colorSchemeByName(targetName);
    if (cs) {
      return { ...cs, label: displaySchemeLabel(cs) };
    }
    const fallbackTheme = BUILTIN_THEMES.find((t) => themeMode(t) === (prefs.autoSwitchByMode ? activeSlot : currentUiMode))
      ?? BUILTIN_THEMES[0]!;
    const xp = xtermPalette(fallbackTheme);
    return {
      name: '',
      label: i18n.t('settings.terminalPalette.followModeUi'),
      background: xp.background,
      foreground: xp.foreground,
      cursor: xp.cursor,
      selection: xp.selectionBackground,
      ansi: fallbackTheme.ansi,
    };
  });

  const filtered = $derived(
    COLOR_SCHEMES.filter((s) => {
      if (toneFilter === 'light' && !isLightColorScheme(s)) return false;
      if (toneFilter === 'dark' && isLightColorScheme(s)) return false;
      if (!query.trim()) return true;
      const q = query.trim().toLowerCase();
      return displaySchemeLabel(s).toLowerCase().includes(q)
        || s.label.toLowerCase().includes(q)
        || s.name.toLowerCase().includes(q);
    }),
  );

  let saving = $state(false);
  let loaded = $state(false);
  let draft: ReturnType<typeof createTerminalPalettePrefsDraft> | null = null;

  function applyDraftState(next: TerminalPaletteDraftState) {
    selected = next.scheme;
    prefs = { ...next.prefs };
  }

  function pushPreview(next: TerminalPaletteDraftState) {
    if (!draft || saving) return;
    applyDraftState(draft.preview(next));
    settingsCoord.markDirty('colorscheme');
  }

  function pick(s: ColorScheme) {
    if (prefs.autoSwitchByMode) {
      pushPreview({
        scheme: selected,
        prefs: activeSlot === 'light'
          ? { ...prefs, lightScheme: s.name }
          : { ...prefs, darkScheme: s.name },
      });
    } else {
      pushPreview({ scheme: s.name, prefs });
    }
  }

  function clearChoice() {
    if (prefs.autoSwitchByMode) {
      pushPreview({
        scheme: selected,
        prefs: activeSlot === 'light'
          ? { ...prefs, lightScheme: '' }
          : { ...prefs, darkScheme: '' },
      });
    } else {
      pushPreview({ scheme: '', prefs });
    }
  }

  function toggleAutoSwitch(enabled: boolean) {
    if (enabled) {
      activeSlot = currentUiMode;
      toneFilter = currentUiMode;
    } else {
      toneFilter = 'all';
    }
    pushPreview({
      scheme: selected,
      prefs: { ...prefs, autoSwitchByMode: enabled },
    });
  }

  function selectSlot(slot: 'light' | 'dark') {
    activeSlot = slot;
    toneFilter = slot;
  }

  function schemeLabel(name: string): string {
    const cs = colorSchemeByName(name);
    return cs ? displaySchemeLabel(cs) : i18n.t('settings.terminalPalette.followModeUi');
  }

  function cancel() {
    if (!draft || saving) return;
    applyDraftState(draft.cancel());
    settingsCoord.markClean('colorscheme');
  }

  async function apply() {
    try { await settingsCoord.saveSection('colorscheme'); }
    catch (e) { onError(`color scheme save: ${(e as Error).message}`); }
  }

  async function load() {
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'terminalColorScheme' });
      if (typeof r.value === 'string') selected = r.value;
      const p = await rpc.call<{ value: unknown }>('settings.get', { key: 'terminalColorSchemePrefs' });
      prefs = normalizeTerminalColorSchemePrefs(p.value, selected);
      if (prefs.autoSwitchByMode) {
        activeSlot = currentUiMode;
        toneFilter = currentUiMode;
      }
      draft = createTerminalPalettePrefsDraft(
        { scheme: selected, prefs },
        {
          render: setTerminalPaletteCombinedPreview,
          persist: (state) => saveSettingsTransaction(rpc, [
            { key: 'terminalColorScheme', value: state.scheme },
            { key: 'terminalColorSchemePrefs', value: state.prefs },
          ]),
        },
      );
      loaded = true;
    } catch (e) {
      onError(`color scheme load: ${(e as Error).message}`);
    }
  }

  async function save() {
    if (!draft || !loaded) throw new Error('Terminal palettes have not loaded');
    saving = true;
    try { applyDraftState(await draft.apply()); }
    catch (error) { applyDraftState(draft.cancel()); throw error; }
    finally { saving = false; }
  }

  onMount(() => {
    syncUiMode();
    const onAppearance = () => syncUiMode();
    document.addEventListener('aerotab:appearance-changed', onAppearance);
    settingsCoord.registerSaver('colorscheme', save);
    void load();
    return () => document.removeEventListener('aerotab:appearance-changed', onAppearance);
  });
  onDestroy(() => {
    draft?.cancel();
    settingsCoord.markClean('colorscheme');
    settingsCoord.unregisterSaver('colorscheme');
  });
</script>

<div class="settings-section">
  <h2>{i18n.t('settings.terminalPalette.title')}</h2>

  <div class="sticky-toolbar">
    <div class="toolbar-top">
      <p role="status" class="status-text">
        {i18n.t(
          prefs.autoSwitchByMode
            ? 'settings.terminalPalette.autoMode'
            : (selected ? 'settings.terminalPalette.independent' : 'settings.terminalPalette.following'),
        )}
      </p>
      <div class="flex flex-wrap gap-2">
        <button type="button" class="btn-secondary" onclick={clearChoice} disabled={!loaded || !slotValue || saving}>
          {i18n.t('settings.terminalPalette.follow')}
        </button>
        <button type="button" class="btn-secondary" disabled={!loaded || saving} onclick={cancel}>
          {i18n.t('settings.appearance.cancelPreview')}
        </button>
        <button type="button" class="btn-primary" disabled={!loaded || saving} onclick={apply}>
          {i18n.t('settings.appearance.apply')}
        </button>
      </div>
    </div>

    <label class="row auto-toggle">
      <input
        type="checkbox"
        checked={prefs.autoSwitchByMode}
        disabled={!loaded || saving}
        onchange={(e) => toggleAutoSwitch(e.currentTarget.checked)}
      />
      <span>{i18n.t('settings.terminalPalette.autoSwitch')}</span>
    </label>

    {#if prefs.autoSwitchByMode}
      <div class="slot-grid" role="group" aria-label={i18n.t('settings.terminalPalette.autoSwitch')}>
        <button
          type="button"
          class="slot-card"
          class:active={activeSlot === 'light'}
          aria-pressed={activeSlot === 'light'}
          onclick={() => selectSlot('light')}
        >
          <span class="slot-title">{i18n.t('settings.terminalPalette.lightSlot')}</span>
          <span class="slot-value">{schemeLabel(prefs.lightScheme)}</span>
        </button>
        <button
          type="button"
          class="slot-card"
          class:active={activeSlot === 'dark'}
          aria-pressed={activeSlot === 'dark'}
          onclick={() => selectSlot('dark')}
        >
          <span class="slot-title">{i18n.t('settings.terminalPalette.darkSlot')}</span>
          <span class="slot-value">{schemeLabel(prefs.darkScheme)}</span>
        </button>
      </div>
    {/if}

    <div
      class="live-preview"
      style="background:{previewScheme.background}; color:{previewScheme.foreground}; border-color:{previewScheme.selection};"
      aria-label={previewScheme.label}
    >
      <div class="preview-meta">
        <span>{previewScheme.label}</span>
        {#if slotValue}<code>{slotValue}</code>{/if}
      </div>
      <div class="preview-line">
        <span style="color:{previewScheme.ansi[2]};">ops@prod</span>:<span style="color:{previewScheme.ansi[4]};">~/app</span>$ kubectl get pods
      </div>
      <div class="preview-line">
        api-gateway-7d8f <span style="color:{previewScheme.ansi[2]};">Running</span> · worker <span style="color:{previewScheme.ansi[3]};">Pending</span> · sync <span style="color:{previewScheme.ansi[1]};">Error</span>
      </div>
    </div>
  </div>

  <div>
    <div class="filter-row">
      <input
        type="search" bind:value={query}
        placeholder={i18n.t('settings.terminalPalette.filter')} aria-label={i18n.t('settings.terminalPalette.filter')} class="input"
      />
      <div class="tone-pills" role="group">
        {#each (['all', 'light', 'dark'] as const) as mode (mode)}
          <button
            type="button"
            class="tone-pill"
            class:active={toneFilter === mode}
            aria-pressed={toneFilter === mode}
            onclick={() => { toneFilter = mode; }}
          >
            {i18n.t(
              mode === 'all'
                ? 'settings.terminalPalette.filterAll'
                : (mode === 'light' ? 'settings.terminalPalette.filterLight' : 'settings.terminalPalette.filterDark'),
            )}
          </button>
        {/each}
      </div>
    </div>
    <div class="help">
      {i18n.t(prefs.autoSwitchByMode ? 'settings.terminalPalette.autoSwitchHint' : 'settings.terminalPalette.hint')}
    </div>
  </div>

  <div class="grid grid-cols-2 gap-3">
    {#each filtered as scheme (scheme.name)}
      <button
        type="button"
        class="scheme-card"
        class:selected={slotValue === scheme.name}
        disabled={!loaded || saving} aria-pressed={slotValue === scheme.name}
        onclick={() => pick(scheme)}
        style="background: {scheme.background}; color: {scheme.foreground};
               border-color: {slotValue === scheme.name ? 'var(--color-accent-text)' : scheme.selection};"
        title={scheme.name}
      >
        <div class="scheme-label">{displaySchemeLabel(scheme)}</div>
        <div class="scheme-swatches">
          {#each scheme.ansi as c, i (`${scheme.name}-${i}`)}
            <span style="background: {c};"></span>
          {/each}
        </div>
        <div class="scheme-sample" style="color: {scheme.foreground};">
          $ echo "Hello, world"
        </div>
      </button>
    {/each}
  </div>
</div>

<style>
  .sticky-toolbar {
    position: sticky;
    top: -16px;
    z-index: 4;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px;
    margin-inline: -4px;
    background: var(--color-panel);
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-sm);
  }
  .toolbar-top {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .status-text {
    margin: 0;
    font-size: var(--text-compact);
    color: var(--color-fg-muted);
  }
  .auto-toggle {
    font-size: var(--text-compact);
    font-weight: 500;
    cursor: pointer;
  }
  .slot-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }
  .slot-card {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--color-border-soft);
    background: var(--color-panel-2);
    color: var(--color-fg);
    cursor: pointer;
    text-align: left;
  }
  .slot-card.active {
    border-color: var(--color-accent-text);
    box-shadow: 0 0 0 1px var(--color-accent-text);
    background: var(--color-surface-selected);
  }
  .slot-title {
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }
  .slot-value {
    font-size: var(--text-compact);
    font-weight: 600;
  }
  .live-preview {
    border: 1px solid;
    border-radius: var(--radius-sm);
    padding: 8px 10px;
    font-family: var(--font-mono);
    font-size: 12px;
    line-height: 1.45;
  }
  .preview-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 4px;
    font-family: var(--font-sans);
    font-size: var(--text-meta);
    opacity: 0.85;
  }
  .preview-line {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .filter-row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
  }
  .filter-row .input {
    flex: 1 1 200px;
  }
  .tone-pills {
    display: inline-flex;
    gap: 2px;
    padding: 2px;
    border-radius: var(--radius-sm);
    background: var(--color-panel-2);
    border: 1px solid var(--color-border-soft);
  }
  .tone-pill {
    padding: 4px 10px;
    border: 0;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--color-fg-muted);
    font-size: var(--text-meta);
    cursor: pointer;
  }
  .tone-pill.active {
    background: var(--color-panel);
    color: var(--color-accent-text);
    font-weight: 600;
  }
  .scheme-card {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    border-radius: 6px;
    border-width: 2px;
    border-style: solid;
    cursor: pointer;
    text-align: left;
    transition: transform 80ms ease-out;
    font-family: inherit;
  }
  .scheme-card:hover { transform: translateY(-1px); }
  .scheme-card.selected { box-shadow: 0 0 0 1px var(--color-accent-text); }
  .scheme-label { font-weight: 600; font-size: 12px; }
  .scheme-swatches {
    display: grid;
    grid-template-columns: repeat(16, 1fr);
    height: 10px;
    border-radius: 2px;
    overflow: hidden;
  }
  .scheme-swatches > span { display: block; }
  .scheme-sample {
    font-family: 'JetBrains Mono', monospace;
    font-size: 11px;
    opacity: 0.85;
  }
</style>
