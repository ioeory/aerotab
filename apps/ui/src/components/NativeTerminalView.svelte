<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import type { RpcClient } from '../lib/rpc';
  import { focusWebviewDesktop, focusTrace } from '../lib/desktopFocus';
  import { shouldAutoFocusTerminal } from '../lib/modalFocus';
  import { tauriInvoke } from '../lib/termgrid/tauriChannel';
  import {
    NativeTerminalController,
    type LinkModifier,
    type NativeRendererPref,
    type ThemeColors,
  } from '../lib/termgrid';

  interface Props {
    rpc: RpcClient;
    sessionId: string;
    occluded?: boolean;
    fontFamily?: string;
    fontSize?: number;
    fontWeight?: number;
    fontWeightBold?: number;
    linePadding?: number;
    scrollback?: number;
    cursorBlink?: boolean;
    altIsMeta?: boolean;
    ligatures?: boolean;
    theme?: ThemeColors;
    renderer?: NativeRendererPref;
    translucent?: boolean;
    transferDetect?: boolean;
    linkModifier?: LinkModifier;
    copyOnSelect?: boolean;
    writeInput?: (data: string) => void | Promise<void>;
    visible?: boolean;
    active?: boolean;
    onActivate?: () => void;
    onBell?: () => void;
    onTitle?: (title: string) => void;
    onExit?: () => void;
    onActivity?: () => void;
    onRaw?: (bytes: Uint8Array) => void;
    onTrzszDetected?: () => void;
    onZmodemHint?: () => void;
    onReady?: (ctl: NativeTerminalController) => void;
    onError?: (msg: string) => void;
  }

  let {
    rpc,
    sessionId,
    occluded = false,
    fontFamily = 'JetBrains Mono, Menlo, monospace',
    fontSize = 15,
    fontWeight = 400,
    fontWeightBold = 700,
    linePadding = 0,
    scrollback = 10_000,
    cursorBlink = true,
    altIsMeta = false,
    ligatures = false,
    theme,
    renderer = 'auto',
    translucent = false,
    transferDetect = false,
    linkModifier = 'none',
    copyOnSelect = false,
    writeInput,
    visible = true,
    active = true,
    onActivate,
    onBell,
    onTitle,
    onExit,
    onActivity,
    onRaw,
    onTrzszDetected,
    onZmodemHint,
    onReady,
    onError,
  }: Props = $props();

  let canvas: HTMLCanvasElement | null = $state(null);
  let input: HTMLTextAreaElement | null = $state(null);
  let controller: NativeTerminalController | null = $state(null);
  let surface: HTMLDivElement | null = $state(null);
  let surfaceError = $state('');
  let disposed = false;
  let scrollOffset = $state(0);
  let scrollHistory = $state(0);
  let scrollRows = $state(0);
  let scrollDrag: { pointerId: number; startY: number; startOffset: number } | null = null;

  const scrollTrackMetrics = $derived.by(() => {
    const history = Math.max(0, scrollHistory);
    const rows = Math.max(1, scrollRows);
    const total = history + rows;
    if (history <= 0) return null;
    const thumbRatio = Math.min(1, rows / total);
    // displayOffset=0 → live bottom → thumb at bottom; higher → scrolled into history.
    const maxOffset = history;
    const offset = Math.max(0, Math.min(maxOffset, scrollOffset));
    const travel = 1 - thumbRatio;
    const thumbTop = travel * (1 - (maxOffset === 0 ? 0 : offset / maxOffset));
    return { thumbRatio, thumbTop, maxOffset, offset };
  });

  function scrollToOffset(target: number) {
    const max = Math.max(0, scrollHistory);
    const next = Math.max(0, Math.min(max, Math.round(target)));
    const delta = next - scrollOffset;
    if (!delta) return;
    scrollOffset = next; // optimistic; frame will reconcile
    void rpc.call('terminal.scroll', { id: sessionId, cmd: { delta } }).catch(() => {});
  }

  function onScrollTrackPointerDown(ev: PointerEvent) {
    if (ev.button !== 0 || !scrollTrackMetrics || !surface) return;
    const track = ev.currentTarget as HTMLElement;
    const rect = track.getBoundingClientRect();
    if (rect.height <= 0) return;
    const metrics = scrollTrackMetrics;
    const thumbPx = metrics.thumbRatio * rect.height;
    const y = ev.clientY - rect.top;
    const thumbTopPx = metrics.thumbTop * rect.height;
    if (y < thumbTopPx || y > thumbTopPx + thumbPx) {
      // Click in the track: jump so the thumb centers on the click.
      const travel = Math.max(1, rect.height - thumbPx);
      const ratio = Math.max(0, Math.min(1, (y - thumbPx / 2) / travel));
      scrollToOffset(metrics.maxOffset * (1 - ratio));
    }
    scrollDrag = { pointerId: ev.pointerId, startY: ev.clientY, startOffset: scrollOffset };
    track.setPointerCapture(ev.pointerId);
    ev.preventDefault();
    ev.stopPropagation();
  }

  function onScrollTrackPointerMove(ev: PointerEvent) {
    if (!scrollDrag || scrollDrag.pointerId !== ev.pointerId || !scrollTrackMetrics) return;
    const track = ev.currentTarget as HTMLElement;
    const rect = track.getBoundingClientRect();
    const thumbPx = scrollTrackMetrics.thumbRatio * rect.height;
    const travel = Math.max(1, rect.height - thumbPx);
    const deltaRatio = (ev.clientY - scrollDrag.startY) / travel;
    // Dragging down decreases displayOffset (toward live bottom).
    scrollToOffset(scrollDrag.startOffset - deltaRatio * scrollTrackMetrics.maxOffset);
    ev.preventDefault();
  }

  function onScrollTrackPointerUp(ev: PointerEvent) {
    if (!scrollDrag || scrollDrag.pointerId !== ev.pointerId) return;
    scrollDrag = null;
    try { (ev.currentTarget as HTMLElement).releasePointerCapture(ev.pointerId); } catch { /* */ }
  }

  function fail(error: unknown) {
    const message = (error as Error)?.message ?? String(error);
    surfaceError = message;
    onError?.(message);
  }

  /**
   * Whether this surface may take DOM/IME focus.
   * `force` skips the `active` prop check: `aerotab:focus-pane` / pane chrome
   * can race Svelte's active flush.
   */
  function canTakeFocus(force = false) {
    const base = visible && !occluded && !document.hidden && !disposed
      && !surfaceError
      && document.documentElement?.dataset.aerotabResizing === undefined
      && document.documentElement?.dataset.aerotabOverlayOpen === undefined;
    return force ? base : base && active;
  }

  function canFocusSurface() {
    return canTakeFocus(false);
  }

  export function getController(): NativeTerminalController | null {
    return controller;
  }

  let desktopFocusRequest = 0;

  /**
   * `keepOsFocus`: the caller knows WebView2 already owns OS keyboard focus
   * (focus guard landed Win32 focus on the document window; window-restore
   * and aerotab:focus-pane paths). Skip the MoveFocus IPC: each MoveFocus
   * makes Chromium re-issue internal focus, raising another LostFocus/
   * GotFocus pair — tauri Focused then re-emits window-focus, the restore
   * chain re-runs focus(), and the loop tears down the IME composition
   * window on every keystroke (CJK input breaks).
   */
  export function focus(opts?: { force?: boolean; keepOsFocus?: boolean }) {
    const force = !!opts?.force;
    const keepOsFocus = !!opts?.keepOsFocus;
    const request = ++desktopFocusRequest;
    const apply = async () => {
      if (!canTakeFocus(force)) {
        focusTrace(`focus.apply: skip force=${force} visible=${visible} active=${active} occluded=${occluded} hidden=${document.hidden}`);
        return;
      }
      const target = controller;
      target?.focus(); // Keep first-click DOM focus synchronous.
      if (keepOsFocus) return;
      const focusedElement = document.activeElement;
      await focusWebviewDesktop();
      // IPC can outlive a pane switch or modal open.
      if (request !== desktopFocusRequest || !canTakeFocus(force) || controller !== target
        || (document.activeElement !== focusedElement && document.activeElement !== document.body)) return;
      target?.focus();
    };
    if (canFocusSurface()) return apply().catch(fail);
    if (!force) return Promise.resolve();
    return tick().then(apply).catch(fail);
  }

  onMount(() => {
    if (!canvas) return;
    const ctl = new NativeTerminalController({
      sessionId,
      onDrawReceipt: receipt => {
        const observer = (window as unknown as {
          __aerotabDebugDrawObserver?: {
            receipt: (r: import('../lib/termgrid/controller').DrawReceipt) => void;
            identity?: (session: string, controller: object, canvas: object) => void;
          };
        }).__aerotabDebugDrawObserver;
        if (canvas) observer?.identity?.(sessionId, ctl, canvas);
        observer?.receipt(receipt);
      },
      rpc,
      initialVisible: visible,
      canvas,
      onCanvasChange: (next) => { canvas = next; },
      input,
      fontFamily,
      fontSize,
      fontWeight,
      fontWeightBold,
      linePadding,
      scrollback,
      cursorBlink,
      altIsMeta,
      ligatures,
      theme,
      renderer,
      translucent,
      transferDetect,
      linkModifier,
      copyOnSelect,
      writeInput,
      onBell,
      onTitle,
      onExit,
      onActivity,
      onRaw,
      onTrzszDetected,
      onZmodemHint,
      onClipboard: (bytes) => {
        const text = new TextDecoder().decode(bytes);
        void navigator.clipboard.writeText(text).catch(() => {});
      },
      // First WebView click must flip activePaneId so focus does not stay on the previous pane.
      onActivate: () => onActivate?.(),
      onScrollState: (state) => {
        scrollOffset = state.displayOffset;
        scrollHistory = state.historySize;
        scrollRows = state.rows;
      },
    });
    controller = ctl;
    void ctl.start().then(async () => {
      if (disposed || surfaceError) return;
      if (tauriInvoke() && visible) {
        await ctl.waitForInitialDraw();
        if (disposed || surfaceError) return;
      }
      onReady?.(ctl);
      if (visible && active && !occluded && shouldAutoFocusTerminal(surface)) ctl.focus();
    }).catch((error: unknown) => { if (!disposed) fail(error); });
  });

  $effect(() => {
    controller?.setVisible(visible);
    void visible; void occluded; void active;
  });

  // Startup modal race (vault unlock `<dialog>`): the onMount `ctl.focus()` gate
  // is skipped while occluded, leaving `controller.focused=false`. When occlusion
  // clears while this pane is active and focus never armed, re-assert once.
  let occlusionFocusArmed = false;
  $effect(() => {
    if (disposed) return;
    if (!active || !visible || occluded) return;
    if (occlusionFocusArmed) return;
    if (!controller) return;
    occlusionFocusArmed = true;
    requestAnimationFrame(() => {
      if (disposed || !canFocusSurface() || !shouldAutoFocusTerminal(surface)) return;
      controller?.focus();
    });
  });

  $effect(() => {
    if (!active || !visible || occluded) controller?.blur();
  });

  $effect(() => {
    if (theme) controller?.setTheme(theme);
  });

  $effect(() => {
    controller?.setTranslucent(translucent);
  });

  $effect(() => {
    controller?.setFont({
      family: fontFamily,
      size: fontSize,
      weight: fontWeight,
      weightBold: fontWeightBold,
      linePadding,
    });
  });

  $effect(() => {
    controller?.setLinkModifier(linkModifier);
  });

  $effect(() => {
    controller?.setCopyOnSelect(copyOnSelect);
  });

  $effect(() => {
    controller?.setWriteInput(writeInput);
  });

  $effect(() => {
    controller?.setTransferDetect(transferDetect);
  });

  onDestroy(() => {
    disposed = true;
    void controller?.dispose();
    controller = null;
  });
</script>

<div bind:this={surface} id={`native-term-${sessionId}`} data-native-session={sessionId} data-native-input-active={active && visible && !occluded && !surfaceError} data-terminal-view-backend="webview" class="native-term absolute inset-0 min-h-0 min-w-0 overflow-hidden">
  {#if surfaceError}
    <div role="alert" class="absolute top-2 left-2 right-2 text-xs text-[var(--color-danger)] break-words">{surfaceError}</div>
  {/if}
  <canvas
    bind:this={canvas}
    class="block w-full h-full outline-none"
    tabindex="0"
  ></canvas>
  <!-- IME / composition target; visually hidden but focusable via controller.focus() -->
  <textarea
    bind:this={input}
    class="native-term-ime"
    autocomplete="off"
    autocapitalize="off"
    spellcheck="false"
    tabindex="0"
    aria-label="Terminal input"
  ></textarea>
  {#if scrollTrackMetrics}
    <div
      class="term-scrollbar"
      role="scrollbar"
      tabindex="-1"
      aria-controls={`native-term-${sessionId}`}
      aria-orientation="vertical"
      aria-valuemin={0}
      aria-valuemax={scrollTrackMetrics.maxOffset}
      aria-valuenow={scrollTrackMetrics.offset}
      aria-label="Terminal scrollback"
      onpointerdown={onScrollTrackPointerDown}
      onpointermove={onScrollTrackPointerMove}
      onpointerup={onScrollTrackPointerUp}
      onpointercancel={onScrollTrackPointerUp}
    >
      <div
        class="term-scrollbar-thumb"
        style:height="{Math.max(8, scrollTrackMetrics.thumbRatio * 100)}%"
        style:top="{scrollTrackMetrics.thumbTop * 100}%"
      ></div>
    </div>
  {/if}
</div>

<style>
  /*
   * Mirror xterm's helper textarea: focusable, in-flow stacking, no z-index:-1.
   * WebView2 drops key events to elements painted under the canvas (z-index < 0).
   * pointer-events:none so clicks hit the canvas; controller.focus() still works.
   */
  .term-scrollbar {
    position: absolute;
    top: 2px;
    right: 2px;
    bottom: 2px;
    width: 10px;
    z-index: 5;
    border-radius: 8px;
    background: transparent;
    pointer-events: auto;
    cursor: default;
  }
  .term-scrollbar:hover,
  .term-scrollbar:active {
    background: color-mix(in srgb, var(--color-scrollbar-thumb, #49515c) 18%, transparent);
  }
  .term-scrollbar-thumb {
    position: absolute;
    left: 1px;
    right: 1px;
    min-height: 8px;
    border-radius: 8px;
    background: var(--color-scrollbar-thumb, #49515c);
  }
  .term-scrollbar:hover .term-scrollbar-thumb,
  .term-scrollbar:active .term-scrollbar-thumb {
    background: var(--color-scrollbar-hover, #b5bcc6);
  }
  .native-term-ime {
    position: absolute;
    left: 0;
    top: 0;
    width: 20px;
    height: 20px;
    opacity: 0;
    border: 0;
    padding: 0;
    margin: 0;
    resize: none;
    overflow: hidden;
    caret-color: transparent;
    color: transparent;
    background: transparent;
    z-index: 1;
    pointer-events: none;
    outline: none;
  }
</style>
