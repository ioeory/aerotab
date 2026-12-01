<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import { diagnostics } from '../lib/diagnostics.svelte';
  import { createFloatFallback } from '../lib/nativeFloatFallback';
  import { i18n } from '../lib/i18n.svelte';
  import { settlePaneLayout } from '../lib/paneLayoutBarrier';
  import { traceView, traceLayout } from '../lib/viewCausalTrace';
  import { runNativeViewTransaction, recoverNativeInputRollback, viewTransactionSuperseded } from '../lib/nativeViewTransaction';
  import type { RpcClient } from '../lib/rpc';
  import {
    createNativeViewHost, nativeViewGeometry, nativeViewGeometryEquals, nativeSurfaceError,
    NATIVE_VIEW_OCCLUSION_EVENT, type TerminalViewBackend, type NativeViewConfig,
  } from '../lib/nativeViewHost';
  import { completeNativeFocusHandoff } from '../lib/nativeFocusHandoff';
  import { focusWebviewDesktop, focusTrace } from '../lib/desktopFocus';
  import { shouldAutoFocusTerminal } from '../lib/modalFocus';
  import { tracePaste } from '../lib/nativePasteTrace';
  import { NATIVE_ACTIVATION_EVENT, nativeActivationRouter, type NativeActivation } from '../lib/nativeActivation';
  import {
    createPasteRequestGate, listenNativePaste, listenNativeEvent,
    NATIVE_FONT_DELTA_EVENT, type FontDeltaRequest,
  } from '../lib/nativePasteBridge';
  import { createNativeInputQueue, quiesceAndDrainNativeInput, NATIVE_INPUT_EVENT, type NativeInputEvent } from '../lib/nativeInputBridge';
  import { tauriInvoke } from '../lib/termgrid/tauriChannel';
  import { Palette } from '../lib/termgrid/palette';
  import {
    NativeTerminalController,
    type LinkModifier,
    type NativeRendererPref,
    type ThemeColors,
  } from '../lib/termgrid';

  interface Props {
    rpc: RpcClient;
    sessionId: string;
    /** Existing native renderer is explicitly WebView compatibility, not an OS surface. */
    backend?: TerminalViewBackend;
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
    onRecovered?: (ctl: NativeTerminalController, backend: TerminalViewBackend, request: number) => void;
    writeNativeBytes?: (bytes: Uint8Array, valid: () => boolean) => Promise<void>;
    onNativePaste?: (text: string, valid: () => Promise<boolean>) => Promise<void>;
  }

  let {
    rpc,
    sessionId,
    backend = 'webview',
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
    onRecovered,
    onNativePaste,
    writeNativeBytes,
  }: Props = $props();

  let canvas: HTMLCanvasElement | null = $state(null);
  let input: HTMLTextAreaElement | null = $state(null);
  let controller: NativeTerminalController | null = $state(null);
  let surface: HTMLDivElement | null = $state(null);
  let hostAdapter: ReturnType<typeof createNativeViewHost> | null = null;
  let surfaceReady = $state(false);
  let surfaceError = $state('');
  let globalOccluded = $state(false);
  let disposed = false;
  let stagingNative = false;
  let committedNative = $state(false);
  let committedWebview = $state(false);
  let stagingWebview = $state(false);
  let webviewHandoff = $state(false);
  let reverseEpoch = 0;
  let transitionClosing = false;
  let stagingError: unknown = null;
  let releasingInput = false;
  let ackRecovering = $state(false);
  let inputBackpressure = $state(false);
  let rollbackPending = $state(false);
  let scrollOffset = $state(0);
  let scrollHistory = $state(0);
  let scrollRows = $state(0);
  let scrollDrag: { pointerId: number; startY: number; startOffset: number } | null = null;
  let pasteGate = createPasteRequestGate();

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
  let unlistenPaste: (() => void) | null = null;
  let unlistenInput: (() => void) | null = null;
  let unlistenActivation: (() => void) | null = null;
  let unlistenFontDelta: (() => void) | null = null;
  let inputQueue: ReturnType<typeof createNativeInputQueue> | null = null;
  function disposePaste() {
    pasteGate.dispose(); unlistenPaste?.(); unlistenPaste = null;
    unlistenActivation?.(); unlistenActivation = null;
    unlistenFontDelta?.(); unlistenFontDelta = null;
    inputQueue?.dispose(); unlistenInput?.(); unlistenInput = null;
  }
  let floatTransitionError = $state('');
  const floatFallback=createFloatFallback({
    native:()=>!!hostAdapter && !committedWebview,
    toWebview:async()=>{await stageWebviewSurface(-1);},
    toNative:async()=>{await stageNativeSurface(-1);},
  });
  onMount(()=>{
    let alive=true;
    const sync=()=>{if(!controller||!visible||occluded||globalOccluded||document.hidden||releasingInput||transitionClosing||stagingNative||stagingWebview)return;
      const floating=[...document.querySelectorAll<HTMLElement>('[data-workbench-float]')].some(el=>el.getClientRects().length>0);
      const focused=document.activeElement;
      const changing=floating?!!hostAdapter&&!committedWebview:committedWebview&&backend==='native-surface';
      void (startup??Promise.resolve()).then(()=>{if(!alive)return;return floatFallback.update(floating);}).then(()=>{floatTransitionError='';if(changing&&focused instanceof HTMLElement&&focused.isConnected&&!surface?.contains(focused)&&focused!==document.body)focused.focus({preventScroll:true});}).catch(error=>{if(alive)floatTransitionError=String(error);});
    };
    const observer=new MutationObserver(sync);observer.observe(document.body,{subtree:true,childList:true,attributes:true,attributeFilter:['data-workbench-float','hidden','class','style']});
    const timer=window.setInterval(sync,250);sync();
    return()=>{alive=false;observer.disconnect();window.clearInterval(timer);floatFallback.dispose();};
  });
  let startup: Promise<void> | null = null;
  let syncSurface: (() => void) | null = null;
  let requestSurfaceFocus: (() => void) | null = null;
  let cleanupSurface: (() => void) | null = null;

  function fail(error: unknown) {
    if (stagingNative) { stagingError = error; return; }
    const message = ((backend === 'native-surface' && !committedWebview) || committedNative)
      ? nativeSurfaceError(error).message : (error as Error)?.message ?? String(error);
    surfaceError = message;
    surfaceReady = false;
    if (!releasingInput && !inputQueue?.hasPending()) void hostAdapter?.dispose().catch(console.warn);
    onError?.(message);
  }

  function viewConfig(): NativeViewConfig {
    const palette = new Palette(theme);
    const rgb = (c: number) => [(c >> 16) & 255, (c >> 8) & 255, c & 255];
    return {
      fontFamily, fontSize, fontWeight, linePadding,
      foreground: rgb(palette.foreground), background: rgb(palette.background),
      palette: Array.from({ length: 16 }, (_, i) => rgb(palette.resolve(i, true))),
    };
  }

  /**
   * Whether this surface may take OS/DOM focus.
   * `force` skips the `active` prop check: `aerotab:focus-pane` / pane chrome
   * can race Svelte's active flush, and gating on `active` no-ops SetFocus.
   */
  function canTakeFocus(force = false) {
    // Query the occlusion marker live: `globalOccluded` mirrors an event that
    // the modal overlay effect does not re-dispatch on close, so the stale
    // value can lock pane focus out after returning from hosts/modals
    // (alt-tab back left focus stranded on sidebar buttons).
    const occludedNow = (() => {
      if (typeof document === 'undefined' || !document.body?.dataset) return globalOccluded;
      const marker = document.body.dataset.nativeViewOccluded;
      return marker === undefined ? globalOccluded : marker === 'true';
    })();
    const base = visible && !occluded && !occludedNow && !document.hidden && !disposed
      && !surfaceError && !ackRecovering && !rollbackPending
      && document.documentElement?.dataset.aerotabResizing === undefined
      && document.documentElement?.dataset.aerotabOverlayOpen === undefined;
    return force ? base : base && active;
  }

  function canFocusSurface() {
    return canTakeFocus(false);
  }

  /** Commit this request's post-modal visibility, even when sync's dirty loop is busy. */
  function requestPasteVisibility(): boolean {
    if (!hostAdapter || !canFocusSurface() || releasingInput || stagingWebview) return false;
    const geometry = surface && nativeViewGeometry(surface.getBoundingClientRect(), {
      width: window.innerWidth, height: window.innerHeight,
    }, window.devicePixelRatio);
    if (!geometry) return false;
    // Submit synchronously: canPaste waits this concrete queue/revision, never a future show.
    void hostAdapter.update(geometry, true, viewConfig()).catch(fail);
    return true;
  }

  async function mountSurface() {
    pasteGate = createPasteRequestGate();
    const invoke = tauriInvoke();
    if (!invoke || !surface) throw new Error('Tauri native view bridge unavailable');
    hostAdapter = createNativeViewHost({ sessionId, invoke, cfg: viewConfig() });
    if (!writeNativeBytes) throw new Error('Native input writer unavailable');
    inputQueue = createNativeInputQueue({
      sessionId, generation: () => hostAdapter?.generation() ?? null,
      write: (bytes, valid) => writeNativeBytes!(bytes, valid),
      ack: (seq) => hostAdapter!.acknowledgeInput(seq),
      onAckRecovery: pending => {
        ackRecovering = pending;
        // Deliberately not fatal: keep the same attachment/listener and retry
        // ACK only. Host readiness gates new input, not accepted reservations.
        void hostAdapter?.setInputRecovery(pending).catch(() => {});
        if (!pending && !disposed) syncSurface?.();
      },
      fail: () => { if (!disposed) fail(new Error('Native input bridge failed or overflowed')); },
    });
    const stopInput = await listenNativeEvent<NativeInputEvent>(NATIVE_INPUT_EVENT, event => inputQueue?.accept(event));
    if (disposed) { stopInput(); return; }
    unlistenInput = stopInput;
    const stopActivation = await listenNativeEvent<NativeActivation>(NATIVE_ACTIVATION_EVENT, event => {
      void nativeActivationRouter.accept(event, {
        sessionId,
        generation: () => hostAdapter?.generation() ?? null,
        // Inactive is exactly the state we must be able to activate. Visibility,
        // occlusion, handoff and generation remain independent safety gates.
        eligible: () => visible && !occluded && !globalOccluded && !document.hidden
          && !disposed && !surfaceError && !rollbackPending && !stagingWebview && !committedWebview,
        state: async () => await tauriInvoke()!('native_view_state', { sessionId }) as { generation?: string; focused?: boolean },
        activate: () => onActivate?.(),
      });
    });
    if (disposed) { stopActivation(); return; }
    unlistenActivation = stopActivation;
    // Register before attach/focus; absent listener always fails closed.
    const unlisten = await listenNativePaste((request) => {
      const generation = hostAdapter?.generation() ?? null;
      const token = pasteGate.accept(request, { sessionId, generation,
        eligible: canFocusSurface() && surfaceReady && !!onNativePaste });
      if (!token || !generation) return;
      const valid = async () => {
        await tick(); // Flush logical modal close/occlusion effects before inspecting its host update.
        return token.valid(hostAdapter?.generation() ?? null)
          && requestPasteVisibility()
          && await hostAdapter!.canPaste(generation, () => token.valid(hostAdapter?.generation() ?? null)
            && canFocusSurface() && !releasingInput && !stagingWebview).catch(() => { tracePaste('authorization', 'exception', request.requestId); return false; });
      };
      void onNativePaste!(request.text, valid).catch(() => {
        // Clipboard text/error payload must not enter diagnostic logs.
        onError?.('Native paste failed');
      }).finally(token.finish);
    });
    if (disposed) { unlisten(); return; }
    unlistenPaste = unlisten;
    const stopFont = await listenNativeEvent<FontDeltaRequest>(NATIVE_FONT_DELTA_EVENT, (request) => {
      if (request?.sessionId !== sessionId) return;
      if (hostAdapter?.generation() !== request.generation) return;
      if (!Number.isFinite(request.delta) || !request.delta) return;
      // Reuse the pane-level font zoom path (Ctrl+= / Ctrl+- / Ctrl+wheel).
      document.dispatchEvent(new CustomEvent('aerotab:terminal-font-delta', { detail: request.delta }));
    });
    if (disposed) { stopFont(); return; }
    unlistenFontDelta = stopFont;
    let started = false;
    let inputAcknowledged = false;
    let busy = false;
    let dirty = false;
    let lastGeometry = { x: 0, y: 0, width: 1, height: 1 };
    let lastConfig = '';
    let lastUpdate = '';
    let focusRestored = false;
    let focusRequest = 0;
    const sync = async () => {
      // A retained WebView owns visibility during/after reverse staging. Do not
      // resurrect a native draw gate from an unrelated ancestor mutation.
      if (disposed || surfaceError || !surface || stagingWebview || (committedWebview && !stagingNative)) return;
      // Cancel first-draw polling even while the main sync is awaiting a frame.
      const rectNow = surface && nativeViewGeometry(surface.getBoundingClientRect(), {
        width: window.innerWidth, height: window.innerHeight,
      }, window.devicePixelRatio);
      hostAdapter?.setDrawVisible(!!rectNow && visible && !occluded && !globalOccluded && !document.hidden);
      if (busy) { dirty = true; return; }
      if (disposed || surfaceError || !surface || stagingWebview || (committedWebview && !stagingNative)) return;
      busy = true;
      try {
        do {
          dirty = false;
          const rect = nativeViewGeometry(surface.getBoundingClientRect(), {
            width: window.innerWidth, height: window.innerHeight,
          }, window.devicePixelRatio);
          if (stagingWebview || (committedWebview && !stagingNative)) return;
          const shown = visible && !occluded && !globalOccluded && !document.hidden && !!rect;
          if (!started && !shown) continue;
          // Keep the first stable CSS bounds so subpixel observer noise cannot
          // advance host revisions or flap first-draw visibility.
          if (rect && (!started || !nativeViewGeometryEquals(rect, lastGeometry))) lastGeometry = rect;
          if (!started) {
            // terminal.attach + frame Channel must have completed before native view attach.
            await hostAdapter!.start(lastGeometry);
            started = true;
          }
          if (disposed) return;
          const cfg = viewConfig();
          const configKey = JSON.stringify(cfg);
          hostAdapter!.setFocusAllowed(canFocusSurface() && shown);
          if (!canFocusSurface() || !shown) focusRestored = false;
          const updateKey = JSON.stringify([lastGeometry, shown, configKey]);
          // Mutation/resize observers can report unchanged bounds (including our
          // own canvas style changes). Only real changes advance host revisions.
          if (updateKey !== lastUpdate) {
            const hiding = !shown;
            const update = hostAdapter!.update(lastGeometry, shown, configKey === lastConfig ? undefined : cfg);
            // Hide IPC runs SetFocus(parent) before SWP_HIDEWINDOW; modal fields
            // must wait for that OS handoff before input.focus().
            if (hiding) void update.finally(() => completeNativeFocusHandoff());
            await update;
            lastConfig = configKey;
            lastUpdate = updateKey;
          } else if (!shown) {
            completeNativeFocusHandoff();
          }
          if (!inputAcknowledged && !stagingNative) {
            await hostAdapter!.acknowledgeInput(0);
            inputAcknowledged = true;
          }
          // Every visible configuration/geometry update must draw its own revision;
          // an earlier frame or repeated wire sequence cannot authorize readiness/focus.
          if (shown && !(await hostAdapter!.waitForDraw())) continue;
          if (stagingNative) { hostAdapter!.setFocusAllowed(false); continue; }
          if (!surfaceReady) {
            if (!shown) continue;
            if (disposed || !visible || occluded || globalOccluded || document.hidden) continue;
            surfaceReady = true;
            if (controller) onReady?.(controller);
          }
          // Re-check latest props after async show: another pane/modal may now own focus.
          hostAdapter!.setFocusAllowed(canFocusSurface() && shown);
          if (!focusRestored && canFocusSurface() && shown && shouldAutoFocusTerminal(surface)) {
            const request = focusRequest;
            const result = await hostAdapter!.focus();
            if (request === focusRequest) {
              focusRestored = result === 'applied' && canFocusSurface() && visible && !occluded
                && !globalOccluded && !document.hidden && !disposed;
            }
          }
        } while (dirty && !disposed);
      } catch (error) { if (!disposed && !ackRecovering) fail(error); }
      finally { busy = false; }
    };
    syncSurface = () => { void sync(); };
    requestSurfaceFocus = () => {
      // Explicit activation must invalidate the previous restoration, even if a
      // show/first-draw transaction is already busy. Its dirty pass retries it.
      focusRequest++;
      focusRestored = false;
      void sync();
    };
    const ro = new ResizeObserver(() => { traceLayout('resize', surface); syncSurface?.(); });
    ro.observe(surface);
    // Changes to ancestor layout/class can move a pane without changing its size.
    const mo = new MutationObserver(() => { traceLayout('mutation', surface); syncSurface?.(); });
    for (let node: HTMLElement | null = surface; node; node = node.parentElement) {
      mo.observe(node, { attributes: true, attributeFilter: ['style', 'class', 'hidden'] });
    }
    const onOcclusion = (event: Event) => {
      globalOccluded = (event as CustomEvent<{ occluded: boolean }>).detail?.occluded === true;
      syncSurface?.(); // Do not wait for a paint when a modal is about to open.
    };
    window.addEventListener('resize', syncSurface);
    window.addEventListener('scroll', syncSurface, true);
    document.addEventListener('visibilitychange', syncSurface);
    document.addEventListener(NATIVE_VIEW_OCCLUSION_EVENT, onOcclusion);
    // Native GL failures can arise after attach. Never leave a silent blank surface.
    const health = window.setInterval(() => {
      if (started && surfaceReady && !disposed && visible && !occluded && !globalOccluded && !document.hidden) {
        void hostAdapter?.state().catch(fail);
      }
    }, 1000);
    cleanupSurface = () => {
      requestSurfaceFocus = null;
      ro.disconnect(); mo.disconnect(); window.clearInterval(health);
      window.removeEventListener('resize', syncSurface!);
      window.removeEventListener('scroll', syncSurface!, true);
      document.removeEventListener('visibilitychange', syncSurface!);
      document.removeEventListener(NATIVE_VIEW_OCCLUSION_EVENT, onOcclusion);
    };
    await sync();
  }

  /** WebView -> native only. Reuse the sole frame owner; never attach another Channel. */
  export async function stageNativeSurface(request = 0) {
    if ((backend !== 'webview' && !committedWebview) || committedNative || stagingNative || !controller) throw new Error('native staging unavailable');
    const source = controller;
    await settlePaneLayout(surface);
    if (disposed || controller !== source) throw viewTransactionSuperseded();
    const sourceConfig = JSON.stringify(viewConfig());
    const sourceBounds = surface?.getBoundingClientRect() ?? null;
    traceLayout('capture', surface);
    stagingNative = true;
    stagingError = null;
    let currentStatus = 'current';
    const current = () => {
      const bounds = surface?.getBoundingClientRect() ?? null;
      const status = disposed || transitionClosing ? 'disposed' : stagingError ? 'target-error' : controller !== source ? 'controller'
        : sourceConfig !== JSON.stringify(viewConfig()) ? 'config'
        : !nativeViewGeometryEquals(sourceBounds, bounds) ? 'geometry'
        : !visible || occluded || globalOccluded || document.hidden ? 'visibility' : 'current';
      currentStatus = status;
      traceView({ stage: 'transaction.current', status });
      traceLayout('current', surface);
      return status === 'current';
    };
    await runNativeViewTransaction({
      current,
      diagnostic: {
        direction: 'webview-to-native', reason: () => stagingError ? 'target-error' : currentStatus,
        report: event => diagnostics.record('app', 'terminal.view-switch', JSON.stringify(event)),
      },
      prepare: async () => {
        // Host attach captures the actual canonical target before source release.
        // It never changes the existing terminal_frames sink.
        await mountSurface();
        if (stagingError) throw stagingError;
        if (!hostAdapter || !(await hostAdapter.waitForDraw())) throw new Error('native staged draw unavailable');
        return hostAdapter.generation();
      },
      validate: receipt => !!receipt && receipt === hostAdapter?.generation(),
      drain: async () => {
        let timer: ReturnType<typeof setTimeout> | undefined;
        try {
          await Promise.race([source.quiesceWebviewInput(), new Promise<never>((_, reject) => {
            timer = setTimeout(() => reject(new Error('WebView input drain timeout')), 5000);
          })]);
        } finally { clearTimeout(timer); }
      },
      commit: async () => {
        if (!(await hostAdapter!.waitForDraw())) throw viewTransactionSuperseded();
        // Last await before the synchronous ownership flip. No source freeze is
        // needed during target preparation, so rollback keeps its input usable.
        if (!current()) throw viewTransactionSuperseded();
        await hostAdapter!.acknowledgeInput(0);
        if (!(await hostAdapter!.waitForDraw())) throw new Error('native commit revision not drawn');
        if (!current()) throw viewTransactionSuperseded();
        committedNative = true;
        committedWebview = false;
        stagingNative = false;
        surfaceReady = true;
        source.commitNativeSurface();
        hostAdapter!.setFocusAllowed(canFocusSurface());
        syncSurface?.();
      },
      rollback: async () => {
        const host = hostAdapter, queue = inputQueue;
        const retained = () => !disposed && !transitionClosing && controller === source && hostAdapter === host;
        const restore = async () => {
          if (!retained()) return;
          cleanupSurface?.(); cleanupSurface = null; syncSurface = null;
          try { await host?.dispose(); }
          finally {
            hostAdapter = null;
            inputQueue?.dispose(); inputQueue = null;
            unlistenInput?.(); unlistenInput = null;
            unlistenPaste?.(); unlistenPaste = null;
            unlistenFontDelta?.(); unlistenFontDelta = null;
            stagingNative = false; rollbackPending = false;
            if (!disposed && !transitionClosing) {
              source.resumeWebviewInput();
              if (shouldAutoFocusTerminal(surface)) source.focus();
              onRecovered?.(source, 'webview', request);
            }
          }
        };
        // ACK(0) may have enabled the target even if its RPC response was lost.
        // Freeze/capture it before detach; late delivered reservations still own
        // their bytes and must drain before source input can resume.
        if (host?.generation() && queue && retained()) {
          const drain = () => quiesceAndDrainNativeInput(host, queue);
          try { await drain(); }
          catch (error) {
            if (!retained()) return;
            rollbackPending = true;
            void recoverNativeInputRollback({current: retained, drain, rollback: restore})
              .catch(error => { if (retained()) onError?.(nativeSurfaceError(error).message); });
            throw error;
          }
        }
        await restore();
      },
    });
  }

  /** Native -> WebView uses the SAME controller and canonical snapshot draw. */
  export async function stageWebviewSurface(request = 0) {
    if (disposed || stagingWebview || !controller || !hostAdapter || !inputQueue) throw new Error('WebView staging unavailable');
    const source = controller, host = hostAdapter, queue = inputQueue;
    await settlePaneLayout(surface);
    if (disposed || controller !== source || hostAdapter !== host) throw viewTransactionSuperseded();
    const generation = host.generation(), epoch = ++reverseEpoch;
    const config = JSON.stringify(viewConfig());
    const sourceBounds = surface?.getBoundingClientRect() ?? null;
    let currentStatus = 'current';
    const current = () => {
      currentStatus = disposed ? 'disposed' : reverseEpoch !== epoch ? 'epoch'
        : controller !== source ? 'controller' : hostAdapter !== host ? 'host'
        : host.generation() !== generation ? 'generation' : JSON.stringify(viewConfig()) !== config ? 'config'
        : !nativeViewGeometryEquals(sourceBounds, surface?.getBoundingClientRect() ?? null) ? 'geometry'
        : !visible || occluded || globalOccluded || document.hidden ? 'visibility' : 'current';
      return currentStatus === 'current';
    };
    stagingWebview = true;
    let suspended = false;
    let drainTarget: number | null = null;
    const cut = { quiesceInput: async () => {
      if (drainTarget === null) drainTarget = await host.suspendForWebview();
      return drainTarget;
    } };
    const drainSource = () => quiesceAndDrainNativeInput(cut, queue);
    await runNativeViewTransaction({
      current,
      diagnostic: {
        direction: 'native-to-webview', reason: () => currentStatus,
        report: event => diagnostics.record('app', 'terminal.view-switch', JSON.stringify(event)),
      },
      prepare: async () => {
        await source.prepareWebviewSurface();
        await source.waitForDraw();
        return { generation, epoch };
      },
      validate: receipt => receipt.generation === generation && receipt.epoch === epoch,
      drain: async () => {
        // Start buffering target input before hiding source. The existing widget
        // keeps its generation and reservation counter; hiding is reversible.
        source.beginWebviewInputHandoff();
        webviewHandoff = true;
        await tick();
        if (shouldAutoFocusTerminal(surface)) source.focusWebviewHandoff();
        suspended = true;
        await drainSource();
      },
      commit: async () => {
        if (!current()) throw viewTransactionSuperseded();
        committedWebview = true; committedNative = false;
        stagingWebview = false; webviewHandoff = false;
        source.commitWebviewSurface();
        cleanupSurface?.(); cleanupSurface = null; syncSurface = null;
        // No await before ownership flip; late native callbacks remain scoped to
        // the old host generation and are disposed only after accepted ACK drain.
        disposePaste();
        hostAdapter = null;
        // Ownership is already committed; detach failure must not run source rollback.
        void host.dispose().catch(error => onError?.(nativeSurfaceError(error).message));
        if (canFocusSurface() && shouldAutoFocusTerminal(surface)) source.focus();
      },
      rollback: async () => {
        const retained = () => !disposed && !transitionClosing && controller === source && hostAdapter === host && host.generation() === generation;
        const restore = async () => {
          if (!retained()) return;
          await source.rollbackWebviewSurface();
          if (!retained()) return;
          if (suspended) await host.restoreAfterWebview();
          if (!retained()) return;
          stagingWebview = false; webviewHandoff = false; rollbackPending = false;
          host.setFocusAllowed(canFocusSurface());
          syncSurface?.();
          onRecovered?.(source, 'native-surface', request);
        };
        // Return the failed transaction promptly, but retain ownership and target
        // buffering until the background ACK-only recovery permits rollback.
        try {
          if (suspended) await drainSource();
          await restore();
        }
        catch (error) {
          if (!retained()) return;
          rollbackPending = true;
          void recoverNativeInputRollback({ current: retained,
            drain: drainSource, rollback: restore,
          }).catch(error => { if (retained()) onError?.(nativeSurfaceError(error).message); });
          throw error;
        }
      },
    });
  }

  export function cancelViewTransition() { transitionClosing = true; reverseEpoch++; inputQueue?.dispose(); }

  export function isRetainedNativeReady(expected: NativeTerminalController): boolean {
    return !disposed && !stagingWebview && !committedWebview && controller === expected && !!hostAdapter && surfaceReady && !surfaceError && !ackRecovering && !rollbackPending;
  }

  export function isRetainedWebviewReady(expected: NativeTerminalController): boolean {
    return !disposed && !releasingInput && !stagingNative && !committedNative && !surfaceError
      && backend === 'webview' && controller === expected && !expected.isDisposed();
  }

  export function getController(): NativeTerminalController | null {
    return controller;
  }

  let desktopFocusRequest = 0;

  /**
   * Native focus remains OS SetFocus via hostAdapter (not click-only).
   *
   * `keepOsFocus`: the caller knows WebView2 already owns OS keyboard focus
   * (focus guard landed Win32 focus on the document window; window-restore
   * and aerotab:focus-pane paths). Skip the MoveFocus IPC: each MoveFocus
   * makes Chromium re-issue internal focus, raising another LostFocus/
   * GotFocus pair — tauri Focused then re-emits window-focus, the restore
   * chain re-runs focus(), and the loop tears down the IME composition
   * window on every keystroke (CJK input breaks). Live trace showed this
   * feedback loop as ~2000 emit pairs in one typing session.
   */
  export function focus(opts?: { force?: boolean; keepOsFocus?: boolean }) {
    const force = !!opts?.force;
    const keepOsFocus = !!opts?.keepOsFocus;
    const request = ++desktopFocusRequest;
    // becameActive already has active=true: focus IME/OS synchronously so a
    // following mousedown default cannot reclaim the pane shell first.
    // force + not-yet-active: wait one tick for Svelte props, then proceed
    // even if `active` has not flushed yet — force callers (aerotab:focus-pane,
    // window-restore) are authoritative about the target pane; bailing out
    // here silently dropped focus on window reactivation.
    const apply = async () => {
      if (!canTakeFocus(force)) {
        focusTrace(`focus.apply: skip force=${force} visible=${visible} active=${active} occluded=${occluded}/${globalOccluded} hidden=${document.hidden}`);
        return;
      }
      if (((backend === 'native-surface' && !committedWebview) || committedNative)) {
        requestSurfaceFocus?.();
        hostAdapter?.setFocusAllowed(surfaceReady && canFocusSurface());
        if (surfaceReady) await hostAdapter?.focus();
      } else {
        const target = controller;
        target?.focus(); // Keep first-click DOM focus synchronous.
        if (keepOsFocus) return; // OS focus is already on WebView2; MoveFocus
        // would re-trigger Chromium focus events and loop the restore chain.
        const focusedElement = document.activeElement;
        await focusWebviewDesktop();
        // IPC can outlive a pane switch, modal open, or backend transition.
        if (request !== desktopFocusRequest || !canTakeFocus(force) || controller !== target
          || (document.activeElement !== focusedElement && document.activeElement !== document.body)
          || ((backend === 'native-surface' && !committedWebview) || committedNative)) return;
        target?.focus();
      }
    };
    if (canFocusSurface()) return apply().catch(fail);
    if (!force) return Promise.resolve();
    return tick().then(apply).catch(fail);
  }

  /** Await OS view detach before mounting another view of this same engine. */
  export async function release() {
    releasingInput = true;
    // A view switch is not session cancellation: keep generation and listener alive
    // until the frozen host's final reserved sequence has reached writer + ACK.
    cleanupSurface?.();
    cleanupSurface = null;
    syncSurface = null;
    hostAdapter?.setDrawVisible(false);
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      await Promise.race([
        (async () => {
          await startup;
          if (hostAdapter && inputQueue) {
            await quiesceAndDrainNativeInput(hostAdapter, inputQueue);
          }
        })(),
        new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error('native input handoff timeout')), 5000); }),
      ]);
    } catch (error) {
      // Do not detach, cancel accepted writes, or claim the replacement is ready.
      const message = nativeSurfaceError(error).message;
      surfaceError = message;
      onError?.(message);
      throw error;
    } finally { clearTimeout(timer); }
    disposed = true;
    disposePaste();
    await hostAdapter?.dispose();
    await controller?.dispose();
  }

  onMount(() => {
    globalOccluded = document.body.dataset.nativeViewOccluded === 'true';
    if (!canvas) return;
    const ctl = new NativeTerminalController({
      sessionId,
      // Capability installed only by the backend's debug-assertions + E2E-env harness.
      // Release builds install no sink; no terminal content or input is exposed.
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
      nativeSurface: ((backend === 'native-surface' && !committedWebview) || committedNative),
      rpc,
      canvas,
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
      onInputBackpressure: blocked => { inputBackpressure = blocked; },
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
      // Same callback as native HWND activation: first WebView click must also
      // flip activePaneId so focus does not stay on the previous pane.
      onActivate: () => onActivate?.(),
      onScrollState: (state) => {
        scrollOffset = state.displayOffset;
        scrollHistory = state.historySize;
        scrollRows = state.rows;
      },
    });
    controller = ctl;
    startup = ctl.start().then(async () => {
      if (disposed) return;
      if (((backend === 'native-surface' && !committedWebview) || committedNative)) await mountSurface();
      if (disposed || surfaceError) return;
      if (backend === 'webview') {
        if (tauriInvoke()) {
          await ctl.waitForInitialDraw();
          if (disposed || surfaceError) return;
        }
        onReady?.(ctl);
        if (visible && active && !occluded && !globalOccluded && shouldAutoFocusTerminal(surface)) ctl.focus();
      }
    }).catch((error: unknown) => { if (!disposed) fail(error); });
  });

  $effect(() => {
    controller?.setVisible(visible && !occluded && !globalOccluded);
    void visible; void occluded; void globalOccluded; void active;
    hostAdapter?.setFocusAllowed(!!canFocusSurface());
    syncSurface?.();
  });

  // Startup modal race (vault unlock `<dialog>`): the webview backend's
  // onMount `ctl.focus()` gate is skipped while occluded, leaving
  // `controller.focused=false` — `onKey` then drops every keydown until a
  // manual click/alt-tab. When occlusion clears while this pane is the
  // active target and the controller never armed focus, re-assert it once.
  let occlusionFocusArmed = false;
  $effect(() => {
    if (backend !== 'webview' || disposed) return;
    if (globalOccluded || !active || !visible || occluded) return;
    if (occlusionFocusArmed) return;
    // The controller can be null while `startup` is still resolving; retry on
    // the next effect flush instead of scheduling a separate timer.
    if (!controller) return;
    occlusionFocusArmed = true;
    requestAnimationFrame(() => {
      if (disposed || backend !== 'webview' || !canFocusSurface() || !shouldAutoFocusTerminal(surface)) return;
      controller?.focus();
    });
  });

  $effect(() => {
    if (!active || !visible || occluded || globalOccluded) controller?.blur();
  });

  $effect(() => {
    void theme; void fontFamily; void fontSize; void fontWeight; void linePadding;
    if (((backend === 'native-surface' && !committedWebview) || committedNative)) syncSurface?.();
  });

  $effect(() => {
    if (theme) controller?.setTheme(theme);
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
    disposePaste();
    cleanupSurface?.();
    syncSurface = null;
    void hostAdapter?.dispose().catch(console.warn);
    void controller?.dispose();
    controller = null;
  });
</script>

<div bind:this={surface} id={`native-term-${sessionId}`} data-native-session={sessionId} data-native-input-active={active && visible && !occluded && !globalOccluded && !surfaceError && !rollbackPending} data-terminal-view-backend={backend} class="native-term absolute inset-0 min-h-0 min-w-0 overflow-hidden">
  {#if floatTransitionError}<div role="alert" class="absolute bottom-2 left-2 z-30 text-xs">{i18n.t('workbench.nativeCovered')}: {floatTransitionError}</div>{/if}
  {#if inputBackpressure}
    <div role="alert" class="absolute bottom-2 left-2 right-2 text-xs text-[var(--color-warning)]">{i18n.t('terminal.inputBackpressure')}</div>
  {/if}
  {#if ackRecovering || rollbackPending}
    <div role="status" class="absolute top-2 left-2 right-2 text-xs text-[var(--color-warning)] break-words">{i18n.t('terminal.nativeAckRecovery')}</div>
  {/if}
  {#if surfaceError}
    <div role="alert" class="absolute top-2 left-2 right-2 text-xs text-[var(--color-danger)] break-words">{surfaceError}</div>
  {/if}
  <canvas
    hidden={((backend === 'native-surface' && !committedWebview) || committedNative) && !webviewHandoff}
    aria-hidden={((backend === 'native-surface' && !committedWebview) || committedNative)}
    bind:this={canvas}
    class="block w-full h-full outline-none"
    tabindex={((backend === 'native-surface' && !committedWebview) || committedNative) ? -1 : 0}
    style:display={((backend === 'native-surface' && !committedWebview) || committedNative) && !webviewHandoff ? 'none' : undefined}
  ></canvas>
  <!-- IME / composition target; visually hidden but focusable via controller.focus() -->
  <textarea
    bind:this={input}
    hidden={((backend === 'native-surface' && !committedWebview) || committedNative) && !webviewHandoff}
    disabled={((backend === 'native-surface' && !committedWebview) || committedNative) && !webviewHandoff}
    class="native-term-ime"
    autocomplete="off"
    autocapitalize="off"
    spellcheck="false"
    tabindex="0"
    aria-label="Terminal input"
  ></textarea>
  {#if scrollTrackMetrics && !(((backend === 'native-surface' && !committedWebview) || committedNative) && !webviewHandoff)}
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
