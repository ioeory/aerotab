<script lang="ts">
  import {
    Clipboard,
    FolderOpen,
    HardDrive,
    Keyboard,
    MonitorUp,
    Plus,
    RefreshCw,
    ShieldAlert,
    Trash2,
    Volume2,
    VolumeX,
    X,
  } from '@lucide/svelte';
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import { i18n } from '../lib/i18n.svelte';
  import {
    ACTION_AUDIO_MUTE_OFF,
    ACTION_AUDIO_MUTE_ON,
    ACTION_CTRL_ALT_DEL,
    ACTION_VISIBLE_OFF,
    ACTION_VISIBLE_ON,
    buildRemoteWsUrl,
    mapContainedPointer,
    RemoteDesktopClient,
    type RemoteStatusPayload,
  } from '../lib/remoteDesktopClient';
  import { tauriInvoke, type RpcClient } from '../lib/rpc';
  import type { RemoteDriveShare, SessionMeta } from '../lib/types';
  import { isDesktopRuntime } from '../lib/webCapabilities';

  interface Props {
    session: SessionMeta;
    rpc: RpcClient;
    active: boolean;
    visible: boolean;
    occluded?: boolean;
    inMultiPane?: boolean;
    onActivate?: () => void;
    onClose: () => void;
    onOpenExternal?: () => void;
    onRequestVaultUnlock?: () => void;
    onReconnect?: (opts?: { overrideIgnoreCert?: boolean; password?: string }) => Promise<void>;
  }

  let {
    session,
    rpc,
    active,
    visible,
    occluded = false,
    inMultiPane = false,
    onActivate,
    onClose,
    onOpenExternal,
    onRequestVaultUnlock,
    onReconnect,
  }: Props = $props();

  const isDesktop = isDesktopRuntime();
  const remoteMeta = $derived(session.remote);
  const proto = $derived<'rdp' | 'vnc'>(
    remoteMeta?.kind ?? (session.kind === 'Vnc' ? 'vnc' : 'rdp'),
  );
  const isRdp = $derived(proto === 'rdp');

  let containerEl = $state<HTMLDivElement | null>(null);
  let canvasEl = $state<HTMLCanvasElement | null>(null);
  let imeInputEl = $state<HTMLTextAreaElement | null>(null);

  let client: RemoteDesktopClient | null = null;
  let stage = $state<string>('connecting');
  let statusMessage = $state<string>('');
  let certSha256 = $state<string | null>(null);
  let tlsSkipped = $state<boolean>(false);
  let fps = $state<number | null>(null);
  let rttMs = $state<number | null>(null);
  let fbWidth = $state<number>(1280);
  let fbHeight = $state<number>(800);
  let cursorCss = $state<string>('default');

  let scaleMode = $state<'dynamic' | 'fit' | 'actual'>(
    untrack(() => session.remote?.scaleMode ?? 'dynamic'),
  );
  let audioMuted = $state<boolean>(untrack(() => !(session.remote?.rdpAudio ?? true)));
  let grabKeyboard = $state<boolean>(false);
  let lastRightCtrlAt = 0;

  let drivesPopoverOpen = $state<boolean>(false);
  let drivesList = $state<RemoteDriveShare[]>([]);
  let drivesDirtyNotice = $state<boolean>(false);
  let drivesLoading = $state<boolean>(false);
  let passwordPrompt = $state<string>('');
  let reconnecting = $state<boolean>(false);

  let resizeTimer: ReturnType<typeof setTimeout> | null = null;
  let lastRequestedSize = '';
  let composing = false;

  const hasCertError = $derived(
    !!certSha256 &&
      (stage === 'error' || stage === 'disconnected') &&
      /cert|tls|certificate|verify|untrusted/i.test(statusMessage),
  );

  function focusInputSurface() {
    onActivate?.();
    imeInputEl?.focus({ preventScroll: true });
  }

  function mapClientToRemoteCoords(clientX: number, clientY: number): [number, number] {
    if (!canvasEl) return [0, 0];
    return mapContainedPointer(clientX, clientY, canvasEl.getBoundingClientRect(), fbWidth, fbHeight);
  }

  function handlePointerMove(ev: PointerEvent) {
    if (ev.target !== canvasEl || !client) return;
    const [x, y] = mapClientToRemoteCoords(ev.clientX, ev.clientY);
    client.sendPointer(x, y, ev.buttons, 0, 0);
  }

  function handlePointerDown(ev: PointerEvent) {
    if (ev.target !== canvasEl) return;
    focusInputSurface();
    if (!client) return;
    try {
      (ev.currentTarget as HTMLElement).setPointerCapture(ev.pointerId);
    } catch {
      // Ignore synthetic events without active pointerId.
    }
    const [x, y] = mapClientToRemoteCoords(ev.clientX, ev.clientY);
    client.sendPointer(x, y, ev.buttons, 0, 0);
  }

  function handlePointerUp(ev: PointerEvent) {
    if (ev.target !== canvasEl || !client) return;
    try {
      (ev.currentTarget as HTMLElement).releasePointerCapture(ev.pointerId);
    } catch {
      // Ignore if not captured.
    }
    const [x, y] = mapClientToRemoteCoords(ev.clientX, ev.clientY);
    client.sendPointer(x, y, ev.buttons, 0, 0);
  }

  function handleWheel(ev: WheelEvent) {
    if (ev.target !== canvasEl || !client) return;
    ev.preventDefault();
    const [x, y] = mapClientToRemoteCoords(ev.clientX, ev.clientY);
    const wy = ev.deltaY < 0 ? 120 : ev.deltaY > 0 ? -120 : 0;
    const wx = ev.deltaX < 0 ? -120 : ev.deltaX > 0 ? 120 : 0;
    client.sendPointer(x, y, ev.buttons, wx, wy);
  }

  function handleKeyDown(ev: KeyboardEvent) {
    if (!active || !visible || occluded || drivesPopoverOpen) return;
    if (composing || ev.isComposing || ev.key === 'Process') return;

    if (ev.code === 'ControlRight' && !ev.repeat) {
      const now = Date.now();
      if (grabKeyboard && now - lastRightCtrlAt < 450) {
        grabKeyboard = false;
        lastRightCtrlAt = 0;
        ev.preventDefault();
        ev.stopPropagation();
        return;
      }
      lastRightCtrlAt = now;
    }

    if (!client) return;
    ev.preventDefault();
    ev.stopPropagation();
    client.sendKey(ev, true);
  }

  function handleKeyUp(ev: KeyboardEvent) {
    if (!active || !visible || occluded || drivesPopoverOpen) return;
    if (composing || ev.isComposing) return;
    if (!client) return;
    ev.preventDefault();
    ev.stopPropagation();
    client.sendKey(ev, false);
  }

  function handleCompositionStart() {
    composing = true;
  }

  function handleCompositionEnd(ev: CompositionEvent) {
    composing = false;
    const text = ev.data || imeInputEl?.value || '';
    if (imeInputEl) imeInputEl.value = '';
    if (text && client) {
      client.sendUnicodeText(text);
    }
  }

  function handleImeInput() {
    if (composing || !imeInputEl) return;
    // Composition handles non-ASCII IME text; plain keys already went through keydown.
    imeInputEl.value = '';
  }

  function scheduleDynamicResize() {
    if (scaleMode !== 'dynamic' || !containerEl || !client) return;
    if (document.documentElement.dataset.aerotabResizing === '1') return;
    if (resizeTimer) clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => {
      resizeTimer = null;
      if (!containerEl || !client || scaleMode !== 'dynamic') return;
      if (document.documentElement.dataset.aerotabResizing === '1') {
        scheduleDynamicResize();
        return;
      }
      const w = Math.max(320, Math.floor(containerEl.clientWidth) & ~1);
      const h = Math.max(240, Math.floor(containerEl.clientHeight) & ~1);
      const sig = `${w}x${h}`;
      if (sig === lastRequestedSize || (w === fbWidth && h === fbHeight)) return;
      lastRequestedSize = sig;
      client.requestResize(w, h);
    }, 350);
  }

  function connectClient() {
    if (!canvasEl || !remoteMeta) return;
    client?.disconnect();
    stage = 'connecting';
    statusMessage = '';
    certSha256 = null;
    tlsSkipped = remoteMeta.ignoreCert;

    const c = new RemoteDesktopClient(proto, canvasEl, {
      onStatus: (st: RemoteStatusPayload) => {
        stage = st.stage;
        if (st.message !== undefined) statusMessage = st.message;
        if (st.cert_sha256) certSha256 = st.cert_sha256;
        if (st.tls_verify_skipped !== undefined) tlsSkipped = st.tls_verify_skipped;
        if (st.metrics?.fps !== undefined) fps = st.metrics.fps;
        if (st.metrics?.rtt_ms !== undefined) rttMs = st.metrics.rtt_ms;
      },
      onResize: (w, h) => {
        fbWidth = w;
        fbHeight = h;
      },
      onClipboard: (text) => {
        if (!text) return;
        void navigator.clipboard?.writeText(text).catch(() => {});
      },
      onCursorCss: (css) => {
        cursorCss = css;
      },
      onDisconnect: (reason) => {
        stage = 'disconnected';
        if (reason && !statusMessage) statusMessage = reason;
        grabKeyboard = false;
      },
    });
    const url = buildRemoteWsUrl(session.id, {
      desktop: isDesktop,
      wsPort: remoteMeta.wsPort,
      wsToken: remoteMeta.wsToken,
    });
    c.connect(url);
    client = c;
  }

  async function syncClipboardToRemote() {
    if (!client) return;
    try {
      const text = await navigator.clipboard?.readText();
      if (text) client.sendClipboard(text);
    } catch {
      // Clipboard read requires user focus/permission in some browsers.
    }
  }

  function toggleAudioMute() {
    audioMuted = !audioMuted;
    client?.sendAction(audioMuted ? ACTION_AUDIO_MUTE_ON : ACTION_AUDIO_MUTE_OFF);
  }

  async function toggleDrivesPopover() {
    if (!isDesktop || !isRdp || !remoteMeta?.profileId) return;
    drivesPopoverOpen = !drivesPopoverOpen;
    if (!drivesPopoverOpen) return;
    drivesLoading = true;
    try {
      const rows = await rpc.call<RemoteDriveShare[]>('remoteDesktop.getLocalDrives', {
        profile_id: remoteMeta.profileId,
      });
      drivesList = Array.isArray(rows) ? rows : [];
    } catch {
      drivesList = [];
    } finally {
      drivesLoading = false;
    }
  }

  async function addLocalDrive() {
    if (!isDesktop || !remoteMeta?.profileId) return;
    const picked = await tauriInvoke<string | null>('pick_directory');
    if (!picked) return;
    const parts = picked.replace(/[/\\]+$/, '').split(/[/\\]/);
    const baseName = parts[parts.length - 1] || `Drive${drivesList.length + 1}`;
    const next = [...drivesList, { name: baseName, path: picked, read_only: false }];
    await saveDrives(next);
  }

  async function saveDrives(next: RemoteDriveShare[]) {
    if (!remoteMeta?.profileId) return;
    const saved = await rpc.call<RemoteDriveShare[]>('remoteDesktop.setLocalDrives', {
      profile_id: remoteMeta.profileId,
      drives: next,
    });
    drivesList = Array.isArray(saved) ? saved : next;
    drivesDirtyNotice = true;
  }

  async function triggerReconnect(opts?: { overrideIgnoreCert?: boolean; password?: string }) {
    if (!onReconnect || reconnecting) return;
    reconnecting = true;
    try {
      await onReconnect(opts);
    } finally {
      reconnecting = false;
    }
  }

  $effect(() => {
    const _sessionKey = `${session.id}:${remoteMeta?.wsPort ?? ''}`;
    if (canvasEl && remoteMeta && !session.connection) {
      queueMicrotask(() => connectClient());
    }
  });

  $effect(() => {
    const shown = visible && !occluded;
    client?.sendAction(shown ? ACTION_VISIBLE_ON : ACTION_VISIBLE_OFF);
    if (!shown) {
      client?.releasePool();
    }
    if (!shown || !active) {
      grabKeyboard = false;
    }
  });

  $effect(() => {
    if (scaleMode === 'dynamic') {
      scheduleDynamicResize();
    }
  });

  $effect(() => {
    const handler = (ev: Event) => {
      const detail = (ev as CustomEvent<{ sessionId?: string }>).detail;
      if (!detail?.sessionId || detail.sessionId === session.id) {
        if (drivesPopoverOpen || session.connection?.status === 'failed' || stage === 'disconnected' || stage === 'error') {
          return;
        }
        const activeEl = document.activeElement;
        if (
          activeEl instanceof HTMLElement &&
          activeEl !== imeInputEl &&
          activeEl.closest(`[data-remote-session="${CSS.escape(session.id)}"]`) &&
          activeEl.matches('input, button, select, textarea')
        ) {
          return;
        }
        void tick().then(() => imeInputEl?.focus({ preventScroll: true }));
      }
    };
    document.addEventListener('aerotab:focus-pane', handler);
    return () => document.removeEventListener('aerotab:focus-pane', handler);
  });

  onMount(() => {
    const observer = new ResizeObserver(() => scheduleDynamicResize());
    if (containerEl) observer.observe(containerEl);

    const onBlur = () => {
      grabKeyboard = false;
    };
    window.addEventListener('blur', onBlur);

    return () => {
      observer.disconnect();
      window.removeEventListener('blur', onBlur);
    };
  });

  onDestroy(() => {
    if (resizeTimer) clearTimeout(resizeTimer);
    client?.disconnect();
    client = null;
  });
</script>

<div
  class="remote-pane-root relative flex h-full w-full min-h-0 min-w-0 flex-col bg-[#0b0e14] select-none"
  data-remote-session={session.id}
  data-remote-grab-active={grabKeyboard && active && visible && !occluded ? 'true' : 'false'}
>
  <!-- Compact single-row 24px control bar -->
  <div
    class="relative z-20 flex h-6 shrink-0 items-center gap-1 border-b border-[var(--color-border-soft)] bg-[var(--color-panel)] px-1.5 text-[11px] text-[var(--color-fg-muted)]"
  >
    {#if !inMultiPane}
      <span class="rounded bg-[var(--color-bg-elevated)] px-1 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-[var(--color-fg)]">
        {proto}
      </span>
    {:else}
      <span
        role="button"
        tabindex="-1"
        class="pane-drag-handle flex items-center gap-1 rounded bg-[var(--color-bg-elevated)] px-1 py-0.5 text-[10px] font-semibold uppercase tracking-wide text-[var(--color-fg)] cursor-grab active:cursor-grabbing"
        title={i18n.t('pane.movePane')}
      >
        {proto}
      </span>
    {/if}

    <span class="truncate font-medium text-[var(--color-fg)]" title={session.title}>
      {remoteMeta ? `${remoteMeta.host}:${remoteMeta.port}` : session.title}
    </span>

    <span
      class="inline-block h-1.5 w-1.5 shrink-0 rounded-full {stage === 'ready' || stage === 'connected'
        ? 'bg-emerald-500'
        : stage === 'connecting' || stage === 'tcp_connect' || stage === 'tls_handshake' || stage === 'auth' || stage === 'authenticating'
          ? 'bg-amber-400 animate-pulse'
          : 'bg-rose-500'}"
      title={statusMessage || stage}
    ></span>

    {#if fps !== null || rttMs !== null}
      <span class="hidden sm:inline text-[10px] tabular-nums opacity-75">
        {fps !== null ? `${fps}fps` : ''}{fps !== null && rttMs !== null ? ' · ' : ''}{rttMs !== null ? `${rttMs}ms` : ''}
      </span>
    {/if}
    {#if tlsSkipped}
      <span
        class="hidden md:inline rounded bg-amber-500/15 px-1 text-[10px] text-amber-300"
        title={i18n.t('remote.tlsSkippedBadge')}
      >
        TLS!
      </span>
    {/if}

    <div class="ml-auto flex items-center gap-0.5">
      <button
        type="button"
        class="btn-ghost px-1.5 py-0.5 text-[10px]"
        title={i18n.t('remote.sendCad')}
        onclick={() => {
          client?.sendAction(ACTION_CTRL_ALT_DEL);
          focusInputSurface();
        }}
      >
        CAD
      </button>

      <select
        class="rounded border border-transparent bg-transparent px-1 py-0 text-[10px] text-[var(--color-fg)] hover:border-[var(--color-border-soft)] focus:outline-none"
        aria-label={i18n.t('remote.scaleMode')}
        bind:value={scaleMode}
      >
        <option value="dynamic">{i18n.t('remote.scaleDynamic')}</option>
        <option value="fit">{i18n.t('remote.scaleFit')}</option>
        <option value="actual">{i18n.t('remote.scaleActual')}</option>
      </select>

      <button
        type="button"
        class="btn-ghost p-1 {grabKeyboard ? '!text-[var(--color-accent)] bg-[var(--color-accent)]/15' : ''}"
        title={grabKeyboard ? i18n.t('remote.keyboardGrabActive') : i18n.t('remote.keyboardGrab')}
        aria-label={i18n.t('remote.keyboardGrab')}
        aria-pressed={grabKeyboard}
        onclick={() => {
          grabKeyboard = !grabKeyboard;
          focusInputSurface();
        }}
      >
        <Keyboard size={12} />
      </button>

      <button
        type="button"
        class="btn-ghost p-1"
        title={i18n.t('remote.sendClipboard')}
        aria-label={i18n.t('remote.sendClipboard')}
        onclick={() => void syncClipboardToRemote()}
      >
        <Clipboard size={12} />
      </button>

      {#if isDesktop && isRdp}
        <button
          type="button"
          class="btn-ghost p-1"
          title={audioMuted ? i18n.t('remote.unmuteAudio') : i18n.t('remote.muteAudio')}
          aria-label={audioMuted ? i18n.t('remote.unmuteAudio') : i18n.t('remote.muteAudio')}
          onclick={toggleAudioMute}
        >
          {#if audioMuted}<VolumeX size={12} />{:else}<Volume2 size={12} />{/if}
        </button>

        <button
          type="button"
          class="btn-ghost p-1 {drivesPopoverOpen ? '!text-[var(--color-accent)]' : ''}"
          title={i18n.t('remote.localDrives')}
          aria-label={i18n.t('remote.localDrives')}
          onclick={() => void toggleDrivesPopover()}
        >
          <HardDrive size={12} />
        </button>
      {/if}

      {#if isDesktop && onOpenExternal}
        <button
          type="button"
          class="btn-ghost p-1"
          title={i18n.t('remote.openExternal')}
          aria-label={i18n.t('remote.openExternal')}
          onclick={onOpenExternal}
        >
          <MonitorUp size={12} />
        </button>
      {/if}

      {#if onReconnect}
        <button
          type="button"
          class="btn-ghost p-1"
          title={i18n.t('terminal.reconnect')}
          aria-label={i18n.t('terminal.reconnect')}
          disabled={reconnecting}
          onclick={() => void triggerReconnect()}
        >
          <RefreshCw size={12} class={reconnecting ? 'animate-spin' : ''} />
        </button>
      {/if}

      {#if !inMultiPane}
        <button
          type="button"
          class="btn-ghost p-1 hover:!text-[var(--color-danger)]"
          title={i18n.t('pane.closePane')}
          aria-label={i18n.t('pane.closePane')}
          onclick={onClose}
        >
          <X size={12} />
        </button>
      {/if}
    </div>
  </div>

  <!-- Local drive mapping popover (Desktop + RDP only) -->
  {#if drivesPopoverOpen && isDesktop && isRdp}
    <div
      class="absolute right-2 top-7 z-30 w-80 rounded-lg border border-[var(--color-border-soft)] bg-[var(--color-panel)] p-3 text-xs shadow-xl"
      role="dialog"
      tabindex="-1"
      aria-label={i18n.t('remote.localDrives')}
      onpointerdown={(e) => e.stopPropagation()}
      onmousedown={(e) => e.stopPropagation()}
    >
      <div class="mb-2 flex items-center justify-between">
        <span class="font-medium text-[var(--color-fg)]">{i18n.t('remote.localDrives')}</span>
        <button type="button" class="btn-ghost p-0.5" onclick={() => (drivesPopoverOpen = false)}>
          <X size={12} />
        </button>
      </div>
      {#if drivesLoading}
        <p class="py-2 text-[var(--color-fg-muted)]">{i18n.t('terminal.connecting')}</p>
      {:else if drivesList.length === 0}
        <p class="py-2 text-[var(--color-fg-muted)]">{i18n.t('remote.noDrives')}</p>
      {:else}
        <div class="mb-2 max-h-40 space-y-1.5 overflow-y-auto">
          {#each drivesList as drive, idx (drive.name)}
            <div class="flex items-center gap-1.5 rounded bg-[var(--color-bg)] px-2 py-1">
              <FolderOpen size={12} class="shrink-0 text-[var(--color-fg-muted)]" />
              <div class="min-w-0 flex-1">
                <div class="truncate font-medium text-[var(--color-fg)]">{drive.name}</div>
                <div class="truncate text-[10px] text-[var(--color-fg-muted)]" title={drive.path}>{drive.path}</div>
              </div>
              <label class="flex items-center gap-1 text-[10px] text-[var(--color-fg-muted)]">
                <input
                  type="checkbox"
                  checked={drive.read_only}
                  onchange={(e) => {
                    const checked = (e.currentTarget as HTMLInputElement).checked;
                    const next = drivesList.map((d, i) => (i === idx ? { ...d, read_only: checked } : d));
                    void saveDrives(next);
                  }}
                />
                RO
              </label>
              <button
                type="button"
                class="btn-ghost p-0.5 hover:!text-[var(--color-danger)]"
                onclick={() => void saveDrives(drivesList.filter((_, i) => i !== idx))}
              >
                <Trash2 size={12} />
              </button>
            </div>
          {/each}
        </div>
      {/if}
      <div class="flex items-center justify-between gap-2 pt-1">
        <button type="button" class="btn-secondary flex items-center gap-1 px-2 py-1 text-[11px]" onclick={() => void addLocalDrive()}>
          <Plus size={12} />
          {i18n.t('remote.addDrive')}
        </button>
        {#if drivesDirtyNotice}
          <span class="text-[10px] text-amber-400">{i18n.t('remote.drivesApplyReconnect')}</span>
        {/if}
      </div>
    </div>
  {/if}

  <!-- Remote framebuffer surface -->
  <div
    bind:this={containerEl}
    role="application"
    aria-label={session.title}
    class="relative flex flex-1 min-h-0 min-w-0 items-center justify-center bg-[#0b0e14] {scaleMode === 'actual' ? 'overflow-auto' : 'overflow-hidden'}"
  >
    <canvas
      bind:this={canvasEl}
      width={fbWidth}
      height={fbHeight}
      tabindex="-1"
      style="cursor: {cursorCss};"
      onpointerdown={handlePointerDown}
      onpointermove={handlePointerMove}
      onpointerup={handlePointerUp}
      onwheel={handleWheel}
      oncontextmenu={(e) => e.preventDefault()}
      class="block outline-none {scaleMode === 'fit'
        ? 'max-h-full max-w-full object-contain'
        : scaleMode === 'dynamic'
          ? 'h-full w-full object-contain'
          : ''}"
    ></canvas>

    <!-- Focus/IME target using in-flow stacking without negative z-index (WebView2 safe). -->
    <textarea
      bind:this={imeInputEl}
      class="remote-ime-target"
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
      tabindex="0"
      aria-label={session.title}
      onkeydown={handleKeyDown}
      onkeyup={handleKeyUp}
      oncompositionstart={handleCompositionStart}
      oncompositionend={handleCompositionEnd}
      oninput={handleImeInput}
    ></textarea>

    <!-- Non-intrusive inline state overlays -->
    {#if session.connection?.status === 'connecting' || ((stage === 'connecting' || stage === 'tcp_connect' || stage === 'tls_handshake' || stage === 'auth' || stage === 'authenticating') && !session.connection)}
      <div class="pointer-events-none absolute inset-0 flex items-center justify-center bg-black/45">
        <div class="rounded-lg border border-[var(--color-border-soft)] bg-[var(--color-panel)]/95 px-4 py-2.5 text-xs text-[var(--color-fg)] shadow-lg">
          {i18n.t('terminal.connecting')} {remoteMeta ? `${remoteMeta.host}:${remoteMeta.port}` : ''}
        </div>
      </div>
    {:else if session.connection?.status === 'failed' || stage === 'disconnected' || stage === 'error'}
      {@const errText = session.connection?.error ?? statusMessage}
      {@const vaultLocked = errText.startsWith('VAULT_LOCKED:')}
      <div
        role="presentation"
        class="absolute inset-0 z-10 flex items-center justify-center bg-black/65 p-4"
        onpointerdown={(e) => e.stopPropagation()}
        onmousedown={(e) => e.stopPropagation()}
      >
        <div class="w-full max-w-md rounded-lg border border-[var(--color-border-soft)] bg-[var(--color-panel)] p-4 text-xs shadow-xl space-y-3 select-text">
          <div class="flex items-center gap-2 font-medium text-[var(--color-fg)]">
            <ShieldAlert size={16} class="shrink-0 text-amber-400" />
            <span>{i18n.t(vaultLocked ? 'remote.vaultLockedTitle' : 'terminal.connectionFailed')}</span>
          </div>

          {#if errText}
            <p class="break-words text-[var(--color-fg-muted)]">{errText.replace(/^VAULT_LOCKED:\s*/, '')}</p>
          {/if}

          {#if certSha256}
            <div class="rounded bg-[var(--color-bg)] p-2 font-mono text-[10px] text-[var(--color-fg-muted)]">
              <div class="mb-0.5 font-sans text-[11px] font-medium text-[var(--color-fg)]">SHA-256</div>
              <div class="break-all">{certSha256}</div>
            </div>
          {/if}

          {#if onReconnect && !vaultLocked}
            <input
              type="password"
              class="input w-full text-xs"
              placeholder={i18n.t('remote.optionalPasswordPlaceholder')}
              bind:value={passwordPrompt}
              onkeydown={(e) => {
                if (e.key === 'Enter' && passwordPrompt) {
                  void triggerReconnect({ password: passwordPrompt });
                }
              }}
            />
          {/if}

          <div class="flex flex-wrap justify-end gap-2">
            {#if vaultLocked && onRequestVaultUnlock}
              <button type="button" class="btn-primary" onclick={onRequestVaultUnlock}>
                {i18n.t('vault.unlockPromptSubmit')}
              </button>
            {/if}
            {#if hasCertError && onReconnect}
              <button
                type="button"
                class="btn-secondary"
                onclick={() => void triggerReconnect({ overrideIgnoreCert: true })}
              >
                {i18n.t('remote.ignoreCertReconnect')}
              </button>
            {/if}
            {#if onReconnect}
              <button
                type="button"
                class="btn-primary"
                disabled={reconnecting}
                onclick={() => void triggerReconnect(passwordPrompt ? { password: passwordPrompt } : undefined)}
              >
                {i18n.t('terminal.reconnect')}
              </button>
            {/if}
            {#if isDesktop && onOpenExternal}
              <button type="button" class="btn-secondary" onclick={onOpenExternal}>
                {i18n.t('remote.openExternal')}
              </button>
            {/if}
            <button type="button" class="btn-secondary" onclick={onClose}>
              {i18n.t('pane.closePane')}
            </button>
          </div>
        </div>
      </div>
    {/if}
  </div>
</div>

<style>
  .remote-ime-target {
    position: absolute;
    left: 0;
    top: 0;
    width: 1px;
    height: 1px;
    opacity: 0;
    border: 0;
    padding: 0;
    margin: 0;
    resize: none;
    overflow: hidden;
    background: transparent;
    color: transparent;
    pointer-events: none;
  }
</style>
