<script lang="ts">
  // Terminal — full Tabby-parity options.
  // Persists to two settings keys:
  //   - `terminal` : rendering / xterm options + bell + restoreTabs + altIsMeta
  //                  + scrollOnInput + word separators + link modifier + bracketed paste
  //                  + paste warnings + flatten / trim + middle-click paste
  //   - `behavior` : copyOnSelect + rmbPaste (legacy keys retained for compat)
  //
  // M3 introduces many fields; defaults preserve current behaviour.

  import { onMount, onDestroy } from 'svelte';
  import type { RpcClient } from '../../../lib/rpc';
  import { settingsCoord } from '../../../lib/settingsStore.svelte';
  import { i18n } from '../../../lib/i18n.svelte';
  import { applyWindowSettings, getWindowSettings } from '../../../lib/windowSettings';
  import { getSessionInfo, type DesktopSessionInfo } from '../../../lib/sessionInfo';

  interface Props {
    rpc: RpcClient;
    onError: (msg: string) => void;
  }
  let { rpc, onError }: Props = $props();

  type Renderer = 'native' | 'dom' | 'canvas' | 'webgl';
  type BellMode = 'off' | 'visual' | 'audible';
  type RightClick = 'menu' | 'paste' | 'select-word';
  type LinkModifier = 'none' | 'ctrl' | 'alt' | 'meta';
  type PromptKind = 'none' | 'starship' | 'oh-my-posh' | 'oh-my-zsh';
  type PromptSymbolPreset = 'plain' | 'nerd';

  // terminal
  let scrollback = $state(2000);
  let cursorBlink = $state(true);
  let renderer = $state<Renderer>('native');
  let altIsMeta = $state(false);
  let scrollOnInput = $state(true);
  let bell = $state<BellMode>('off');
  let wordSeparator = $state(' ()[]{}\'",;:');
  let linkModifier = $state<LinkModifier>('none');
  let copyWithFormatting = $state(false);
  let bracketedPaste = $state(true);
  let pasteMultilineWarn = $state(true);
  let pasteFlattenNewlines = $state(false);
  let pasteTrimWhitespace = $state(false);
  let experimentalTransferDetection = $state(false);
  let autoOpenTerminal = $state(true);
  let restoreTabs = $state(true);

  // terminal prompt (XPipe-style non-invasive remote SSH prompt)
  let promptKind = $state<PromptKind>('none');
  let promptSymbolPreset = $state<PromptSymbolPreset>('plain');
  let promptCustomConfig = $state('');
  let promptOmzTheme = $state('robbyrussell');

  // behaviour
  let copyOnSelect = $state(false);
  let rightClickAction = $state<RightClick>('menu');
  let middleClickPaste = $state(false);

  // transparency (stored in settings key `window` for Rust startup compatibility)
  let opacity = $state(100);
  let acrylic = $state(false);
  let vibrancy = $state(false);
  let initialOpaqueLaunch = $state(true);
  let windowExtras: Record<string, unknown> = {};
  let appliedWindow: Record<string, unknown> = { ...getWindowSettings() };
  let windowLoaded = false;
  let desktopSession = $state<DesktopSessionInfo | null>(null);
  const showWaylandOpacityHint = $derived(!!desktopSession?.wayland && opacity < 100);
  const showOpacityRestartHint = $derived(initialOpaqueLaunch && (opacity < 99.5 || acrylic || vibrancy));

  function markDirty() { settingsCoord.markDirty('terminal'); }
  function markTransparencyDirty() {
    if (!loaded) return;
    settingsCoord.markDirty('terminal');
    applyWindowSettings({ ...getWindowSettings(), opacity, acrylic, vibrancy });
  }

  let loaded = $state(false);
  let loading = $state(false);
  let loadError = $state('');
  async function load() {
    if (loading) return;
    loading = true; loaded = false; loadError = '';
    try {
      const t = await rpc.call<{ value: unknown }>('settings.get', { key: 'terminal' });
      if (t.value && typeof t.value === 'object') {
        const v = t.value as Record<string, unknown>;
        if (typeof v.scrollback === 'number') scrollback = v.scrollback;
        if (typeof v.cursorBlink === 'boolean') cursorBlink = v.cursorBlink;
        if (v.renderer === 'native' || v.renderer === 'dom' || v.renderer === 'canvas' || v.renderer === 'webgl') {
          renderer = v.renderer;
        }
        if (typeof v.altIsMeta === 'boolean') altIsMeta = v.altIsMeta;
        if (typeof v.scrollOnInput === 'boolean') scrollOnInput = v.scrollOnInput;
        if (v.bell === 'off' || v.bell === 'visual' || v.bell === 'audible') bell = v.bell;
        if (typeof v.wordSeparator === 'string') wordSeparator = v.wordSeparator;
        if (v.linkModifier === 'none' || v.linkModifier === 'ctrl'
            || v.linkModifier === 'alt' || v.linkModifier === 'meta') linkModifier = v.linkModifier;
        if (typeof v.copyWithFormatting === 'boolean') copyWithFormatting = v.copyWithFormatting;
        if (typeof v.bracketedPaste === 'boolean') bracketedPaste = v.bracketedPaste;
        if (typeof v.pasteMultilineWarn === 'boolean') pasteMultilineWarn = v.pasteMultilineWarn;
        if (typeof v.pasteFlattenNewlines === 'boolean') pasteFlattenNewlines = v.pasteFlattenNewlines;
        if (typeof v.pasteTrimWhitespace === 'boolean') pasteTrimWhitespace = v.pasteTrimWhitespace;
        if (typeof v.experimentalTransferDetection === 'boolean') experimentalTransferDetection = v.experimentalTransferDetection;
        if (typeof v.autoOpenTerminal === 'boolean') autoOpenTerminal = v.autoOpenTerminal;
        if (typeof v.restoreTabs === 'boolean') restoreTabs = v.restoreTabs;
        if (v.prompt && typeof v.prompt === 'object') {
          const p = v.prompt as Record<string, unknown>;
          if (p.kind === 'none' || p.kind === 'starship' || p.kind === 'oh-my-posh' || p.kind === 'oh-my-zsh') {
            promptKind = p.kind;
          }
          if (p.symbolPreset === 'plain' || p.symbolPreset === 'nerd') {
            promptSymbolPreset = p.symbolPreset;
          }
          if (typeof p.customConfig === 'string') promptCustomConfig = p.customConfig;
          if (typeof p.omzTheme === 'string' && p.omzTheme.trim()) promptOmzTheme = p.omzTheme;
        }
      }
      const b = await rpc.call<{ value: unknown }>('settings.get', { key: 'behavior' });
      if (b.value && typeof b.value === 'object') {
        const v = b.value as Record<string, unknown>;
        if (typeof v.copyOnSelect === 'boolean') copyOnSelect = v.copyOnSelect;
        if (v.rightClickAction === 'menu' || v.rightClickAction === 'paste'
            || v.rightClickAction === 'select-word') {
          rightClickAction = v.rightClickAction;
        } else if (typeof v.rmbPaste === 'boolean') {
          // legacy migration: rmbPaste=true -> 'paste'
          rightClickAction = v.rmbPaste ? 'paste' : 'menu';
        }
        if (typeof v.middleClickPaste === 'boolean') middleClickPaste = v.middleClickPaste;
      }
      const w = await rpc.call<{ value: unknown }>('settings.get', { key: 'window' });
      if (w.value && typeof w.value === 'object') {
        const v = w.value as Record<string, unknown>;
        windowExtras = { ...v };
        if (typeof v.opacity === 'number') opacity = v.opacity;
        if (typeof v.acrylic === 'boolean') acrylic = v.acrylic;
        if (typeof v.vibrancy === 'boolean') vibrancy = v.vibrancy;
        applyWindowSettings(v, { replace: true });
      } else {
        windowExtras = {};
        opacity = 100;
        acrylic = false;
        vibrancy = false;
        applyWindowSettings({}, { replace: true });
      }
      initialOpaqueLaunch = opacity >= 99.5 && !acrylic && !vibrancy;
      appliedWindow = { ...getWindowSettings() };
      windowLoaded = true;
      loaded = true;
    } catch (e) {
      loadError = (e as Error).message ?? String(e);
      onError(`terminal load: ${loadError}`);
    } finally { loading = false; }
  }

  async function save() {
    if (!loaded) throw new Error(loadError || i18n.t('common.loading'));
    await rpc.call('settings.set', {
      key: 'terminal',
      value: {
        scrollback, cursorBlink, renderer, altIsMeta, scrollOnInput, bell,
        wordSeparator, linkModifier, copyWithFormatting, bracketedPaste,
        pasteMultilineWarn, pasteFlattenNewlines, pasteTrimWhitespace,
        experimentalTransferDetection,
        autoOpenTerminal, restoreTabs,
        prompt: {
          kind: promptKind,
          symbolPreset: promptSymbolPreset,
          customConfig: promptCustomConfig,
          omzTheme: promptOmzTheme.trim() || 'robbyrussell',
        },
      },
    });
    await rpc.call('settings.set', {
      key: 'behavior',
      value: {
        copyOnSelect,
        rightClickAction,
        // Retain legacy rmbPaste flag for backward compatibility with older code paths.
        rmbPaste: rightClickAction === 'paste',
        middleClickPaste,
      },
    });
    const nextWindow = { ...windowExtras, opacity, acrylic, vibrancy };
    await rpc.call('settings.set', { key: 'window', value: nextWindow });
    windowExtras = nextWindow;
    applyWindowSettings(nextWindow, { replace: true });
    appliedWindow = { ...getWindowSettings() };
    settingsCoord.bumpRev();
  }

  async function refreshDesktopSession() {
    try { desktopSession = await getSessionInfo(rpc); }
    catch { desktopSession = null; }
  }

  onMount(() => {
    settingsCoord.registerSaver('terminal', save);
    void (async () => {
      await load();
      await refreshDesktopSession();
    })();
  });
  onDestroy(() => {
    if (windowLoaded) applyWindowSettings(appliedWindow, { replace: true });
    settingsCoord.unregisterSaver('terminal');
  });
</script>

<div class="settings-section">
  <h2>{i18n.t('settings.nav.terminal')}</h2>
  {#if loadError}<div role="alert"><p>{loadError}</p><button type="button" class="btn-secondary" disabled={loading} onclick={load}>{i18n.t('common.refresh')}</button></div>
  {:else if loading}<p role="status">{i18n.t('common.loading')}</p>{/if}
  <fieldset disabled={!loaded || settingsCoord.saving} class="settings-fields">

  <div>
    <div class="section-h">Rendering</div>
    <label for="tm-renderer" class="lbl">Frontend</label>
    <select id="tm-renderer" bind:value={renderer} onchange={markDirty} class="select">
      <option value="native">Native (Rust VT + WebGL, default)</option>
      <option value="canvas">xterm Canvas</option>
      <option value="webgl">xterm WebGL</option>
      <option value="dom">xterm DOM (most compatible)</option>
    </select>
    <div class="help">Save 后就地切换前端并尽量保留滚动缓冲。Native 在 Rust 中解析 ANSI 并推送 damage 帧（IME、链接、鼠标上报、trzsz）。窗口半透明时仍走 Native（WebGL2 / Canvas2D）；仅 xterm Canvas/WebGL 会降级为 DOM。</div>
  </div>

  <div>
    <div class="section-h">{i18n.t('settings.terminal.transparency')}</div>
    <label for="tm-opacity" class="lbl">{i18n.t('settings.terminal.opacity', { value: opacity })}</label>
    <input
      id="tm-opacity"
      type="range"
      min="40"
      max="100"
      step="1"
      bind:value={opacity}
      oninput={markTransparencyDirty}
      class="opacity-range"
    />
    <div class="help">{i18n.t('settings.terminal.opacityHelp')}</div>
    {#if showOpacityRestartHint}
      <div class="help opacity-warn">{i18n.t('settings.terminal.opacityRestartHint')}</div>
    {/if}
    {#if showWaylandOpacityHint}
      <div class="help opacity-warn">{i18n.t('window.waylandOpacityHint')}</div>
    {/if}
    <label class="row mt-3">
      <input type="checkbox" bind:checked={acrylic} onchange={markTransparencyDirty} />
      {i18n.t('window.acrylic')}
    </label>
    <label class="row mt-2">
      <input type="checkbox" bind:checked={vibrancy} onchange={markTransparencyDirty} />
      {i18n.t('window.vibrancy')}
    </label>
  </div>

  <div>
    <div class="section-h">{i18n.t('settings.terminal.prompt')}</div>
    <label for="tm-prompt-kind" class="lbl">{i18n.t('settings.terminal.promptTool')}</label>
    <select id="tm-prompt-kind" bind:value={promptKind} onchange={markDirty} class="select">
      <option value="none">{i18n.t('settings.terminal.promptNone')}</option>
      <option value="starship">Starship</option>
      <option value="oh-my-posh">Oh My Posh</option>
      <option value="oh-my-zsh">Oh My Zsh</option>
    </select>
    <div class="help">{i18n.t('settings.terminal.promptHelp')}</div>
    {#if promptKind === 'starship' || promptKind === 'oh-my-posh'}
      <label for="tm-prompt-symbols" class="lbl mt-3">{i18n.t('settings.terminal.promptSymbols')}</label>
      <select id="tm-prompt-symbols" bind:value={promptSymbolPreset} onchange={markDirty} class="select">
        <option value="plain">{i18n.t('settings.terminal.promptSymbolsPlain')}</option>
        <option value="nerd">{i18n.t('settings.terminal.promptSymbolsNerd')}</option>
      </select>
      <label for="tm-prompt-custom" class="lbl mt-3">{i18n.t('settings.terminal.promptCustom')}</label>
      <textarea
        id="tm-prompt-custom"
        rows="5"
        bind:value={promptCustomConfig}
        oninput={markDirty}
        class="input prompt-textarea"
        placeholder={promptKind === 'starship' ? 'format = "$username@$hostname $directory$character"' : '{ "version": 3, "blocks": [] }'}
      ></textarea>
      <div class="help">{i18n.t('settings.terminal.promptCustomHelp')}</div>
    {:else if promptKind === 'oh-my-zsh'}
      <label for="tm-prompt-omz-theme" class="lbl mt-3">{i18n.t('settings.terminal.promptOmzTheme')}</label>
      <input
        id="tm-prompt-omz-theme"
        type="text"
        bind:value={promptOmzTheme}
        oninput={markDirty}
        class="input"
        placeholder="robbyrussell"
      />
      <div class="help">{i18n.t('settings.terminal.promptOmzHelp')}</div>
    {/if}
  </div>

  <div>
    <div class="section-h">Scrollback &amp; cursor</div>
    <div class="grid grid-cols-2 gap-3">
      <div>
        <label for="tm-scrollback" class="lbl">Scrollback lines</label>
        <input
          id="tm-scrollback" type="number" min="100" max="100000" step="500"
          bind:value={scrollback} oninput={markDirty} class="input"
        />
      </div>
    </div>
    <label class="row mt-3">
      <input type="checkbox" bind:checked={cursorBlink} onchange={markDirty} />
      Blinking cursor
    </label>
    <label class="row mt-2">
      <input type="checkbox" bind:checked={scrollOnInput} onchange={markDirty} />
      Scroll to bottom on user input
    </label>
  </div>

  <div>
    <div class="section-h">Keyboard</div>
    <label class="row">
      <input type="checkbox" bind:checked={altIsMeta} onchange={markDirty} />
      Treat Alt as Meta key
    </label>
  </div>

  <div>
    <div class="section-h">Bell</div>
    <label for="tm-bell" class="lbl">Bell mode</label>
    <select id="tm-bell" bind:value={bell} onchange={markDirty} class="select">
      <option value="off">Off</option>
      <option value="visual">Visual</option>
      <option value="audible">Audible</option>
    </select>
  </div>

  <div>
    <div class="section-h">Mouse</div>
    <label for="tm-right-click" class="lbl">Right-click action</label>
    <select
      id="tm-right-click"
      bind:value={rightClickAction}
      onchange={markDirty}
      class="select"
    >
      <option value="menu">Show context menu</option>
      <option value="paste">Paste</option>
      <option value="select-word">Select word</option>
    </select>
    <label class="row mt-3">
      <input type="checkbox" bind:checked={middleClickPaste} onchange={markDirty} />
      Middle-click pastes selection
    </label>
    <label class="row mt-2">
      <input type="checkbox" bind:checked={copyOnSelect} onchange={markDirty} />
      Copy on selection
    </label>
  </div>

  <div>
    <div class="section-h">Words &amp; links</div>
    <label for="tm-word-sep" class="lbl">Word separator characters</label>
    <input
      id="tm-word-sep"
      bind:value={wordSeparator}
      oninput={markDirty}
      class="input"
    />
    <label for="tm-link-mod" class="lbl">Hold this key to follow links</label>
    <select id="tm-link-mod" bind:value={linkModifier} onchange={markDirty} class="select">
      <option value="none">None (always clickable)</option>
      <option value="ctrl">Ctrl</option>
      <option value="alt">Alt</option>
      <option value="meta">Meta / Cmd</option>
    </select>
  </div>

  <div>
    <div class="section-h">Copy / paste</div>
    <label class="row">
      <input type="checkbox" bind:checked={copyWithFormatting} onchange={markDirty} />
      Copy with formatting (HTML)
    </label>
    <label class="row mt-2">
      <input type="checkbox" bind:checked={bracketedPaste} onchange={markDirty} />
      Use bracketed paste mode
    </label>
    <label class="row mt-2">
      <input type="checkbox" bind:checked={pasteMultilineWarn} onchange={markDirty} />
      Warn before pasting multi-line text
    </label>
    <label class="row mt-2">
      <input type="checkbox" bind:checked={pasteFlattenNewlines} onchange={markDirty} />
      Flatten line breaks on paste
    </label>
    <label class="row mt-2">
      <input type="checkbox" bind:checked={pasteTrimWhitespace} onchange={markDirty} />
      Trim trailing whitespace on paste
    </label>
  </div>

  <div>
    <div class="section-h">{i18n.t('settings.terminal.experimentalTransfers')}</div>
    <label class="row">
      <input type="checkbox" bind:checked={experimentalTransferDetection} onchange={markDirty} />
      {i18n.t('settings.terminal.detectTransfers')}
    </label>
    <div class="help">{i18n.t('settings.terminal.detectTransfersHelp')}</div>
  </div>

  <div>
    <div class="section-h">Startup</div>
    <label class="row">
      <input type="checkbox" bind:checked={autoOpenTerminal} onchange={markDirty} />
      Auto-open a terminal on launch
    </label>
    <label class="row mt-2">
      <input type="checkbox" bind:checked={restoreTabs} onchange={markDirty} />
      Restore previous tabs &amp; panes (requires M9 session-restore backend)
    </label>
  </div>
  </fieldset>
</div>
<style>
  .settings-fields { border: 0; padding: 0; min-width: 0; display: flex; flex-direction: column; gap: 24px; }
  .opacity-range { width: 100%; max-width: 380px; }
  .opacity-warn { color: var(--color-warning); }
  .prompt-textarea { font-family: var(--font-mono); font-size: 12px; width: 100%; resize: vertical; }
</style>
