<script lang="ts">
  import { transferTabBridge } from '../lib/transferTabBridge.svelte';
  import { getFileTransferService } from '../lib/fileTransferService';
  import { fileMessage } from '../lib/fileMessages';
  import type { SftpLease } from '../lib/sftpConnections';
  import { onMount, onDestroy, untrack } from 'svelte';
  import {
    Archive,
    Clipboard,
    X, Folder, FileText,
    Download, Trash2, FolderPlus, Pencil, PanelRightClose,
    ExternalLink, Loader2, Link2, FilePlus, Copy,
    SquareTerminal, Shield, Terminal, UserCog, Users, ChevronUp, ChevronDown,
  } from '@lucide/svelte';
  import type { RpcClient } from '../lib/rpc';
  import { b64decode, b64encode, tauriInvoke } from '../lib/rpc';
  import { getTauriInvoke } from '../lib/tauriBridge';
  import { isDesktopRuntime } from '../lib/webCapabilities';
  import { i18n } from '../lib/i18n.svelte';
  import { isEditableTarget } from '../lib/hotkeys';
  import { sftpClipboard } from '../lib/sftpClipboard.svelte';
  import { sftpSettings } from '../lib/sftpSettings.svelte';
  import { buildExternalOpenMenuItems, pasteClipboardItems } from '../lib/sftpActions';
  import { createMarqueeDragController, type MarqueeOverlayBox } from '../lib/sftpSelection';
  import {
    formatUnixMode,
    formatFileDate,
    formatOwner,
    formatTransferTimestamp,
    isArchiveFilename,
    isLikelyTextEditable,
    isScriptFilename,
    sortFileEntries,
    filterFileEntries,
    parseChmodInput,
    validateEntryName,
    normalizeLocalInputPath,
    type FileSortKey,
    type FileSortState,
  } from '../lib/sftpFormatting';
  import { PathHistory, isPathPinned, loadPinnedPaths, togglePinnedPath } from '../lib/sftpNavigation';
  import SftpPaneToolbar from './SftpPaneToolbar.svelte';
  import SftpContextMenu, { type SftpMenuItem } from './SftpContextMenu.svelte';
  import { appConfirm, appPrompt } from '../lib/confirm.svelte';
  import type { LocalEntry, SftpEntry, SshProfileSpec, StoredProfile } from '../lib/types';
  import SftpLocalPane from './SftpLocalPane.svelte';
  import SftpTransferQueue from './SftpTransferQueue.svelte';
  import { profileEndpointLabel } from '../lib/profileMeta';
  import Splitter from './Splitter.svelte';
  let localWidth = $state(240);
  import { sftpSessionRegistry, type RegisteredSftpSession } from '../lib/sftpSessionRegistry.svelte';
  import type { LocalUploadTransferRequest, RemoteCrossTransferRequest } from '../lib/sftpTransferTypes';
  import {
    DRIVES_ROOT,
    SFTP_DRAG_LOCAL,
    SFTP_DRAG_REMOTE,
    joinLocalPath,
    normalizeLocalDragItems,
    normalizeRemoteDragItems,
    parentLocalPath,
    parseLocalDrag,
    parseRemoteDrag,
    readSftpDragData,
    setSftpDragData,
    type LocalDragPayload,
    type RemoteDragPayload,
  } from '../lib/sftpLocal';
  import { resolveDropFilePaths } from '../lib/terminalFileDrag';
  import { formatByteProgress, formatBytes } from '../lib/formatBytes';

  interface SftpSource {
    profileId?: string;
    name: string;
    ssh: SshProfileSpec;
    sudo?: boolean;
  }

  interface Props {
    rpc: RpcClient;
    profile?: StoredProfile;
    source?: SftpSource;
    mode?: 'modal' | 'dock';
    embedded?: boolean;
    registryId?: string;
    /** Reserved for future terminal session reuse; currently always opens a dedicated SFTP connection. */
    terminalSessionId?: string | null;
    dockWidthPx?: number;
    transferPanelHeightPx?: number;
    onTransferPanelHeightChange?: (heightPx: number) => void;
    onActiveTransferCountChange?: (count: number) => void;
    onOpenTransferCenter?: () => void;
    onOpenInNewTab?: (path: string) => void;
    onOpenInTerminal?: (req: {
      kind: 'remote';
      profileId?: string;
      source?: { name: string; ssh: SshProfileSpec };
      cwd: string;
      sudo?: boolean;
    }) => void;
    onClose: () => void;
    onCollapse?: () => void;
    onPopOut?: (sudo: boolean) => void;
    showLocalPane?: boolean;
    onRemoteCrossTransfer?: (request: RemoteCrossTransferRequest) => void;
    onLocalUploadTransfer?: (request: LocalUploadTransferRequest) => void;
    refreshToken?: number;
    oppositeLocalPath?: string | null;
    initialPath?: string;
    onPathChange?: (path: string) => void;
    onError: (msg: string) => void;
  }
  let {
    rpc,
    profile,
    source,
    mode = 'modal',
    embedded = false,
    registryId: registryIdProp,
    terminalSessionId = null,
    dockWidthPx = 400,
    transferPanelHeightPx = 200,
    onTransferPanelHeightChange,
    onActiveTransferCountChange,
    onOpenTransferCenter,
    onOpenInNewTab,
    onOpenInTerminal,
    onClose,
    onCollapse,
    onPopOut,
    showLocalPane = true,
    onRemoteCrossTransfer,
    onLocalUploadTransfer,
    refreshToken = 0,
    oppositeLocalPath = null,
    initialPath = '.',
    onPathChange,
    onError,
  }: Props = $props();
  const target = $derived.by((): SftpSource | null => {
    if (source) return source;
    if (profile?.kind === 'ssh') return { name: profile.name, ssh: profile.ssh };
    return null;
  });
  const registryId = $derived(registryIdProp ?? `sftp-${target?.name ?? 'session'}-${mode}`);

  function initialSudoMode(): boolean {
    return Boolean(source?.sudo);
  }

  let sessionId = $state<string | null>(null);
  let sudoMode = $state(initialSudoMode());
  let cwd = $state(untrack(() => initialPath) || '.');
  let entries = $state<SftpEntry[]>([]);
  let loading = $state(false);
  let listError = $state<string | null>(null);
  let listSeq = 0;
  let defaultDownloadDir = $state<string | null>(null);
  let lastDownloadPath = $state<string | null>(null);
  let browseBusy = $state(false);
  let preparingTransfers = $state(false);
  let transferSeq = 0;
  let appliedRefreshToken: number | null = null;
  const uploadFiles = new Map<string, File>();
  const TEXT_EDIT_MAX_BYTES = 512 * 1024;

  let localCwd = $state('');
  let localEntries = $state<LocalEntry[]>([]);
  let localLoading = $state(false);
  let localListError = $state<string | null>(null);
  let localListSeq = 0;

  let editOpen = $state(false);
  let editName = $state('');
  let editRemotePath = $state('');
  let editContent = $state('');
  let editSaving = $state(false);

  let remoteMenuOpen = $state(false);
  let remoteMenuX = $state(0);
  let remoteMenuY = $state(0);
  let remoteMenuEntry = $state<SftpEntry | null>(null);
  let remotePaneEl = $state<HTMLDivElement | null>(null);
  let remoteScrollEl = $state<HTMLDivElement | null>(null);
  let remoteMarqueeBox = $state<MarqueeOverlayBox | null>(null);
  let toolbarRef = $state<{ startPathEdit: () => Promise<void>; focusFilter: () => Promise<void> } | null>(null);
  let lastRemoteActionPosition = $state<{ x: number; y: number } | null>(null);
  let selectedRemoteNames = $state<Set<string>>(new Set());
  let focusedRemoteName = $state<string | null>(null);
  let lastSelectedRemoteName = $state<string | null>(null);
  let renamingName = $state<string | null>(null);
  let renameDraft = $state('');
  let downloadBannerDismissed = $state(false);
  let filterOpen = $state(false);
  let filterQuery = $state('');
  let sortState = $state<FileSortState>({ key: 'name', dir: 'asc' });
  let pinRevision = $state(0);
  let historyRev = $state(0);
  const pathHistory = new PathHistory();

  const endpointPinKey = $derived(
    profile?.id
      ?? source?.profileId
      ?? (target ? `${target.ssh.user}@${target.ssh.host}:${target.ssh.port}` : ''),
  );
  const visibleEntries = $derived(sortFileEntries(filterFileEntries(entries, filterQuery), sortState));
  const selectedVisibleCount = $derived(
    visibleEntries.reduce((count, entry) => count + (selectedRemoteNames.has(entry.name) ? 1 : 0), 0),
  );
  const pinnedPaths = $derived.by(() => {
    void pinRevision;
    return loadPinnedPaths(endpointPinKey);
  });
  const isCurrentPinned = $derived.by(() => {
    void pinRevision;
    return isPathPinned(endpointPinKey, cwd);
  });
  const canBack = $derived.by(() => {
    void historyRev;
    return pathHistory.canBack();
  });
  const canForward = $derived.by(() => {
    void historyRev;
    return pathHistory.canForward();
  });
  const recentPaths = $derived.by(() => {
    void historyRev;
    return pathHistory.recent();
  });
  const canOpenTerminal = $derived(Boolean(onOpenInTerminal && target));

  let sharedTasks = $state<import('../lib/transferQueue').TransferTask[]>([]);
  const activeTransferCount = $derived(sharedTasks.filter(t => ['queued', 'running', 'pausing', 'paused', 'canceling'].includes(t.status)).length);
  function formatSharedTaskSummary(task: import('../lib/transferQueue').TransferTask): string {
    if (task.status === 'pausing') return i18n.t('transfer.pausing');
    if (task.status === 'paused') return `${i18n.t('sftp.paused')} · ${formatByteProgress(task.transferred, task.size)}`;
    if (task.status === 'running' && task.speedBps && task.speedBps > 0) {
      return `${formatByteProgress(task.transferred, task.size)} · ${formatSize(task.speedBps)}/s`;
    }
    return task.message ?? formatByteProgress(task.transferred, task.size);
  }
  const transferQueueItems = $derived(sharedTasks.map(task => ({
    id: task.id,
    name: task.name,
    status: (task.status === 'canceling' || task.status === 'pausing') ? 'running' as const : task.status === 'interrupted' ? 'error' as const : task.status,
    percent: task.size ? Math.min(100, Math.round(task.transferred / task.size * 100)) : task.status === 'done' ? 100 : 0,
    summary: formatSharedTaskSummary(task),
    timeLabel: formatTransferTimestamp(
      ['queued', 'running', 'pausing', 'paused', 'canceling'].includes(task.status)
        ? (task.startedAt ?? task.createdAt)
        : (task.finishedAt ?? task.startedAt ?? task.createdAt),
    ) || undefined,
    sourcePath: task.source.path,
    destPath: task.destination.path,
    localRevealPath: task.destination.kind === 'local' ? task.destination.path : task.source.kind === 'local' ? task.source.path : undefined,
  })));
  const showLocalPaneEffective = $derived(mode === 'modal' && showLocalPane && Boolean(localCwd));

  let reportedTransferCount = -1;

  $effect(() => {
    const count = activeTransferCount;
    if (count === reportedTransferCount) return;
    reportedTransferCount = count;
    const report = untrack(() => onActiveTransferCountChange);
    report?.(count);
  });

  let selectedTransferIds = $state<Set<string>>(new Set());
  let registrySnapshot = '';
  let connectSeq = 0;
  let destroyed = false;
  let browserLease: SftpLease | null = null;
  const fileService = getFileTransferService(untrack(() => rpc));
  $effect(() => { transferTabBridge.configure(rpc); });
  $effect(() => { onPathChange?.(cwd); });
  /** Last connect key we attempted; blocks auto-reconnect loops on failure. */
  let appliedConnectKey = '';
  let connectInFlight = false;
  let rootSwitchBusy = false;

  function isStaleSftpError(message: string): boolean {
    const m = message.toLowerCase();
    return (
      m.includes('session closed')
      || m.includes('sessionnotfound')
      || m.includes('channel closed')
      || m.includes('connection reset')
      || m.includes('broken pipe')
      || m.includes('not connected')
      || m.includes('timed out')
      || m.includes('timeout')
    );
  }

  async function invalidateSftpSession(keepConnectKey = false) {
    listSeq += 1;
    const prev = sessionId;
    sessionId = null;
    registrySnapshot = '';
    if (!keepConnectKey) appliedConnectKey = '';
    void prev;
    browserLease?.release();
    browserLease = null;
    sftpSessionRegistry.unregister(registryId);
  }

  function markConnectSuccess(key: string) {
    appliedConnectKey = key;
  }

  type TransferKind = 'upload' | 'download';
  type TransferStatus = 'queued' | 'running' | 'paused' | 'done' | 'error' | 'canceled';
  interface TransferTask {
    id: string;
    kind: TransferKind;
    name: string;
    path: string;
    size: number;
    transferred: number;
    status: TransferStatus;
    localPath?: string;
    localFilePath?: string;
    localBaseDir?: string;
    relativePath?: string[];
    message?: string;
    attempts?: number;
    startedAt?: number;
    lastProgressAt?: number;
    finishedAt?: number;
  }

  async function initLocalPane() {
    // Dock browsers manage only their remote host; do not probe local directories.
    if (mode !== 'modal' || !showLocalPane) return;
    if (typeof getTauriInvoke === 'function' && !getTauriInvoke()) return;
    if (defaultDownloadDir) {
      localCwd = defaultDownloadDir;
    } else {
      const home = await tauriInvoke<string>('local_home_dir');
      if (home) localCwd = home;
    }
    if (localCwd) await refreshLocal();
  }

  async function refreshLocal() {
    if (!localCwd) return;
    const seq = ++localListSeq;
    localLoading = true;
    localListError = null;
    try {
      const list = await tauriInvoke<LocalEntry[]>('local_list_dir', { path: localCwd });
      if (!list) throw new Error('local file browser is not available');
      if (seq !== localListSeq) return;
      localEntries = list;
    } catch (e) {
      if (seq !== localListSeq) return;
      localListError = (e as Error).message;
      localEntries = [];
    } finally {
      if (seq === localListSeq) localLoading = false;
    }
  }

  async function navigateLocal(path: string) {
    const normalized = normalizeLocalInputPath(path);
    if (!normalized) return;
    localCwd = normalized;
    await refreshLocal();
  }

  async function localGoUp() {
    localCwd = parentLocalPath(localCwd);
    await refreshLocal();
  }

  function preventDragDefaults(e: DragEvent) {
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
  }

  async function handleRemotePaneDrop(e: DragEvent) {
    e.preventDefault();
    const localRaw = readSftpDragData(e.dataTransfer, SFTP_DRAG_LOCAL);
    if (localRaw) {
      const payload = parseLocalDrag(localRaw);
      const items = normalizeLocalDragItems(payload);
      if (items.length > 0 && onLocalUploadTransfer && sessionId) {
        for (const item of items) {
          onLocalUploadTransfer({
            sourcePath: item.path,
            sourceKind: item.kind === 'dir' ? 'Dir' : 'File',
            sourceSize: item.size,
            destSessionId: sessionId,
            destLabel: target?.name ?? i18n.t('sftp.sshSession'),
            destDir: cwd,
            destPath: joinPath(cwd, item.name),
            name: item.name,
          });
        }
      } else {
        for (const item of items) {
          await enqueueUploadFromLocal(item);
        }
      }
      return;
    }
    const remoteRaw = readSftpDragData(e.dataTransfer, SFTP_DRAG_REMOTE);
    if (remoteRaw && sessionId) {
      const payload = parseRemoteDrag(remoteRaw);
      if (payload?.sourceSessionId) {
        await receiveRemoteDrop(payload);
        return;
      }
    }
    const files = Array.from(e.dataTransfer?.files ?? []);
    if (files.length > 0) {
      for (const f of files) {
        const id = nextTransferId();
        uploadFiles.set(id, f);
        enqueueTransfer({
          id,
          kind: 'upload',
          name: f.name,
          path: joinPath(cwd, f.name),
          size: f.size,
          transferred: 0,
          status: 'queued',
        });
      }
    }
  }

  async function handleLocalPaneDrop(e: DragEvent) {
    e.preventDefault();
    const remoteRaw = readSftpDragData(e.dataTransfer, SFTP_DRAG_REMOTE);
    if (remoteRaw) {
      const payload = parseRemoteDrag(remoteRaw);
      if (!payload?.sourceSessionId) return;
      try {
        for (const item of normalizeRemoteDragItems(payload)) {
          fileService.queue.enqueue({
            name: item.name,
            source: { kind: 'remote', sessionId: payload.sourceSessionId, profileId: payload.sourceProfileId, path: item.path },
            destination: { kind: 'local', path: joinLocalPath(localCwd, item.name) },
            entryKind: item.kind,
            size: item.size,
          });
        }
      } catch (err) { onError(String(err)); }
      return;
    }
    await handleLocalOsFileDrop(e);
  }

  async function handleLocalOsFileDrop(e: DragEvent) {
    if (!localCwd) return;
    const dt = e.dataTransfer;
    if (!dt || dt.files.length === 0) return;
    const invoke = getTauriInvoke();
    if (!invoke) {
      onError(i18n.t('sftp.localCopyNeedsNative'));
      return;
    }
    try {
      const paths = await resolveDropFilePaths(dt);
      for (const src of paths) {
        const name = src.split(/[/\\]/).pop() || 'file';
        const dest = joinLocalPath(localCwd, name);
        await invoke<void>('local_copy_file', { from: src, to: dest });
      }
      await refreshLocal();
    } catch (err) {
      onError(i18n.t('sftp.localCopyFailed', { message: (err as Error).message }));
    }
  }

  async function enqueueUploadFromLocal(payload: LocalDragPayload) {
    if (!sessionId) return;
    if (payload.kind === 'dir') {
      fileService.queue.enqueue({ name: payload.name, source: { kind: 'local', path: payload.path }, destination: { kind: 'remote', sessionId, path: joinPath(cwd, payload.name), profileId: profile?.id ?? source?.profileId }, entryKind: 'Dir', size: 0 });
      return;
    }
    const id = nextTransferId();
    enqueueTransfer({
      id,
      kind: 'upload',
      name: payload.name,
      path: joinPath(cwd, payload.name),
      size: payload.size,
      transferred: 0,
      status: 'queued',
      localFilePath: payload.path,
    });
  }

  function onRemoteDragStart(e: DragEvent, entry: SftpEntry) {
    if (!selectedRemoteNames.has(entry.name)) selectRemoteEntry(entry);
    const path = joinPath(cwd, entry.name);
    const selected = selectedRemoteEntries().filter((item) => item.kind === 'File' || item.kind === 'Dir');
    const multiItems = selected.length > 1 && selected.some((item) => item.name === entry.name)
      ? selected.map((item) => ({
          path: joinPath(cwd, item.name),
          name: item.name,
          kind: (item.kind === 'Dir' ? 'Dir' : 'File') as 'File' | 'Dir',
          size: item.size,
        }))
      : undefined;
    const payload: RemoteDragPayload = {
      path,
      name: entry.name,
      kind: entry.kind === 'Dir' ? 'Dir' : 'File',
      size: entry.size,
      sourceSessionId: sessionId ?? undefined,
      sourceProfileId: profile?.id ?? source?.profileId,
      sourceRegistryId: registryId,
      sourceLabel: target?.name ?? i18n.t('sftp.sshSession'),
      sourceProfile: target?.ssh,
      items: multiItems,
    };
    setSftpDragData(e.dataTransfer, SFTP_DRAG_REMOTE, JSON.stringify(payload));
  }

  async function openTextEditor(e: SftpEntry) {
    if (!sessionId || e.kind !== 'File') return;
    if (e.size > TEXT_EDIT_MAX_BYTES) {
      onError(i18n.t('sftp.editTooLarge', { max: formatSize(TEXT_EDIT_MAX_BYTES) }));
      return;
    }
    try {
      const path = joinPath(cwd, e.name);
      const r = await rpc.call<{ data: string }>('sftp.read', { id: sessionId, path });
      editRemotePath = path;
      editName = e.name;
      editContent = new TextDecoder().decode(b64decode(r.data));
      editOpen = true;
    } catch (err) {
      onError(`read: ${(err as Error).message}`);
    }
  }

  async function saveTextEditor() {
    if (!sessionId || !editRemotePath) return;
    editSaving = true;
    try {
      await rpc.call('sftp.write', {
        id: sessionId,
        path: editRemotePath,
        data: b64encode(new TextEncoder().encode(editContent)),
      });
      editOpen = false;
      await refresh();
    } catch (err) {
      onError(`save: ${(err as Error).message}`);
    } finally {
      editSaving = false;
    }
  }

  async function loadSftpSettings() {
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'sftp' });
      if (r.value && typeof r.value === 'object') {
        const v = r.value as Record<string, unknown>;
        if (typeof v.defaultDownloadDir === 'string' && v.defaultDownloadDir.trim()) {
          defaultDownloadDir = v.defaultDownloadDir.trim();
          lastDownloadPath = defaultDownloadDir;
        }
      }
    } catch {
      /* optional settings */
    }
  }

  function sftpConnectKey(): string {
    if (!target) return '';
    const h = target.ssh;
    return `${profile?.id ?? source?.profileId ?? ''}|${h.host}|${h.port}|${h.user}|${sudoMode ? 1 : 0}`;
  }

  async function openSftpBackend(): Promise<string> {
    if (!target) throw new Error('SFTP target is not set');
    // Always use a dedicated SFTP SSH connection. Reusing the interactive shell
    // session (openForSession) can reset the link on some servers (Windows 10054).
    const lease = fileService.connections.acquire(`${registryId}:${connectSeq}`, { ...((profile?.id ?? source?.profileId) ? { profile_id: profile?.id ?? source?.profileId } : { profile: target.ssh }), sudo: sudoMode });
    browserLease = lease;
    return lease.ready;
  }

  async function connect(preferredPath?: string): Promise<boolean> {
    if (!target) return false;
    const generation = connectSeq;
    // Pin connectKey before any await so Svelte $effect triggered by sudoMode does not race and cancel us.
    appliedConnectKey = sftpConnectKey();
    await invalidateSftpSession(true);
    if (destroyed || generation !== connectSeq) return false;
    loading = true;
    listError = null;
    try {
      const id = await openSftpBackend();
      if (destroyed || generation !== connectSeq) return false;
      sessionId = id;
      const candidate = preferredPath ?? (cwd && cwd !== '.' ? cwd : initialPath || '.');
      let nextCwd = '.';
      let list: SftpEntry[] | null = null;
      try {
        const real = await rpc.call<{ path: string }>('sftp.realpath', { id, path: candidate });
        if (destroyed || generation !== connectSeq) return false;
        nextCwd = real.path || '.';
        list = await rpc.call<SftpEntry[]>('sftp.list', { id, path: nextCwd });
      } catch (firstErr) {
        const fallback = '.';
        if (candidate === fallback) throw firstErr;
        const real = await rpc.call<{ path: string }>('sftp.realpath', { id, path: fallback });
        if (destroyed || generation !== connectSeq) return false;
        nextCwd = real.path || '.';
        list = await rpc.call<SftpEntry[]>('sftp.list', { id, path: nextCwd });
      }
      if (destroyed || generation !== connectSeq) return false;
      cwd = nextCwd;
      entries = sortEntries(list);
      pathHistory.push(nextCwd);
      historyRev += 1;
      markConnectSuccess(sftpConnectKey());
      return true;
    } catch (e) {
      if (destroyed || generation !== connectSeq) return false;
      await invalidateSftpSession(false);
      entries = [];
      listError = (e as Error).message;
      onError(`sftp: ${(e as Error).message}`);
      return false;
    } finally {
      if (generation === connectSeq) loading = false;
    }
  }

  async function forceReconnect(preferredPath?: string): Promise<boolean> {
    appliedConnectKey = sftpConnectKey();
    connectSeq += 1;
    const seq = connectSeq;
    connectInFlight = true;
    try {
      if (seq === connectSeq) return await connect(preferredPath);
      return false;
    } finally {
      if (seq === connectSeq) connectInFlight = false;
    }
  }

  async function reconnect(nextSudo = sudoMode, preferredPath?: string) {
    if (rootSwitchBusy) return;
    sudoMode = nextSudo;
    await forceReconnect(preferredPath);
  }

  async function openAsRoot(targetPath?: string) {
    if (rootSwitchBusy) return;
    rootSwitchBusy = true;
    const prevSudo = sudoMode;
    const desired = targetPath ?? (cwd && cwd !== '.' ? cwd : initialPath || '.');
    try {
      sudoMode = true;
      const attemptSeq = connectSeq + 1;
      const ok = await forceReconnect(desired);
      if (!ok && !destroyed && connectSeq === attemptSeq) {
        sudoMode = prevSudo;
        if (prevSudo !== true) {
          await forceReconnect(cwd);
        }
      }
    } finally {
      rootSwitchBusy = false;
    }
  }

  function retryRemoteList() {
    void forceReconnect();
  }

  async function refresh() {
    if (!sessionId) {
      void forceReconnect();
      return;
    }
    const startSession = sessionId;
    const seq = ++listSeq;
    loading = true;
    listError = null;
    try {
      const list = await rpc.call<SftpEntry[]>('sftp.list', { id: startSession, path: cwd });
      if (destroyed || seq !== listSeq || sessionId !== startSession) return;
      entries = sortEntries(list);
      pruneRemoteSelection();
    } catch (e) {
      if (destroyed || seq !== listSeq || sessionId !== startSession) return;
      const msg = (e as Error).message;
      listError = msg;
      entries = [];
      if (isStaleSftpError(msg)) {
        await invalidateSftpSession();
        void forceReconnect();
      }
    } finally {
      if (!destroyed && seq === listSeq && sessionId === startSession) loading = false;
    }
  }

  function sortEntries(list: SftpEntry[]): SftpEntry[] {
    return list.toSorted((a, b) => {
      if (a.kind !== b.kind) return a.kind === 'Dir' ? -1 : 1;
      return a.name.localeCompare(b.name);
    });
  }

  function joinPath(base: string, name: string): string {
    if (base === '/' || base === '') return '/' + name;
    return base.replace(/\/+$/, '') + '/' + name;
  }

  function parentPath(p: string): string {
    if (p === '/' || p === '') return '/';
    const trimmed = p.replace(/\/+$/, '');
    const i = trimmed.lastIndexOf('/');
    if (i <= 0) return '/';
    return trimmed.slice(0, i);
  }

  function normalizeRemotePath(path: string): string {
    if (path === '') return '.';
    if (path === '/') return '/';
    const absolute = path.startsWith('/');
    const segments = path.split('/').filter((segment) => segment.length > 0 && segment !== '.');
    const normalized = segments.join('/');
    if (absolute) return '/' + normalized;
    return normalized || '.';
  }

  function joinPathSegments(base: string, segments: string[]): string {
    return segments.reduce((path, segment) => joinPath(path, segment), base);
  }

  function safeRelativeSegments(path: string): string[] {
    return path
      .replace(/\\/g, '/')
      .split('/')
      .map((segment) => segment.trim())
      .filter((segment) => segment.length > 0 && segment !== '.' && segment !== '..');
  }

  async function pickSavePath(defaultName: string): Promise<string | null | undefined> {
    const pick = tauriInvoke<string | null>('pick_save_file', { defaultName });
    if (!pick) return undefined;
    return pick;
  }

  async function pickDirectoryPath(): Promise<string | null | undefined> {
    const pick = tauriInvoke<string | null>('pick_directory');
    if (!pick) return undefined;
    return pick;
  }

  async function navigateTo(rawTarget: string, opts?: { historyAction?: 'push' | 'back' | 'forward' | 'none' }) {
    if (loading || !sessionId) return;
    const trimmed = rawTarget.trim();
    if (!trimmed) return;
    const targetInput = trimmed === '~' ? '.' : trimmed.startsWith('~/') ? trimmed.slice(2) : trimmed;
    const startSession = sessionId;
    const seq = ++listSeq;
    loading = true;
    listError = null;
    try {
      const real = await rpc.call<{ path: string }>('sftp.realpath', { id: startSession, path: targetInput });
      if (destroyed || seq !== listSeq || sessionId !== startSession) return;
      const nextCwd = real.path || targetInput;
      const list = await rpc.call<SftpEntry[]>('sftp.list', { id: startSession, path: nextCwd });
      if (destroyed || seq !== listSeq || sessionId !== startSession) return;
      cwd = nextCwd;
      entries = sortEntries(list);
      clearRemoteSelection();
      const action = opts?.historyAction ?? 'push';
      if (action === 'back') pathHistory.back();
      else if (action === 'forward') pathHistory.forward();
      else if (action === 'push') pathHistory.push(nextCwd);
      if (action !== 'none') historyRev += 1;
    } catch (e) {
      if (destroyed || seq !== listSeq || sessionId !== startSession) return;
      const msg = (e as Error).message;
      listError = msg;
      if (isStaleSftpError(msg)) {
        await invalidateSftpSession();
        void forceReconnect();
      }
    } finally {
      if (!destroyed && seq === listSeq && sessionId === startSession) loading = false;
    }
  }

  async function handleRemoteFileActivation(e: SftpEntry, effectiveSize = e.size) {
    const action = sftpSettings.interaction.remoteDoubleClick;
    if (action === 'none') return;
    if (action === 'builtinEdit') {
      await openTextEditor({ ...e, kind: 'File', size: effectiveSize });
      return;
    }
    if (action === 'openDefault') {
      await openRemoteExternally(e, 'default');
      return;
    }
    if (action === 'openEditor') {
      await openRemoteExternally(e, 'editor');
      return;
    }
    await downloadEntries([{ ...e, kind: 'File', size: effectiveSize }], true);
  }

  async function enter(e: SftpEntry) {
    if (loading || !sessionId) return;
    if (e.kind === 'Dir') {
      await navigateTo(joinPath(cwd, e.name));
      return;
    }
    if (e.kind === 'Symlink') {
      const startSession = sessionId;
      const startCwd = cwd;
      const linkTarget = joinPath(cwd, e.name);
      try {
        const info = await rpc.call<SftpEntry>('sftp.stat', { id: startSession, path: linkTarget });
        if (destroyed || sessionId !== startSession || cwd !== startCwd) return;
        if (info.kind === 'Dir') {
          await navigateTo(linkTarget);
        } else if (info.kind === 'File') {
          await handleRemoteFileActivation(e, info.size);
        } else {
          onError(i18n.t('sftp.symlinkUnsupported'));
        }
      } catch (err) {
        if (!destroyed && sessionId === startSession && cwd === startCwd) {
          onError((err as Error).message);
        }
      }
      return;
    }
    if (e.kind === 'File') {
      await handleRemoteFileActivation(e);
    }
  }

  async function goUp() {
    if (loading) return;
    await navigateTo(parentPath(cwd));
  }

  function stepHistory(dir: 'back' | 'forward') {
    if (loading || !sessionId) return;
    const targetPath = dir === 'back' ? pathHistory.peekBack() : pathHistory.peekForward();
    if (!targetPath) return;
    void navigateTo(targetPath, { historyAction: dir });
  }

  async function removeEntries(items: SftpEntry[]) {
    if (!sessionId || items.length === 0) return;
    const label = items.length === 1 ? items[0]?.name ?? '' : i18n.t('sftp.deleteManyLabel', { count: items.length });
    if (!(await appConfirm(i18n.t('sftp.deleteConfirm', { name: label }), { danger: true, confirmLabel: i18n.t('common.delete'), position: focusedDialogPosition() }))) return;
    try {
      for (const entry of items) {
        const path = joinPath(cwd, entry.name);
        if (entry.kind === 'Dir') {
          await rpc.call('sftp.removeDir', { id: sessionId, path });
        } else {
          await rpc.call('sftp.removeFile', { id: sessionId, path });
        }
      }
      clearRemoteSelection();
      await refresh();
    } catch (err) {
      onError((err as Error).message);
    }
  }

  function nextTransferId(): string {
    transferSeq += 1;
    return `sftp-transfer-${Date.now()}-${transferSeq}`;
  }

  function enqueueTransfer(task: TransferTask) {
    if (!sessionId) return;
    const remote = { kind: 'remote' as const, sessionId, profileId: profile?.id ?? source?.profileId, path: task.path, label: target?.name };
    if (task.kind === 'upload') {
      const file = uploadFiles.get(task.id);
      const sourcePath = task.localFilePath ?? file?.name;
      if (!sourcePath) { onError('Local source is unavailable'); return; }
      fileService.queue.enqueue({ name: task.name, source: { kind: 'local', path: sourcePath, file }, destination: remote, entryKind: 'File', size: task.size });
      uploadFiles.delete(task.id);
    } else {
      const localPath = task.localPath ?? (task.localBaseDir && task.relativePath ? task.relativePath.reduce((base, name) => joinLocalPath(base, name), task.localBaseDir) : undefined);
      if (!localPath) { onError('Desktop destination is required'); return; }
      fileService.queue.enqueue({ name: task.name, source: remote, destination: { kind: 'local', path: localPath }, entryKind: 'File', size: task.size });
    }
  }

  $effect(() => {
    const sid = sessionId;
    const path = cwd;
    const label = target?.name ?? i18n.t('sftp.sshSession');
    const snap = `${sid ?? ''}:${path}:${label}:${profile?.id ?? source?.profileId ?? ''}:${target?.ssh.host ?? ''}:${target?.ssh.user ?? ''}:${target?.ssh.port ?? ''}`;
    if (sid && snap !== registrySnapshot) {
      registrySnapshot = snap;
      sftpSessionRegistry.register({
        registryId,
        label,
        sessionId: sid,
        profileId: profile?.id ?? source?.profileId,
        cwd: path,
        profile: target?.ssh,
      });
    }
  });

  $effect(() => {
    void target?.name;
    void target?.ssh.host;
    void target?.ssh.user;
    void target?.ssh.port;
    void sudoMode;
    if (!target) {
      appliedConnectKey = '';
      return;
    }
    const key = sftpConnectKey();
    if (!key || key === appliedConnectKey) return;
    const seq = ++connectSeq;
    connectInFlight = true;
    void (async () => {
      try {
        if (seq !== connectSeq) return;
        // connect() synchronously invalidates sessionId before its first await.
        // Do not make that output state a dependency of this owning effect.
        await untrack(() => connect());
      } finally {
        if (seq === connectSeq) connectInFlight = false;
      }
    })();
  });

  $effect(() => {
    const token = refreshToken;
    if (appliedRefreshToken === null) {
      appliedRefreshToken = token;
      return;
    }
    if (token === appliedRefreshToken) return;
    appliedRefreshToken = token;
    if (sessionId) void refresh();
  });

  function clearRemoteSelection() {
    selectedRemoteNames = new Set();
    focusedRemoteName = null;
    lastSelectedRemoteName = null;
  }

  function pruneRemoteSelection() {
    const names = new Set(entries.map((entry) => entry.name));
    selectedRemoteNames = new Set([...selectedRemoteNames].filter((name) => names.has(name)));
    if (focusedRemoteName && !names.has(focusedRemoteName)) focusedRemoteName = null;
    if (lastSelectedRemoteName && !names.has(lastSelectedRemoteName)) lastSelectedRemoteName = null;
  }

  function remoteEntryByName(name: string | null): SftpEntry | null {
    if (!name) return null;
    return visibleEntries.find((entry) => entry.name === name) ?? null;
  }

  function selectedRemoteEntries(): SftpEntry[] {
    return visibleEntries.filter((entry) => selectedRemoteNames.has(entry.name));
  }

  function rememberRemoteActionPosition(ev?: MouseEvent) {
    if (ev) lastRemoteActionPosition = { x: Math.round(ev.clientX), y: Math.round(ev.clientY) };
  }

  const remoteMarquee = createMarqueeDragController({
    getContainer: () => remoteScrollEl,
    rowSelector: 'tr[data-remote-row]',
    getRowName: (row) => row.dataset.remoteRow,
    getSelected: () => selectedRemoteNames,
    onSelection: (next, lastHit) => {
      selectedRemoteNames = next;
      focusedRemoteName = lastHit;
      lastSelectedRemoteName = lastHit;
    },
    onBoxChange: (box) => { remoteMarqueeBox = box; },
  });

  function selectRemoteEntry(entry: SftpEntry, ev?: MouseEvent) {
    if (remoteMarquee.consumeSuppressClick()) return;
    if (loading) return;
    remotePaneEl?.focus();
    rememberRemoteActionPosition(ev);
    focusedRemoteName = entry.name;
    const next = new Set(selectedRemoteNames);
    if (ev?.shiftKey && lastSelectedRemoteName) {
      const from = visibleEntries.findIndex((item) => item.name === lastSelectedRemoteName);
      const to = visibleEntries.findIndex((item) => item.name === entry.name);
      if (from >= 0 && to >= 0) {
        next.clear();
        const [start, end] = from <= to ? [from, to] : [to, from];
        for (const item of visibleEntries.slice(start, end + 1)) next.add(item.name);
      }
    } else if (ev?.ctrlKey || ev?.metaKey) {
      if (next.has(entry.name)) next.delete(entry.name);
      else next.add(entry.name);
      lastSelectedRemoteName = entry.name;
    } else {
      next.clear();
      next.add(entry.name);
      lastSelectedRemoteName = entry.name;
    }
    selectedRemoteNames = next;
  }

  function focusRelativeRemote(delta: number) {
    if (loading || visibleEntries.length === 0) return;
    const current = focusedRemoteName ? visibleEntries.findIndex((entry) => entry.name === focusedRemoteName) : -1;
    const nextIdx = Math.min(visibleEntries.length - 1, Math.max(0, current + delta));
    selectRemoteEntry(visibleEntries[nextIdx]!);
  }

  function selectAllRemote() {
    selectedRemoteNames = new Set(visibleEntries.map((entry) => entry.name));
    focusedRemoteName = visibleEntries[0]?.name ?? null;
    lastSelectedRemoteName = focusedRemoteName;
  }

  function focusedDialogPosition(): { x: number; y: number } | undefined {
    if (remoteMenuOpen) return { x: remoteMenuX, y: remoteMenuY };
    if (lastRemoteActionPosition) return lastRemoteActionPosition;
    const focused = remotePaneEl?.querySelector<HTMLElement>('tr[data-remote-row].focused');
    if (focused) {
      const rect = focused.getBoundingClientRect();
      return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };
    }
    const active = document.activeElement as HTMLElement | null;
    const rect = active?.getBoundingClientRect();
    if (!rect || rect.width === 0 || rect.height === 0) return undefined;
    return { x: Math.round(rect.left + Math.min(rect.width, 24)), y: Math.round(rect.bottom + 6) };
  }

  function toggleSort(key: FileSortKey) {
    if (sortState.key === key) {
      sortState = { key, dir: sortState.dir === 'asc' ? 'desc' : 'asc' };
    } else {
      sortState = { key, dir: 'asc' };
    }
  }

  function ariaSort(key: FileSortKey): 'ascending' | 'descending' | 'none' {
    if (sortState.key !== key) return 'none';
    return sortState.dir === 'asc' ? 'ascending' : 'descending';
  }

  function onRemotePaneKeydown(ev: KeyboardEvent) {
    if (renamingName || isEditableTarget(ev.target)) return;
    if (ev.key === 'F5') {
      ev.preventDefault();
      ev.stopPropagation();
      if (!loading) void refresh();
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && ev.key.toLowerCase() === 'l') {
      ev.preventDefault();
      ev.stopPropagation();
      void toolbarRef?.startPathEdit();
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && ev.key.toLowerCase() === 'f') {
      ev.preventDefault();
      ev.stopPropagation();
      void toolbarRef?.focusFilter();
      return;
    }
    if (ev.altKey && !ev.ctrlKey && ev.key === 'ArrowLeft') {
      ev.preventDefault();
      ev.stopPropagation();
      stepHistory('back');
      return;
    }
    if (ev.altKey && !ev.ctrlKey && ev.key === 'ArrowRight') {
      ev.preventDefault();
      ev.stopPropagation();
      stepHistory('forward');
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && !ev.shiftKey && ev.key.toLowerCase() === 't') {
      if (canOpenTerminal) {
        ev.preventDefault();
        ev.stopPropagation();
        openInTerminalFor(remoteEntryByName(focusedRemoteName));
      }
      return;
    }
    if (ev.shiftKey && !ev.ctrlKey && !ev.altKey && !ev.metaKey && ev.key.toLowerCase() === 'r') {
      ev.preventDefault();
      ev.stopPropagation();
      const focused = remoteEntryByName(focusedRemoteName);
      if (sudoMode) void reconnect(false, cwd);
      else void openAsRoot(focused?.kind === 'Dir' ? joinPath(cwd, focused.name) : cwd);
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && ev.altKey && ev.key.toLowerCase() === 'c') {
      ev.preventDefault();
      ev.stopPropagation();
      void copyLocation(remoteEntryByName(focusedRemoteName), 'full');
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && !ev.altKey && ev.key.toLowerCase() === 'c') {
      ev.preventDefault();
      ev.stopPropagation();
      void copyLocation(remoteEntryByName(focusedRemoteName), 'name');
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && ev.key === 'Enter') {
      const focused = remoteEntryByName(focusedRemoteName);
      if (focused?.kind === 'File') {
        ev.preventDefault();
        ev.stopPropagation();
        void openRemoteExternally(focused, 'editor');
      }
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && !ev.shiftKey && ev.key.toLowerCase() === 'c') {
      const selected = selectedRemoteEntries();
      const targets = selected.length > 0 ? selected : visibleEntries.filter((c) => c.name === focusedRemoteName);
      if (targets.length > 0) {
        ev.preventDefault();
        ev.stopPropagation();
        copyRemoteToClipboard(targets);
      }
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && !ev.shiftKey && ev.key.toLowerCase() === 'v') {
      if (sftpClipboard.payload) {
        ev.preventDefault();
        ev.stopPropagation();
        void pasteClipboardHere();
      }
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && !ev.shiftKey && ev.key.toLowerCase() === 'd') {
      const selected = selectedRemoteEntries();
      const targets = selected.length > 0 ? selected : visibleEntries.filter((c) => c.name === focusedRemoteName);
      if (targets.length > 0) {
        ev.preventDefault();
        ev.stopPropagation();
        void downloadEntries(targets);
      }
      return;
    }
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && ev.key.toLowerCase() === 'a') {
      ev.preventDefault();
      ev.stopPropagation();
      selectAllRemote();
      return;
    }
    if (ev.key === 'Delete') {
      const selected = selectedRemoteEntries();
      if (selected.length > 0) {
        ev.preventDefault();
        ev.stopPropagation();
        void removeEntries(selected);
      }
      return;
    }
    if (ev.key === 'F2') {
      const selected = selectedRemoteEntries();
      if (selected.length === 1) {
        ev.preventDefault();
        ev.stopPropagation();
        startInlineRename(selected[0]!);
      }
      return;
    }
    if (ev.key === 'Enter' || ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
      const targetEl = ev.target instanceof Element ? ev.target : null;
      if (ev.key === 'Enter' && targetEl?.closest('button, a, summary') && !targetEl.closest('tr[data-remote-row]')) {
        return;
      }
    }
    if (ev.key === 'Enter' && ev.shiftKey) {
      const focused = remoteEntryByName(focusedRemoteName);
      if (focused?.kind === 'Dir' && onOpenInNewTab) {
        ev.preventDefault();
        ev.stopPropagation();
        onOpenInNewTab(joinPath(cwd, focused.name));
      }
      return;
    }
    if (ev.key === 'Enter') {
      const focused = remoteEntryByName(focusedRemoteName);
      if (focused) {
        ev.preventDefault();
        void enter(focused);
      }
      return;
    }
    if (ev.key === 'ArrowDown') {
      ev.preventDefault();
      focusRelativeRemote(1);
    } else if (ev.key === 'ArrowUp') {
      ev.preventDefault();
      focusRelativeRemote(-1);
    }
  }

  function openRemoteMenu(entry: SftpEntry | null, ev: MouseEvent) {
    ev.preventDefault();
    ev.stopPropagation();
    remotePaneEl?.focus({ preventScroll: true });
    rememberRemoteActionPosition(ev);
    if (entry) {
      if (!selectedRemoteNames.has(entry.name)) selectRemoteEntry(entry);
      focusedRemoteName = entry.name;
    }
    remoteMenuEntry = entry;
    remoteMenuX = ev.clientX;
    remoteMenuY = ev.clientY;
    lastRemoteActionPosition = { x: remoteMenuX, y: remoteMenuY };
    remoteMenuOpen = true;
  }

  function closeRemoteMenu() {
    remoteMenuOpen = false;
    remoteMenuEntry = null;
  }

  const otherSftpSessions = $derived(sftpSessionRegistry.others(registryId));

  async function receiveRemoteDrop(payload: RemoteDragPayload) {
    if (!sessionId || !payload.sourceSessionId) {
      onError(i18n.t('sftp.crossTransferUnavailable'));
      return;
    }
    for (const item of normalizeRemoteDragItems(payload)) {
      const destPath = joinPath(cwd, item.name);
      if (onRemoteCrossTransfer) {
        onRemoteCrossTransfer({
          sourceSessionId: payload.sourceSessionId,
          sourceLabel: payload.sourceLabel,
          sourceProfile: payload.sourceProfile,
          sourcePath: item.path,
          sourceKind: item.kind,
          sourceSize: item.size,
          destSessionId: sessionId,
          destLabel: target?.name ?? i18n.t('sftp.sshSession'),
          destProfile: target?.ssh,
          destDir: cwd,
          destPath,
          name: item.name,
        });
      } else {
        try {
          fileService.queue.enqueue({
            name: item.name,
            source: { kind: 'remote', sessionId: payload.sourceSessionId, profileId: payload.sourceProfileId, path: item.path, label: payload.sourceLabel },
            destination: { kind: 'remote', sessionId, path: destPath, profileId: profile?.id ?? source?.profileId },
            entryKind: item.kind,
            size: item.size,
          });
        } catch (e) { onError(String(e)); }
      }
    }
  }

  async function sendEntryToSession(entry: SftpEntry, dest: RegisteredSftpSession) {
    if (!sessionId) return;
    closeRemoteMenu();
    const srcPath = joinPath(cwd, entry.name);
    const destPath = joinPath(dest.cwd, entry.name);
    if (onRemoteCrossTransfer && (entry.kind === 'File' || entry.kind === 'Dir')) {
      onRemoteCrossTransfer({
        sourceSessionId: sessionId,
        sourceLabel: target?.name ?? i18n.t('sftp.sshSession'),
        sourceProfile: target?.ssh,
        sourcePath: srcPath,
        sourceKind: entry.kind,
        sourceSize: entry.size,
        destSessionId: dest.sessionId,
        destLabel: dest.label,
        destProfile: dest.profile,
        destDir: dest.cwd,
        destPath,
        name: entry.name,
      });
      return;
    }
    if (entry.kind !== 'File' && entry.kind !== 'Dir') return;
    try { fileService.queue.enqueue({ name: entry.name, source: { kind: 'remote', sessionId, path: srcPath, profileId: profile?.id ?? source?.profileId }, destination: { kind: 'remote', sessionId: dest.sessionId, path: destPath }, entryKind: entry.kind, size: entry.size }); }
    catch (e) { onError(String(e)); }
  }

  function toggleTransferSelection(id: string) {
    const next = new Set(selectedTransferIds);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    selectedTransferIds = next;
  }

  function selectAllTransfers() {
    selectedTransferIds = new Set(sharedTasks.map((t) => t.id));
  }

  function invertTransferSelection() {
    const next = new Set<string>();
    for (const t of sharedTasks) {
      if (!selectedTransferIds.has(t.id)) next.add(t.id);
    }
    selectedTransferIds = next;
  }

  function clearTransferSelection() {
    selectedTransferIds = new Set();
  }

  function removeSelectedTransfers() {
    fileService.queue.remove(selectedTransferIds);
    clearTransferSelection();
  }

  function pauseSelectedTransfers() {
    fileService.queue.pauseMany(selectedTransferIds);
  }

  function resumeSelectedTransfers() {
    fileService.queue.resumeMany(selectedTransferIds);
  }

  function cancelSelectedTransfers() {
    for (const id of selectedTransferIds) fileService.queue.cancel(id);
  }

  function retrySelectedTransfers() {
    const { failed } = fileService.queue.retryMany(selectedTransferIds);
    if (failed > 0) onError(fileMessage('interrupted'));
  }

  async function openRemoteExternally(
    entry: SftpEntry,
    openMode: 'default' | 'open_with' | 'editor',
    explicitCommand?: string,
  ) {
    if (!sessionId || entry.kind !== 'File') return;
    if (!isDesktopRuntime()) {
      onError(i18n.t('sftp.localCopyNeedsNative'));
      return;
    }
    let editorCommand = explicitCommand;
    if (openMode === 'editor' && !editorCommand) {
      editorCommand = sftpSettings.resolvePreferredEditor()?.command;
      if (!editorCommand) {
        onError(i18n.t('sftp.configureEditorHint'));
        return;
      }
    }
    try {
      await rpc.call('sftp.openRemoteEdit', {
        id: sessionId,
        remote_path: joinPath(cwd, entry.name),
        open_mode: openMode,
        editor_command: editorCommand ?? null,
        auto_sync: sftpSettings.interaction.externalEditAutoSync,
      });
    } catch (e) {
      onError((e as Error).message);
    }
  }

  function copyRemoteToClipboard(targets: SftpEntry[]) {
    if (!sessionId || targets.length === 0) return;
    sftpClipboard.copy({
      endpoint: 'remote',
      baseDir: cwd,
      sessionId,
      profileId: profile?.id ?? source?.profileId,
      label: target?.name ?? i18n.t('sftp.sshSession'),
      profile: target?.ssh,
      items: targets
        .filter((e) => e.kind === 'File' || e.kind === 'Dir')
        .map((e) => ({
          path: joinPath(cwd, e.name),
          name: e.name,
          kind: e.kind === 'Dir' ? 'Dir' : 'File',
          size: e.size,
        })),
    });
  }

  async function pasteClipboardHere() {
    if (!sessionId || !sftpClipboard.payload) return;
    try {
      await pasteClipboardItems({
        clipboard: sftpClipboard.payload,
        destination: {
          kind: 'remote',
          dir: cwd,
          sessionId,
          profileId: profile?.id ?? source?.profileId,
          label: target?.name ?? i18n.t('sftp.sshSession'),
        },
        rpc,
        queue: fileService.queue,
        onRemoteRefresh: refresh,
      });
    } catch (e) {
      onError((e as Error).message);
    }
  }

  async function compressRemoteEntries(targets: SftpEntry[], format: 'tar_gz' | 'zip') {
    if (!sessionId || targets.length === 0) return;
    const ext = format === 'zip' ? '.zip' : '.tar.gz';
    const baseName = targets.length === 1 ? `${targets[0]!.name}${ext}` : `archive${ext}`;
    const name = await appPrompt(i18n.t('sftp.compressPrompt'), {
      defaultValue: baseName,
      position: focusedDialogPosition(),
    });
    if (!name || validateEntryName(name)) {
      if (name !== null) onError(i18n.t('sftp.invalidName'));
      return;
    }
    try {
      await rpc.call('sftp.compress', {
        id: sessionId,
        base_dir: cwd,
        names: targets.map((t) => t.name),
        archive_name: name.trim(),
        format,
      });
      await refresh();
    } catch (e) {
      onError((e as Error).message);
    }
  }

  async function extractRemoteArchive(entry: SftpEntry) {
    if (!sessionId) return;
    try {
      await rpc.call('sftp.extract', {
        id: sessionId,
        archive_path: joinPath(cwd, entry.name),
        dest_dir: cwd,
      });
      await refresh();
    } catch (e) {
      onError((e as Error).message);
    }
  }

  async function applyChownMany(targets: SftpEntry[], preset?: string) {
    if (!sessionId || targets.length === 0) return;
    let owner = preset;
    if (!owner) {
      const raw = await appPrompt(i18n.t('sftp.chownPrompt'), {
        defaultValue: targets[0]?.owner ?? '',
        position: focusedDialogPosition(),
      });
      if (raw === null || !sessionId) return;
      owner = raw.trim();
    }
    if (!owner) return;
    try {
      await rpc.call('sftp.chown', {
        id: sessionId,
        paths: targets.map((t) => joinPath(cwd, t.name)),
        owner,
      });
      await refresh();
    } catch (e) {
      onError((e as Error).message);
    }
  }

  async function applyChgrpMany(targets: SftpEntry[], preset?: string) {
    if (!sessionId || targets.length === 0) return;
    let group = preset;
    if (!group) {
      const raw = await appPrompt(i18n.t('sftp.chgrpPrompt'), {
        defaultValue: '',
        position: focusedDialogPosition(),
      });
      if (raw === null || !sessionId) return;
      group = raw.trim();
    }
    if (!group) return;
    try {
      await rpc.call('sftp.chgrp', {
        id: sessionId,
        paths: targets.map((t) => joinPath(cwd, t.name)),
        group,
      });
      await refresh();
    } catch (e) {
      onError((e as Error).message);
    }
  }

  function startInlineRename(e: SftpEntry) {
    if (loading) return;
    selectRemoteEntry(e);
    renamingName = e.name;
    renameDraft = e.name;
  }

  function cancelInlineRename() {
    renamingName = null;
    renameDraft = '';
  }

  async function commitInlineRename(prevName: string) {
    const nextName = renameDraft.trim();
    renamingName = null;
    if (!sessionId || !nextName || nextName === prevName) return;
    if (validateEntryName(nextName)) {
      onError(i18n.t('sftp.invalidName'));
      return;
    }
    try {
      await rpc.call('sftp.rename', {
        id: sessionId,
        from: joinPath(cwd, prevName),
        to: joinPath(cwd, nextName),
      });
      await refresh();
    } catch (err) {
      onError(`rename: ${(err as Error).message}`);
    }
  }

  async function mkdirHere() {
    if (!sessionId) return;
    const name = await appPrompt(i18n.t('sftp.mkdirPrompt'), { position: focusedDialogPosition() });
    if (name === null || !sessionId) return;
    if (validateEntryName(name)) {
      onError(i18n.t('sftp.invalidName'));
      return;
    }
    try {
      await rpc.call('sftp.mkdir', { id: sessionId, path: joinPath(cwd, name.trim()) });
      await refresh();
    } catch (e) {
      onError((e as Error).message);
    }
  }

  async function createFileHere() {
    if (!sessionId) return;
    const name = await appPrompt(i18n.t('sftp.newFilePrompt'), { position: focusedDialogPosition() });
    if (name === null || !sessionId) return;
    if (validateEntryName(name)) {
      onError(i18n.t('sftp.invalidName'));
      return;
    }
    try {
      await rpc.call('sftp.createFile', { id: sessionId, path: joinPath(cwd, name.trim()) });
      await refresh();
    } catch (e) {
      onError((e as Error).message);
    }
  }

  async function createSymlinkHere() {
    if (!sessionId) return;
    const linkName = await appPrompt(i18n.t('sftp.symlinkNamePrompt'), { position: focusedDialogPosition() });
    if (linkName === null || !sessionId) return;
    if (validateEntryName(linkName)) {
      onError(i18n.t('sftp.invalidName'));
      return;
    }
    const targetPath = await appPrompt(i18n.t('sftp.symlinkTargetPrompt'), { position: focusedDialogPosition() });
    const trimmedTarget = targetPath?.trim();
    if (!trimmedTarget || !sessionId) return;
    try {
      await rpc.call('sftp.symlink', {
        id: sessionId,
        target: trimmedTarget,
        link_path: joinPath(cwd, linkName.trim()),
      });
      await refresh();
    } catch (e) {
      onError((e as Error).message);
    }
  }

  async function applyChmodMany(targets: SftpEntry[], spec: string) {
    if (!sessionId) return;
    const valid = targets.filter((t) => t.kind !== 'Symlink');
    if (valid.length === 0) return;
    const refEntry = valid[0]!;
    let customSpec = spec;
    if (spec === 'custom') {
      const def = (refEntry.mode & 0o7777).toString(8).padStart(3, '0');
      const raw = await appPrompt(i18n.t('sftp.chmodPrompt'), { defaultValue: def, position: focusedDialogPosition() });
      if (raw === null || !sessionId) return;
      customSpec = raw;
    }
    try {
      if (customSpec === 'u+x' || customSpec === 'a+x') {
        for (const item of valid) {
          const mode = parseChmodInput(customSpec, item.mode);
          if (mode === null) {
            onError(i18n.t('sftp.chmodInvalid'));
            return;
          }
          await rpc.call('sftp.chmod', { id: sessionId, path: joinPath(cwd, item.name), mode });
        }
      } else {
        const mode = parseChmodInput(customSpec, refEntry.mode);
        if (mode === null) {
          onError(i18n.t('sftp.chmodInvalid'));
          return;
        }
        await rpc.call('sftp.chmodBatch', {
          id: sessionId,
          paths: valid.map((item) => joinPath(cwd, item.name)),
          mode,
        });
      }
      await refresh();
    } catch (e) {
      onError((e as Error).message);
    }
  }

  async function copyLocation(entry: SftpEntry | null, part: 'full' | 'name') {
    const full = entry ? joinPath(cwd, entry.name) : cwd;
    const name = entry ? entry.name : (cwd.split('/').filter(Boolean).pop() ?? '/');
    try {
      await navigator.clipboard.writeText(part === 'full' ? full : name);
    } catch (e) {
      onError((e as Error).message);
    }
  }

  function openInTerminalFor(entry?: SftpEntry | null) {
    if (!onOpenInTerminal || !target) return;
    const targetDir = entry?.kind === 'Dir' ? joinPath(cwd, entry.name) : cwd;
    onOpenInTerminal({
      kind: 'remote',
      profileId: profile?.id ?? source?.profileId,
      source: { name: target.name, ssh: target.ssh },
      cwd: targetDir,
      sudo: sudoMode,
    });
  }

  const remoteContextItems = $derived.by((): SftpMenuItem[] => {
    const entry = remoteMenuEntry;
    const selected = selectedRemoteEntries();
    const targets = entry
      ? (selected.length > 1 && selected.some((item) => item.name === entry.name) ? selected : [entry])
      : [];
    const multi = targets.length > 1;
    const list: SftpMenuItem[] = [];
    const preferredEditor = sftpSettings.resolvePreferredEditor();
    const vscodeEditor = sftpSettings.resolveVsCodeEditor();

    if (entry) {
      if (!multi && (entry.kind === 'Dir' || entry.kind === 'Symlink')) {
        list.push({
          kind: 'action',
          id: 'rctx-open',
          label: i18n.t('sftp.contextOpen'),
          icon: Folder,
          shortcut: '↵',
          onSelect: () => { void enter(entry); },
        });
        if (entry.kind === 'Dir' && onOpenInNewTab) {
          list.push({
            kind: 'action',
            id: 'rctx-new-tab',
            label: i18n.t('sftp.openInNewTab'),
            icon: Folder,
            shortcut: 'Shift+↵',
            onSelect: () => onOpenInNewTab?.(joinPath(cwd, entry.name)),
          });
        }
      } else if (targets.some((item) => item.kind === 'File' || item.kind === 'Dir')) {
        list.push({
          kind: 'action',
          id: 'rctx-download-top',
          label: multi
            ? i18n.t('sftp.contextDownloadSelected', { count: targets.length })
            : entry.kind === 'Dir'
              ? i18n.t('common.downloadFolder')
              : i18n.t('sftp.contextDownload'),
          icon: Download,
          shortcut: 'Ctrl+D',
          onSelect: () => { void downloadEntries(targets); },
        });
      }

      if (!multi && entry.kind === 'File' && isDesktopRuntime()) {
        list.push(
          ...buildExternalOpenMenuItems({
            idPrefix: 'rctx-remote',
            preferredEditor,
            vscodeEditor,
            isDir: false,
            onOpenDefault: () => { void openRemoteExternally(entry, 'default'); },
            onOpenWith: () => { void openRemoteExternally(entry, 'open_with'); },
            onEditWithPreferred: () => { void openRemoteExternally(entry, 'editor'); },
            onOpenInVsCodeFile: vscodeEditor
              ? () => { void openRemoteExternally(entry, 'editor', vscodeEditor.command); }
              : undefined,
          }),
        );
      }

      if (!multi && entry.kind === 'File' && isLikelyTextEditable(entry.name, entry.size, TEXT_EDIT_MAX_BYTES)) {
        list.push({
          kind: 'action',
          id: 'rctx-builtin-edit',
          label: i18n.t('sftp.contextBuiltinEdit'),
          icon: FileText,
          onSelect: () => { void openTextEditor(entry); },
        });
      }
    }

    if (canOpenTerminal) {
      const showRunScript = !multi && entry && entry.kind === 'File' && isScriptFilename(entry.name, entry.mode);
      list.push({
        kind: 'action',
        id: 'rctx-terminal',
        label: showRunScript ? i18n.t('sftp.runScriptInTerminal') : i18n.t('sftp.openInTerminal'),
        icon: showRunScript ? Terminal : SquareTerminal,
        shortcut: 'Ctrl+T',
        onSelect: () => openInTerminalFor(entry),
      });
    }
    list.push({
      kind: 'action',
      id: 'rctx-sudo',
      label: sudoMode ? i18n.t('sftp.exitRoot') : i18n.t('sftp.openAsRoot'),
      icon: Shield,
      shortcut: 'Shift+R',
      checked: sudoMode,
      onSelect: () => {
        if (sudoMode) void reconnect(false, cwd);
        else void openAsRoot(entry?.kind === 'Dir' ? joinPath(cwd, entry.name) : cwd);
      },
    });
    list.push({ kind: 'separator', id: 'rctx-sep-1' });
    if (entry && sessionId) {
      list.push({
        kind: 'action',
        id: 'rctx-copy-files',
        label: i18n.t('sftp.contextCopy'),
        icon: Copy,
        shortcut: 'Ctrl+C',
        onSelect: () => copyRemoteToClipboard(targets),
      });
    }
    const fullLoc = entry ? joinPath(cwd, entry.name) : cwd;
    const baseLoc = entry ? entry.name : (cwd.split('/').filter(Boolean).pop() ?? '/');
    list.push({
      kind: 'submenu',
      id: 'rctx-copy',
      label: i18n.t('sftp.copyLocation'),
      icon: Copy,
      items: [
        {
          kind: 'action',
          id: 'rctx-copy-full',
          label: fullLoc,
          shortcut: 'Ctrl+Alt+C',
          onSelect: () => { void copyLocation(entry, 'full'); },
        },
        {
          kind: 'action',
          id: 'rctx-copy-name',
          label: baseLoc,
          shortcut: 'Ctrl+Shift+C',
          onSelect: () => { void copyLocation(entry, 'name'); },
        },
      ],
    });
    if (sftpClipboard.payload && sessionId) {
      list.push({
        kind: 'action',
        id: 'rctx-paste-files',
        label: i18n.t('sftp.contextPaste'),
        icon: Clipboard,
        shortcut: 'Ctrl+V',
        onSelect: () => { void pasteClipboardHere(); },
      });
    }
    if (entry && (entry.kind === 'Dir' || multi)) {
      list.push({
        kind: 'action',
        id: 'rctx-download',
        label: multi
          ? i18n.t('sftp.contextDownloadSelected', { count: targets.length })
          : i18n.t('common.downloadFolder'),
        icon: Download,
        shortcut: 'Ctrl+D',
        onSelect: () => { void downloadEntries(targets); },
      });
    }
    if (sessionId && entry) {
      list.push({
        kind: 'submenu',
        id: 'rctx-compress',
        label: i18n.t('sftp.compressMenu'),
        icon: Archive,
        items: [
          {
            kind: 'action',
            id: 'rctx-compress-targz',
            label: i18n.t('sftp.compressTarGz'),
            onSelect: () => { void compressRemoteEntries(targets, 'tar_gz'); },
          },
          {
            kind: 'action',
            id: 'rctx-compress-zip',
            label: i18n.t('sftp.compressZip'),
            onSelect: () => { void compressRemoteEntries(targets, 'zip'); },
          },
        ],
      });
      if (!multi && entry.kind === 'File' && isArchiveFilename(entry.name)) {
        list.push({
          kind: 'action',
          id: 'rctx-extract',
          label: i18n.t('sftp.extractHere'),
          icon: Archive,
          onSelect: () => { void extractRemoteArchive(entry); },
        });
      }
    }
    if (sessionId) {
      list.push({
        kind: 'submenu',
        id: 'rctx-new',
        label: i18n.t('sftp.newMenu'),
        icon: FolderPlus,
        items: [
          { kind: 'action', id: 'rctx-new-file', label: i18n.t('sftp.newFile'), icon: FilePlus, onSelect: () => { void createFileHere(); } },
          { kind: 'action', id: 'rctx-new-dir', label: i18n.t('sftp.newFolder'), icon: FolderPlus, onSelect: () => { void mkdirHere(); } },
          { kind: 'action', id: 'rctx-new-symlink', label: i18n.t('sftp.newSymlink'), icon: Link2, onSelect: () => { void createSymlinkHere(); } },
        ],
      });
    }
    if (entry) {
      if (!multi) {
        list.push({
          kind: 'action',
          id: 'rctx-rename',
          label: i18n.t('sftp.contextRename'),
          icon: Pencil,
          shortcut: 'F2',
          onSelect: () => startInlineRename(entry),
        });
      }
      const chmodTargets = targets.filter((t) => t.kind !== 'Symlink');
      const canRelPlusX = chmodTargets.some((t) => (t.mode & 0o7777) > 0);
      const presets = ['400', '600', '644', '700', '755', '777', 'u+x', 'a+x'] as const;
      list.push({
        kind: 'submenu',
        id: 'rctx-chmod',
        label: i18n.t('sftp.chmod'),
        icon: Shield,
        disabled: chmodTargets.length === 0,
        items: [
          ...presets.map((spec) => ({
            kind: 'action' as const,
            id: `rctx-chmod-${spec}`,
            label: spec,
            disabled: (spec === 'u+x' || spec === 'a+x') && !canRelPlusX,
            onSelect: () => { void applyChmodMany(chmodTargets, spec); },
          })),
          { kind: 'separator', id: 'rctx-chmod-sep' },
          {
            kind: 'action',
            id: 'rctx-chmod-custom',
            label: i18n.t('sftp.chmodCustom'),
            onSelect: () => { void applyChmodMany(chmodTargets, 'custom'); },
          },
        ],
      });
      const commonOwners = [...new Set(['root', target?.ssh.user, entry.owner].filter((v): v is string => Boolean(v && v.trim())))];
      list.push({
        kind: 'submenu',
        id: 'rctx-chown',
        label: i18n.t('sftp.chown'),
        icon: UserCog,
        items: [
          ...commonOwners.map((owner) => ({
            kind: 'action' as const,
            id: `rctx-chown-${owner}`,
            label: owner,
            onSelect: () => { void applyChownMany(targets, owner); },
          })),
          ...(commonOwners.length > 0 ? [{ kind: 'separator' as const, id: 'rctx-chown-sep' }] : []),
          {
            kind: 'action',
            id: 'rctx-chown-custom',
            label: i18n.t('sftp.custom'),
            onSelect: () => { void applyChownMany(targets); },
          },
        ],
      });
      const commonGroups = [...new Set(['root', 'users', 'staff', target?.ssh.user].filter((v): v is string => Boolean(v && v.trim())))];
      list.push({
        kind: 'submenu',
        id: 'rctx-chgrp',
        label: i18n.t('sftp.chgrp'),
        icon: Users,
        items: [
          ...commonGroups.map((grp) => ({
            kind: 'action' as const,
            id: `rctx-chgrp-${grp}`,
            label: grp,
            onSelect: () => { void applyChgrpMany(targets, grp); },
          })),
          { kind: 'separator', id: 'rctx-chgrp-sep' },
          {
            kind: 'action',
            id: 'rctx-chgrp-custom',
            label: i18n.t('sftp.custom'),
            onSelect: () => { void applyChgrpMany(targets); },
          },
        ],
      });
      if (!multi && otherSftpSessions.length > 0) {
        list.push({
          kind: 'submenu',
          id: 'rctx-send',
          label: i18n.t('sftp.sendToSessionTitle'),
          icon: ExternalLink,
          items: otherSftpSessions.map((dest) => ({
            kind: 'action',
            id: `rctx-send-${dest.registryId}`,
            label: i18n.t('sftp.sendToSession', { label: dest.label }),
            icon: ExternalLink,
            onSelect: () => { void sendEntryToSession(entry, dest); },
          })),
        });
      }
      list.push({ kind: 'separator', id: 'rctx-sep-2' });
      list.push({
        kind: 'action',
        id: 'rctx-delete',
        label: multi ? i18n.t('sftp.contextDeleteSelected', { count: targets.length }) : i18n.t('sftp.contextDelete'),
        icon: Trash2,
        shortcut: 'Delete',
        danger: true,
        onSelect: () => { void removeEntries(targets); },
      });
    }
    return list;
  });

  async function downloadEntries(targets: SftpEntry[], preferConfiguredDir = false) {
    if (!sessionId || targets.length === 0) return;
    if (targets.length === 1 && !preferConfiguredDir) {
      await downloadEntry(targets[0]!);
      return;
    }
    const valid = targets.filter((t) => t.kind === 'File' || t.kind === 'Dir');
    if (valid.length === 0) return;
    if (!isDesktopRuntime()) {
      for (const t of valid) {
        if (t.kind === 'File') await downloadEntry(t);
      }
      return;
    }
    const modalLocalDir = showLocalPaneEffective && localCwd && localCwd !== DRIVES_ROOT ? localCwd : null;
    let baseDir: string | null | undefined = oppositeLocalPath || modalLocalDir || defaultDownloadDir || null;
    if (!baseDir && valid.length === 1 && valid[0]!.kind === 'File') {
      await downloadEntry(valid[0]!);
      return;
    }
    if (!baseDir) {
      baseDir = await pickDirectoryPath();
    }
    if (!baseDir) return;
    lastDownloadPath = baseDir;
    for (const item of valid) {
      fileService.queue.enqueue({
        name: item.name,
        source: { kind: 'remote', sessionId, profileId: profile?.id ?? source?.profileId, path: joinPath(cwd, item.name), label: target?.name },
        destination: { kind: 'local', path: joinLocalPath(baseDir, item.name) },
        entryKind: item.kind === 'Dir' ? 'Dir' : 'File',
        size: item.size,
      });
    }
  }

  async function downloadEntry(e: SftpEntry) {
    if (!sessionId) return;
    if (e.kind === 'Dir') {
      await downloadDirectory(e);
      return;
    }
    if (e.kind !== 'File') return;
    if (typeof window !== 'undefined' && typeof getTauriInvoke === 'function' && !getTauriInvoke()) {
      const url = `/api/sftp/${encodeURIComponent(sessionId)}/download?path=${encodeURIComponent(joinPath(cwd, e.name))}`;
      const a = document.createElement('a');
      a.href = url;
      a.download = e.name;
      document.body.appendChild(a);
      a.click();
      a.remove();
      return;
    }
    let savePath = await pickSavePath(e.name);
    if (savePath === undefined && defaultDownloadDir) {
      const sep = defaultDownloadDir.includes('\\') ? '\\' : '/';
      savePath = `${defaultDownloadDir.replace(/[/\\]+$/, '')}${sep}${e.name}`;
    }
    if (savePath === null) return;
    if (savePath) lastDownloadPath = savePath;
    const id = nextTransferId();
    const path = joinPath(cwd, e.name);
    enqueueDownloadTransfer(e, path, e.name, {
      id,
      localPath: savePath,
    });
  }

  function enqueueDownloadTransfer(
    entry: SftpEntry,
    path: string,
    name: string,
    extra: Pick<TransferTask, 'id'> & Partial<TransferTask>,
  ) {
    enqueueTransfer({
      id: extra.id,
      kind: 'download',
      name,
      path,
      size: entry.size,
      transferred: 0,
      status: 'queued',
      localPath: extra.localPath,
      localBaseDir: extra.localBaseDir,
      relativePath: extra.relativePath,
    });
  }

  async function downloadDirectory(e: SftpEntry) {
    let baseDir = await pickDirectoryPath();
    if (baseDir === undefined && defaultDownloadDir) baseDir = defaultDownloadDir;
    if (baseDir === null) return;
    if (baseDir === undefined) {
      onError('download folder: desktop directory picker is not available');
      return;
    }
    lastDownloadPath = baseDir;
    preparingTransfers = true;
    try {
      if (sessionId) fileService.queue.enqueue({ name: e.name, source: { kind: 'remote', sessionId, profileId: profile?.id ?? source?.profileId, path: joinPath(cwd, e.name) }, destination: { kind: 'local', path: joinLocalPath(baseDir, e.name) }, entryKind: 'Dir', size: 0 });
    } catch (err) {
      onError(`download folder ${e.name}: ${(err as Error).message}`);
    } finally {
      preparingTransfers = false;
    }
  }

  async function uploadFile() {
    if (!sessionId) return;
    const input = document.createElement('input');
    input.type = 'file';
    input.multiple = true;
    input.onchange = async () => {
      const files = Array.from(input.files ?? []);
      for (const f of files) {
        const id = nextTransferId();
        uploadFiles.set(id, f);
        enqueueTransfer({
          id,
          kind: 'upload',
          name: f.name,
          path: joinPath(cwd, f.name),
          size: f.size,
          transferred: 0,
          status: 'queued',
        });
      }
    };
    input.click();
  }

  async function uploadFolder() {
    if (!sessionId) return;
    const input = document.createElement('input') as HTMLInputElement & { webkitdirectory?: boolean };
    input.type = 'file';
    input.multiple = true;
    input.webkitdirectory = true;
    input.setAttribute('webkitdirectory', '');
    input.onchange = async () => {
      const files = Array.from(input.files ?? []);
      for (const f of files) {
        const relative = safeRelativeSegments(f.webkitRelativePath || f.name);
        if (relative.length === 0) continue;
        const id = nextTransferId();
        uploadFiles.set(id, f);
        enqueueTransfer({
          id,
          kind: 'upload',
          name: relative.join('/'),
          path: joinPathSegments(cwd, relative),
          size: f.size,
          transferred: 0,
          status: 'queued',
        });
      }
    };
    input.click();
  }

  function formatSize(n: number): string {
    return formatBytes(n);
  }

  let breadcrumbs = $derived.by(() => {
    const parts = cwd.split('/').filter((p) => p.length > 0);
    const out: { label: string; path: string }[] = [{ label: '/', path: '/' }];
    let acc = '';
    for (const p of parts) {
      acc += '/' + p;
      out.push({ label: p, path: acc });
    }
    return out;
  });

  async function jumpTo(p: string) {
    if (loading) return;
    await navigateTo(p);
  }

  function toggleSudoMode() {
    if (sudoMode) void reconnect(false, cwd);
    else void openAsRoot(cwd);
  }

  async function chooseDownloadDir() {
    if (browseBusy) return;
    browseBusy = true;
    try {
      const picked = await pickDirectoryPath();
      if (!picked) return;
      defaultDownloadDir = picked;
      lastDownloadPath = picked;
      try {
        const cur = await rpc.call<{ value: unknown }>('settings.get', { key: 'sftp' });
        const base = cur?.value && typeof cur.value === 'object' ? (cur.value as Record<string, unknown>) : {};
        await rpc.call('settings.set', {
          key: 'sftp',
          value: { ...base, defaultDownloadDir: picked },
        });
      } catch (e) {
        onError(`sftp settings: ${(e as Error).message}`);
      }
    } finally {
      browseBusy = false;
    }
  }

  onMount(() => {
    void sftpSettings.ensureLoaded(rpc);
    const unsubscribe = fileService.queue.subscribe(() => { sharedTasks = fileService.queue.tasks.map(t => ({ ...t })); });
    void (async () => {
      await loadSftpSettings();
      await initLocalPane();
    })();
    return unsubscribe;
  });

  onDestroy(() => {
    remoteMarquee.destroy();
    sftpSessionRegistry.unregister(registryId);
    destroyed = true;
    connectSeq++;
    browserLease?.release();
    browserLease = null;
  });
</script>

<div
  class={mode === 'modal'
    ? 'fixed inset-0 bg-black/60 z-50 grid place-items-center p-6'
    : 'h-full w-full min-w-0 bg-[var(--color-panel)]'}
  data-aerotab-modal={mode === 'modal' ? '' : undefined}
  data-aerotab-focus-zone=""
  data-aerotab-sftp-pane=""
  role={mode === 'modal' ? 'dialog' : 'complementary'}
  aria-modal={mode === 'modal'}
  aria-label={i18n.t('sftp.aria')}
>
  <div
    class="sftp-browser-surface {mode === 'modal'
      ? 'panel w-full max-w-[min(1200px,96vw)] h-full max-h-[720px] flex flex-col overflow-hidden'
      : 'h-full w-full flex flex-col overflow-hidden bg-[var(--color-panel)]'}"
  >
    {#if !embedded}
      <header class="flex flex-col gap-0.5 px-4 py-2 border-b border-[var(--color-border-soft)]">
        <div class="flex items-center gap-2 min-w-0">
          <div class="text-[var(--color-accent)] font-semibold text-[13px] shrink-0">SFTP</div>
          <div class="min-w-0 flex-1">
            <div class="text-[14px] text-[var(--color-fg)] truncate">{target?.name ?? i18n.t('sftp.sshSession')}</div>
            {#if target}
              <div class="text-[12px] font-mono text-[var(--color-fg-muted)] truncate">{profileEndpointLabel({ name: target.name, kind: 'ssh', ssh: target.ssh } as StoredProfile)}</div>
            {/if}
          </div>
          <button
            type="button"
            class="px-2 py-0.5 rounded text-[12px] border {sudoMode ? 'border-[var(--color-accent)] text-[var(--color-accent)] bg-[var(--color-accent-soft)]' : 'border-[var(--color-border-soft)] text-[var(--color-fg-muted)] hover:text-[var(--color-fg)]'}"
            onclick={toggleSudoMode}
            title={i18n.t('sftp.toggleSudo')}
            aria-pressed={sudoMode}
          >sudo</button>
          <div class="ml-auto flex items-center gap-1 shrink-0">
          {#if onPopOut}
            <button
              type="button"
              class="btn-ghost p-1"
              onclick={() => onPopOut(sudoMode)}
              title={i18n.t('sftp.openWindow')}
              aria-label={i18n.t('sftp.openWindow')}
            >
              <ExternalLink size={14} />
            </button>
          {/if}
          {#if mode === 'dock' && onCollapse}
            <button
              type="button"
              class="btn-ghost p-1"
              onclick={onCollapse}
              title={i18n.t('sftp.collapseDock')}
              aria-label={i18n.t('sftp.collapseDock')}
            >
              <PanelRightClose size={14} />
            </button>
          {/if}
          <button
            type="button"
            class="btn-ghost p-1"
            onclick={onClose}
            aria-label={i18n.t('common.close')}
          >
            <X size={14} />
          </button>
        </div>
        </div>
        {#if mode === 'dock'}
          <div class="text-[12px] text-[var(--color-fg-muted)]">{i18n.t('sftp.independentConnection')}</div>
        {/if}
      </header>
    {/if}

    {#if listError}
      <div class="sftp-list-error mx-3 mt-2 px-3 py-2 rounded border border-[var(--color-danger)]/40 bg-[var(--color-danger)]/10
                  text-[14px] text-[var(--color-fg)] flex items-center gap-2">
        <span role="alert" class="min-w-0 break-words">{i18n.t('sftp.listFailed', { message: listError })}</span>
        <button type="button" class="btn-secondary shrink-0 text-[14px] px-2 py-0.5" onclick={retryRemoteList}>
          {i18n.t('sftp.retryList')}
        </button>
      </div>
    {/if}

    <div class="flex-1 min-h-0 flex flex-col">
    <div class="flex-1 min-h-0 flex">
      {#if showLocalPaneEffective}
        <div style={`width:${localWidth}px;max-width:70%;`} class="shrink-0 min-w-0 flex flex-col min-h-0">
          <SftpLocalPane
            {rpc}
            cwd={localCwd}
            entries={localEntries}
            loading={localLoading}
            listError={localListError}
            oppositeRemote={sessionId ? { sessionId, profileId: profile?.id ?? source?.profileId, cwd, label: target?.name } : null}
            onRefresh={() => { void refreshLocal(); }}
            onNavigate={(p) => { void navigateLocal(p); }}
            onGoUp={() => { void localGoUp(); }}
            onDragOverPane={preventDragDefaults}
            onDropRemote={(e) => { void handleLocalPaneDrop(e); }}
            onDropFiles={(e) => { void handleLocalOsFileDrop(e); }}
            {onError}
          />
        </div>
        <Splitter value={localWidth} min={100} max={900} label={i18n.t('sftp.resizeDock')} onChange={v=>localWidth=v} storageKey="sftp.local" />
      {/if}
      <div
        bind:this={remotePaneEl}
        class="flex-1 min-w-0 flex flex-col min-h-0 outline-none"
        role="listbox"
        tabindex="0"
        aria-busy={loading}
        aria-label={i18n.t('sftp.remotePane')}
        onkeydown={onRemotePaneKeydown}
        ondragover={preventDragDefaults}
        ondrop={(e) => { if (!loading) void handleRemotePaneDrop(e); }}
        oncontextmenu={(e) => { openRemoteMenu(null, e); }}
      >
        {#if !embedded}
          <div class="px-2 py-1 shell-section-title border-b border-[var(--color-border-soft)] flex items-center justify-between">
            <span>{i18n.t('sftp.remotePane')}</span>
            {#if preparingTransfers}
              <Loader2 size={13} class="text-[var(--color-accent)] animate-spin" />
            {/if}
          </div>
        {/if}

        <SftpPaneToolbar
          bind:this={toolbarRef}
          {cwd}
          {breadcrumbs}
          {canBack}
          {canForward}
          {loading}
          pinned={isCurrentPinned}
          {pinnedPaths}
          {recentPaths}
          {filterOpen}
          {filterQuery}
          isRemote={true}
          {sudoMode}
          {canOpenTerminal}
          canOpenNewTab={Boolean(onOpenInNewTab)}
          canCreateFile={Boolean(sessionId)}
          showUploads={true}
          onBack={() => stepHistory('back')}
          onForward={() => stepHistory('forward')}
          onGoUp={() => { void goUp(); }}
          onNavigate={(p) => { void jumpTo(p); }}
          onRefresh={() => { void refresh(); }}
          onTogglePin={() => {
            if (endpointPinKey && cwd) {
              togglePinnedPath(endpointPinKey, cwd);
              pinRevision += 1;
            }
          }}
          onToggleFilter={() => {
            filterOpen = !filterOpen;
            if (!filterOpen) filterQuery = '';
          }}
          onFilterChange={(q) => { filterQuery = q; }}
          onOpenTerminal={() => openInTerminalFor(null)}
          onOpenNewTab={() => onOpenInNewTab?.(cwd)}
          onToggleSudo={toggleSudoMode}
          onCopyFullPath={() => { void copyLocation(null, 'full'); }}
          onCopyName={() => { void copyLocation(null, 'name'); }}
          onNewFile={() => { void createFileHere(); }}
          onNewDir={() => { void mkdirHere(); }}
          onNewSymlink={() => { void createSymlinkHere(); }}
          onUploadFile={() => { void uploadFile(); }}
          onUploadFolder={() => { void uploadFolder(); }}
        />

        <div
          bind:this={remoteScrollEl}
          role="presentation"
          class="relative flex-1 min-h-0 overflow-y-auto select-none {loading && entries.length > 0 ? 'pointer-events-none opacity-70' : ''}"
          onmousedown={remoteMarquee.onMouseDown}
        >
          {#if loading && entries.length === 0 && !listError}
            <div class="px-4 py-6 text-[13px] text-[var(--color-fg-muted)]">{i18n.t('common.loading')}</div>
          {:else if visibleEntries.length === 0 && !listError}
            <div class="px-4 py-6 text-[13px] text-[var(--color-fg-muted)] italic">{i18n.t('sftp.emptyDirectory')}</div>
          {:else}
            <table class="remote-table w-full">
              <thead class="sticky top-0 remote-table-head">
                <tr>
                  <th class="text-left" aria-sort={ariaSort('name')}>
                    <button type="button" class="sort-btn" onclick={() => toggleSort('name')}>
                      <span>{i18n.t('sftp.name')}</span>
                      {#if sortState.key === 'name'}
                        {#if sortState.dir === 'asc'}<ChevronUp size={12} />{:else}<ChevronDown size={12} />{/if}
                      {/if}
                    </button>
                  </th>
                  <th class="text-left col-modified w-[124px]" aria-sort={ariaSort('mtime')}>
                    <button type="button" class="sort-btn" onclick={() => toggleSort('mtime')}>
                      <span>{i18n.t('sftp.modified')}</span>
                      {#if sortState.key === 'mtime'}
                        {#if sortState.dir === 'asc'}<ChevronUp size={12} />{:else}<ChevronDown size={12} />{/if}
                      {/if}
                    </button>
                  </th>
                  <th class="text-left col-attrs w-[94px]" aria-sort={ariaSort('mode')}>
                    <button type="button" class="sort-btn" onclick={() => toggleSort('mode')}>
                      <span>{i18n.t('sftp.attributes')}</span>
                      {#if sortState.key === 'mode'}
                        {#if sortState.dir === 'asc'}<ChevronUp size={12} />{:else}<ChevronDown size={12} />{/if}
                      {/if}
                    </button>
                  </th>
                  <th class="text-left col-owner w-[112px]" aria-sort={ariaSort('owner')}>
                    <button type="button" class="sort-btn" onclick={() => toggleSort('owner')}>
                      <span>{i18n.t('sftp.owner')}</span>
                      {#if sortState.key === 'owner'}
                        {#if sortState.dir === 'asc'}<ChevronUp size={12} />{:else}<ChevronDown size={12} />{/if}
                      {/if}
                    </button>
                  </th>
                  <th class="text-right w-[82px]" aria-sort={ariaSort('size')}>
                    <button type="button" class="sort-btn justify-end" onclick={() => toggleSort('size')}>
                      <span>{i18n.t('sftp.size')}</span>
                      {#if sortState.key === 'size'}
                        {#if sortState.dir === 'asc'}<ChevronUp size={12} />{:else}<ChevronDown size={12} />{/if}
                      {/if}
                    </button>
                  </th>
                </tr>
              </thead>
              <tbody
                ondragover={preventDragDefaults}
                ondrop={(e) => {
                  e.stopPropagation();
                  void handleRemotePaneDrop(e);
                }}
              >
                {#each visibleEntries as e (e.name)}
                  <tr
                    data-remote-row={e.name}
                    class="remote-row group {selectedRemoteNames.has(e.name) ? 'selected-row' : ''} {focusedRemoteName === e.name ? 'focused' : ''}"
                    role="option"
                    aria-selected={selectedRemoteNames.has(e.name)}
                    oncontextmenu={(ev) => { openRemoteMenu(e, ev); }}
                    onclick={(ev) => selectRemoteEntry(e, ev)}
                    ondblclick={() => { void enter(e); }}
                  >
                    <td class="truncate">
                      {#if renamingName === e.name}
                        <form
                          class="flex items-center gap-1"
                          onsubmit={(ev) => {
                            ev.preventDefault();
                            void commitInlineRename(e.name);
                          }}
                        >
                          {#if e.kind === 'Dir'}
                            <Folder size={13} class="text-[var(--color-accent)] shrink-0" />
                          {:else if e.kind === 'Symlink'}
                            <Link2 size={13} class="text-[var(--color-info)] shrink-0" />
                          {:else}
                            <FileText size={13} class="text-[var(--color-fg-muted)] shrink-0" />
                          {/if}
                          <input
                            class="input flex-1 min-w-0 py-0.5 text-[13px] font-mono"
                            bind:value={renameDraft}
                            onkeydown={(ev) => {
                              ev.stopPropagation();
                              if (ev.key === 'Escape') cancelInlineRename();
                            }}
                            onblur={() => { void commitInlineRename(e.name); }}
                          />
                        </form>
                      {:else}
                        <button
                          type="button"
                          data-sftp-drag-handle=""
                          class="flex items-center gap-1.5 w-full text-left"
                          draggable={!loading && (e.kind === 'File' || e.kind === 'Dir')}
                          ondragstart={(ev) => onRemoteDragStart(ev, e)}
                          ondblclick={(ev) => { ev.stopPropagation(); void enter(e); }}
                          onclick={(ev) => { ev.stopPropagation(); selectRemoteEntry(e, ev); }}
                        >
                          {#if e.kind === 'Dir'}
                            <Folder size={13} class="text-[var(--color-accent)] shrink-0" />
                          {:else if e.kind === 'Symlink'}
                            <Link2 size={13} class="text-[var(--color-info)] shrink-0" />
                          {:else}
                            <FileText size={13} class="text-[var(--color-fg-muted)] shrink-0" />
                          {/if}
                          <span class="truncate text-[var(--color-fg)]" title={e.name}>{e.name}</span>
                        </button>
                      {/if}
                    </td>
                    <td class="col-modified meta-cell">{formatFileDate(e.mtime)}</td>
                    <td class="col-attrs meta-cell font-mono">{formatUnixMode(e.mode)}</td>
                    <td class="col-owner meta-cell" title={formatOwner(e)}>{formatOwner(e)}</td>
                    <td class="text-right meta-cell">
                      {e.kind === 'File' ? formatSize(e.size) : ''}
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {/if}
          {#if remoteMarqueeBox}
            <div
              class="sftp-marquee-box"
              style={`left:${remoteMarqueeBox.left}px;top:${remoteMarqueeBox.top}px;width:${remoteMarqueeBox.width}px;height:${remoteMarqueeBox.height}px;`}
            ></div>
          {/if}
        </div>
      </div>
    </div>

    {#if mode === 'modal' && showLocalPane && !defaultDownloadDir && !downloadBannerDismissed}
      <div class="mx-3 mb-1 px-3 py-2 rounded border border-[var(--color-border-soft)] bg-[var(--color-panel-2)] text-[14px] flex items-center gap-2">
        <span class="min-w-0 flex-1">{i18n.t('sftp.downloadDirBanner')}</span>
        <button type="button" class="btn-secondary text-[14px] px-2 py-0.5 shrink-0" onclick={() => { void chooseDownloadDir(); }}>
          {i18n.t('sftp.pickDownloadDir')}
        </button>
        <button type="button" class="btn-ghost p-1 shrink-0" aria-label={i18n.t('common.close')} onclick={() => { downloadBannerDismissed = true; }}>
          <X size={12} />
        </button>
      </div>
    {/if}

    <footer class="remote-status-bar">
      {#if sudoMode}
        <span class="root-pill">{i18n.t('sftp.rootBadge')}</span>
      {/if}
      {#if !embedded}
        <span class="truncate min-w-0" title={lastDownloadPath ?? defaultDownloadDir ?? ''}>
          {#if lastDownloadPath}
            {i18n.t('sftp.downloadDir', { path: lastDownloadPath })}
          {:else if defaultDownloadDir}
            {i18n.t('sftp.defaultDownloadDir', { path: defaultDownloadDir })}
          {:else}
            {i18n.t('sftp.downloadDirUnset')}
          {/if}
        </span>
        <button
          type="button"
          class="shrink-0 text-[var(--color-accent)] hover:underline"
          onclick={() => { void chooseDownloadDir(); }}
        >
          {i18n.t('sftp.pickDownloadDir')}
        </button>
      {/if}
      <span class="ml-auto shrink-0">
        {i18n.t('sftp.selectedCount', { selected: selectedVisibleCount, total: visibleEntries.length })}
        {#if filterQuery && visibleEntries.length !== entries.length}
          {i18n.t('sftp.filteredSuffix', { visible: visibleEntries.length, total: entries.length })}
        {/if}
      </span>
    </footer>

    {#if showLocalPane && sharedTasks.length > 0}
      <Splitter axis="y" value={transferPanelHeightPx} min={120} max={500} sign={-1} label={i18n.t('sftp.resizeTransferPanel')} onChange={h=>{transferPanelHeightPx=h;}} onEnd={()=>onTransferPanelHeightChange?.(transferPanelHeightPx)} />
      <SftpTransferQueue
        variant="compact"
        queueView="active"
        tasks={transferQueueItems}
        selectedIds={selectedTransferIds}
        maxHeight="{transferPanelHeightPx}px"
        onSelectAll={selectAllTransfers}
        onInvertSelection={invertTransferSelection}
        onClearSelection={clearTransferSelection}
        onSetSelection={(ids) => { selectedTransferIds = ids; }}
        onPauseSelected={pauseSelectedTransfers}
        onResumeSelected={resumeSelectedTransfers}
        onCancelSelected={cancelSelectedTransfers}
        onRetrySelected={retrySelectedTransfers}
        onRemoveSelected={removeSelectedTransfers}
        onCancelAll={() => { for (const task of sharedTasks) fileService.queue.cancel(task.id); }}
        onClearFinished={() => fileService.queue.clearFinished()}
        onClearAll={() => { for (const task of sharedTasks) fileService.queue.cancel(task.id); fileService.queue.clearFinished(); }}
        onToggleSelect={toggleTransferSelection}
        onPause={id => fileService.queue.pause(id)}
        onResume={id => fileService.queue.resume(id)}
        onRetry={id => { if (!fileService.queue.retry(id)) onError(fileMessage('interrupted')); }}
        onDelete={id => fileService.queue.remove([id])}
        onCancel={id => fileService.queue.cancel(id)}
        onOpenTransferCenter={onOpenTransferCenter}
      />
    {/if}
    </div>
  </div>
</div>

<SftpContextMenu
  open={remoteMenuOpen}
  x={remoteMenuX}
  y={remoteMenuY}
  items={remoteContextItems}
  onClose={closeRemoteMenu}
/>

{#if editOpen}
  <div class="fixed inset-0 z-[60] bg-black/50 grid place-items-center p-6" role="dialog" aria-modal="true" data-aerotab-modal="">
    <div class="bg-[var(--color-panel)] border border-[var(--color-border)] rounded-lg shadow-2xl w-full max-w-[720px] max-h-[80vh] flex flex-col">
      <header class="flex items-center gap-2 px-4 py-2 border-b border-[var(--color-border-soft)]">
        <span class="font-semibold text-[13px] truncate">{editName}</span>
        <button type="button" class="ml-auto p-1" onclick={() => { editOpen = false; }} aria-label={i18n.t('common.close')}>
          <X size={14} />
        </button>
      </header>
      <textarea
        class="flex-1 min-h-[320px] m-3 p-2 font-mono text-[14px] bg-[var(--color-bg-soft)] text-[var(--color-fg)] border border-[var(--color-border)] rounded resize-y"
        bind:value={editContent}
        spellcheck="false"
      ></textarea>
      <footer class="flex justify-end gap-2 px-4 py-2 border-t border-[var(--color-border-soft)]">
        <button type="button" class="btn-secondary text-[14px] px-3 py-1" onclick={() => { editOpen = false; }}>
          {i18n.t('common.cancel')}
        </button>
        <button
          type="button"
          class="btn-secondary text-[14px] px-3 py-1 text-[var(--color-accent)]"
          disabled={editSaving}
          onclick={() => { void saveTextEditor(); }}
        >
          {editSaving ? i18n.t('common.saving') : i18n.t('common.save')}
        </button>
      </footer>
    </div>
  </div>
{/if}

<style>
  .sftp-browser-surface { background: var(--color-bg-soft) !important; color: var(--color-fg); isolation: isolate; font-size: var(--text-compact); line-height: 1.4; container-type: inline-size; }
  .sftp-browser-surface > header { background: var(--color-surface-raised); gap: 6px; }
  .sftp-browser-surface > header button { min-height: 30px; font-size: var(--text-compact); }
  .sftp-list-error { min-width: 0; min-height: 0; max-height: 30%; flex-shrink: 0; align-items: flex-start; overflow-y: auto; overflow-wrap: anywhere; }
  .sftp-browser-surface .shell-section-title { display: flex; align-items: center; min-height: 32px; font-weight: 600; font-size: var(--text-meta); letter-spacing: 0; background: var(--color-surface-raised); }
  .remote-table { table-layout: fixed; border-collapse: collapse; }
  .remote-table-head { z-index: 2; background: var(--color-surface-raised); border-bottom: 1px solid var(--color-border-soft); }
  .remote-table th { padding: 0; font-size: var(--text-meta); font-weight: 500; color: var(--color-fg-muted); }
  .sort-btn { width: 100%; display: flex; align-items: center; gap: 4px; padding: 5px 8px; background: transparent; border: none; color: inherit; font: inherit; cursor: pointer; text-align: left; }
  .sort-btn:hover { color: var(--color-fg); background: var(--color-surface-hover); }
  .remote-table td { padding: 5px 8px; font-size: var(--text-compact); border-bottom: 1px solid color-mix(in oklab, var(--color-border-soft) 45%, transparent); }
  .remote-table td:first-child button { min-width: 0; max-width: 100%; }
  .meta-cell { font-size: var(--text-meta); color: var(--color-fg-muted); font-variant-numeric: tabular-nums; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .remote-row { cursor: default; }
  .remote-row:hover { background: var(--color-surface-hover); }
  .remote-row.selected-row { background: color-mix(in srgb, var(--color-accent) 20%, var(--color-panel-2)); }
  .remote-row.focused { box-shadow: inset 2px 0 0 var(--color-accent); }
  .sftp-marquee-box { position: absolute; z-index: 5; pointer-events: none; border: 1px solid var(--color-accent); background: color-mix(in oklab, var(--color-accent) 18%, transparent); border-radius: 2px; }
  .remote-status-bar { display: flex; align-items: center; gap: 8px; min-height: 24px; padding: 2px 10px; border-top: 1px solid var(--color-border-soft); background: var(--color-panel); color: var(--color-fg-muted); font-size: var(--text-meta); font-variant-numeric: tabular-nums; flex-shrink: 0; }
  .root-pill { padding: 0 6px; border-radius: var(--radius-xs); background: var(--color-danger-soft); color: var(--color-danger); font-weight: 600; font-size: 11px; text-transform: uppercase; }
  .sftp-browser-surface button:focus-visible { outline: 2px solid var(--color-focus-ring); outline-offset: -2px; }
  @container (max-width: 760px) {
    .col-owner { display: none; }
  }
  @container (max-width: 620px) {
    .col-attrs { display: none; }
  }
  @container (max-width: 480px) {
    .col-modified { display: none; }
  }
</style>
