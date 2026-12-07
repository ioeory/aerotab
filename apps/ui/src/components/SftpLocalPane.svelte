<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import {
    Archive,
    Clipboard,
    Folder,
    FileText,
    FilePlus,
    FolderPlus,
    Pencil,
    Terminal,
    Trash2,
    Copy,
    SquareTerminal,
    ChevronUp,
    ChevronDown,
    Upload,
  } from '@lucide/svelte';
  import type { LocalEntry } from '../lib/types';
  import type { RpcClient } from '../lib/rpc';
  import { i18n } from '../lib/i18n.svelte';
  import { formatBytes } from '../lib/formatBytes';
  import { tauriInvoke } from '../lib/rpc';
  import { appConfirm, appPrompt } from '../lib/confirm.svelte';
  import { isEditableTarget } from '../lib/hotkeys';
  import { getWebCapabilities, isDesktopRuntime } from '../lib/webCapabilities';
  import { getFileTransferService } from '../lib/fileTransferService';
  import { sftpClipboard } from '../lib/sftpClipboard.svelte';
  import { sftpSettings } from '../lib/sftpSettings.svelte';
  import { buildExternalOpenMenuItems, pasteClipboardItems } from '../lib/sftpActions';
  import { createMarqueeDragController, type MarqueeOverlayBox } from '../lib/sftpSelection';
  import {
    formatFileDate,
    isArchiveFilename,
    isScriptFilename,
    sortFileEntries,
    filterFileEntries,
    validateEntryName,
    type FileSortKey,
    type FileSortState,
  } from '../lib/sftpFormatting';
  import {
    DRIVES_ROOT,
    SFTP_DRAG_LOCAL,
    joinLocalPath,
    localBreadcrumbs,
    setSftpDragData,
    type LocalDragPayload,
  } from '../lib/sftpLocal';
  import SftpPaneToolbar from './SftpPaneToolbar.svelte';
  import SftpContextMenu, { type SftpMenuItem } from './SftpContextMenu.svelte';

  export interface OppositeRemoteTarget {
    sessionId: string;
    profileId?: string;
    cwd: string;
    label?: string;
  }

  interface Props {
    rpc?: RpcClient;
    cwd: string;
    entries: LocalEntry[];
    loading: boolean;
    listError: string | null;
    embedded?: boolean;
    canBack?: boolean;
    canForward?: boolean;
    recentPaths?: string[];
    pinnedPaths?: string[];
    pinned?: boolean;
    oppositeRemote?: OppositeRemoteTarget | null;
    onBack?: () => void;
    onForward?: () => void;
    onTogglePin?: () => void;
    onRefresh: () => void;
    onNavigate: (path: string) => void;
    onGoUp: () => void;
    onOpenInNewTab?: (path: string) => void;
    onOpenInTerminal?: (cwd: string) => void;
    onDropRemote: (e: DragEvent) => void;
    onDropFiles: (e: DragEvent) => void;
    onDragOverPane: (e: DragEvent) => void;
    onError?: (msg: string) => void;
  }

  let {
    rpc,
    cwd,
    entries,
    loading,
    listError,
    embedded = false,
    canBack = false,
    canForward = false,
    recentPaths = [],
    pinnedPaths = [],
    pinned = false,
    oppositeRemote = null,
    onBack,
    onForward,
    onTogglePin,
    onRefresh,
    onNavigate,
    onGoUp,
    onOpenInNewTab,
    onOpenInTerminal,
    onDropRemote,
    onDropFiles,
    onDragOverPane,
    onError,
  }: Props = $props();

  let paneEl = $state<HTMLElement | null>(null);
  let scrollEl = $state<HTMLElement | null>(null);
  let marqueeBox = $state<MarqueeOverlayBox | null>(null);
  let toolbarRef = $state<{ startPathEdit: () => Promise<void>; focusFilter: () => Promise<void> } | null>(null);
  let selectedNames = $state<Set<string>>(new Set());
  let focusedName = $state<string | null>(null);
  let lastSelectedName = $state<string | null>(null);
  let filterOpen = $state(false);
  let filterQuery = $state('');
  let sortState = $state<FileSortState>({ key: 'name', dir: 'asc' });

  let menuEntry = $state<LocalEntry | null>(null);
  let menuOpen = $state(false);
  let menuX = $state(0);
  let menuY = $state(0);
  let lastActionPosition = $state<{ x: number; y: number } | null>(null);

  const crumbs = $derived(localBreadcrumbs(cwd));
  const visibleEntries = $derived(sortFileEntries(filterFileEntries(entries, filterQuery), sortState));
  const selectedEntries = $derived(visibleEntries.filter((entry) => selectedNames.has(entry.name)));
  const desktopRuntime = $derived(isDesktopRuntime());
  const canOpenTerminal = $derived(
    Boolean(onOpenInTerminal)
      && cwd !== DRIVES_ROOT
      && (desktopRuntime || getWebCapabilities().localShell),
  );
  const canCreateHere = $derived(desktopRuntime && cwd !== DRIVES_ROOT);

  $effect(() => {
    const valid = new Set(entries.map((entry) => entry.name));
    const next = new Set([...selectedNames].filter((name) => valid.has(name)));
    if (next.size !== selectedNames.size) selectedNames = next;
    if (focusedName && !valid.has(focusedName)) focusedName = entries[0]?.name ?? null;
  });

  const marquee = createMarqueeDragController({
    getContainer: () => scrollEl,
    rowSelector: 'tr[data-local-row]',
    getRowName: (row) => row.dataset.localRow,
    getSelected: () => selectedNames,
    onSelection: (next, lastHit) => {
      selectedNames = next;
      focusedName = lastHit;
      lastSelectedName = lastHit;
    },
    onBoxChange: (box) => { marqueeBox = box; },
  });

  onMount(() => {
    if (rpc) void sftpSettings.ensureLoaded(rpc);
    else void sftpSettings.ensureEditorsDetected();
  });

  onDestroy(() => {
    marquee.destroy();
  });

  function formatSize(n: number): string {
    return formatBytes(n);
  }

  function fullPath(entry: LocalEntry): string {
    return joinLocalPath(cwd, entry.name);
  }

  function dragPayload(entry: LocalEntry, path: string): LocalDragPayload {
    const selected = selectedEntries;
    if (selected.length > 1 && selectedNames.has(entry.name)) {
      const items = selected
        .filter((e) => e.kind === 'file' || e.kind === 'dir')
        .map((e) => ({ path: fullPath(e), name: e.name, kind: e.kind, size: e.size }));
      return { path, name: entry.name, kind: entry.kind, size: entry.size, items };
    }
    return { path, name: entry.name, kind: entry.kind, size: entry.size };
  }

  function onDragStartLocal(e: DragEvent, entry: LocalEntry, path: string) {
    if (!selectedNames.has(entry.name)) selectEntry(entry);
    setSftpDragData(e.dataTransfer, SFTP_DRAG_LOCAL, JSON.stringify(dragPayload(entry, path)));
  }

  async function openWithDefault(path: string) {
    try {
      await tauriInvoke('local_open_path', { path });
    } catch (err) {
      reportError('open', err);
    }
  }

  async function openWithSystemDialog(path: string) {
    try {
      await tauriInvoke('local_open_with', { path });
    } catch (err) {
      reportError('open with', err);
    }
  }

  async function openInEditorPath(path: string, command?: string) {
    const cmd = command ?? sftpSettings.resolvePreferredEditor()?.command;
    if (!cmd) {
      onError?.(i18n.t('sftp.configureEditorHint'));
      return;
    }
    try {
      await tauriInvoke('local_launch_editor', { command: cmd, path });
    } catch (err) {
      reportError('editor', err);
    }
  }

  function uploadLocalEntries(targets: LocalEntry[]) {
    if (!rpc || !oppositeRemote?.sessionId) {
      onError?.(i18n.t('sftp.noOppositeRemote'));
      return;
    }
    const queue = getFileTransferService(rpc).queue;
    const remoteBase = oppositeRemote.cwd.replace(/\/$/, '') || '';
    for (const entry of targets) {
      if (entry.kind !== 'file' && entry.kind !== 'dir') continue;
      const destPath = `${remoteBase}/${entry.name}`.replace(/^\/\//, '/');
      queue.enqueue({
        name: entry.name,
        source: { kind: 'local', path: fullPath(entry), label: i18n.t('sftp.localPane') },
        destination: {
          kind: 'remote',
          sessionId: oppositeRemote.sessionId,
          profileId: oppositeRemote.profileId,
          path: destPath,
          label: oppositeRemote.label ?? i18n.t('sftp.remotePane'),
        },
        entryKind: entry.kind === 'dir' ? 'Dir' : 'File',
        size: entry.size,
      });
    }
  }

  function copySelectedToClipboard(items = selectedEntries) {
    if (items.length === 0 || cwd === DRIVES_ROOT) return;
    sftpClipboard.copy({
      endpoint: 'local',
      baseDir: cwd,
      label: i18n.t('sftp.localPane'),
      items: items
        .filter((e) => e.kind === 'file' || e.kind === 'dir')
        .map((e) => ({
          path: fullPath(e),
          name: e.name,
          kind: e.kind === 'dir' ? 'Dir' : 'File',
          size: e.size,
        })),
    });
  }

  async function pasteClipboardHere() {
    if (!rpc || !sftpClipboard.payload || cwd === DRIVES_ROOT) return;
    try {
      await pasteClipboardItems({
        clipboard: sftpClipboard.payload,
        destination: { kind: 'local', dir: cwd },
        rpc,
        queue: getFileTransferService(rpc).queue,
        onLocalRefresh: onRefresh,
      });
    } catch (err) {
      reportError('paste', err);
    }
  }

  async function compressLocalEntries(targets: LocalEntry[], format: 'tar_gz' | 'zip') {
    if (targets.length === 0 || cwd === DRIVES_ROOT) return;
    const ext = format === 'zip' ? '.zip' : '.tar.gz';
    const baseName = targets.length === 1 ? `${targets[0]!.name}${ext}` : `archive${ext}`;
    const name = await appPrompt(i18n.t('sftp.compressPrompt'), {
      defaultValue: baseName,
      position: focusedDialogPosition(),
    });
    if (!name || validateEntryName(name)) {
      if (name !== null) onError?.(i18n.t('sftp.invalidName'));
      return;
    }
    try {
      await tauriInvoke('local_compress', {
        baseDir: cwd,
        names: targets.map((t) => t.name),
        archivePath: joinLocalPath(cwd, name.trim()),
        format,
      });
      onRefresh();
    } catch (err) {
      reportError('compress', err);
    }
  }

  async function extractLocalArchive(entry: LocalEntry) {
    if (cwd === DRIVES_ROOT) return;
    try {
      await tauriInvoke('local_extract', {
        archivePath: fullPath(entry),
        destDir: cwd,
      });
      onRefresh();
    } catch (err) {
      reportError('extract', err);
    }
  }

  function handleLocalDoubleClick(entry: LocalEntry, ev: MouseEvent) {
    focusPane();
    rememberActionPosition(ev);
    if (entry.kind === 'dir') {
      onNavigate(fullPath(entry));
      return;
    }
    const action = sftpSettings.interaction.localDoubleClick;
    if (action === 'none') return;
    if (action === 'openDefault') {
      void openWithDefault(fullPath(entry));
      return;
    }
    if (action === 'openEditor') {
      void openInEditorPath(fullPath(entry));
      return;
    }
    uploadLocalEntries([entry]);
  }

  function closeMenu() {
    menuEntry = null;
    menuOpen = false;
  }

  function reportError(prefix: string, err: unknown) {
    onError?.(`${prefix}: ${(err as Error).message}`);
  }

  function focusPane() {
    paneEl?.focus({ preventScroll: true });
  }

  function rememberActionPosition(ev?: MouseEvent) {
    if (ev) lastActionPosition = { x: ev.clientX, y: ev.clientY };
  }

  function selectEntry(entry: LocalEntry, ev?: MouseEvent) {
    if (marquee.consumeSuppressClick()) return;
    focusPane();
    rememberActionPosition(ev);
    focusedName = entry.name;
    if (ev?.shiftKey && lastSelectedName) {
      const start = visibleEntries.findIndex((candidate) => candidate.name === lastSelectedName);
      const end = visibleEntries.findIndex((candidate) => candidate.name === entry.name);
      if (start >= 0 && end >= 0) {
        const [from, to] = start < end ? [start, end] : [end, start];
        selectedNames = new Set(visibleEntries.slice(from, to + 1).map((candidate) => candidate.name));
        return;
      }
    }
    if (ev?.ctrlKey || ev?.metaKey) {
      const next = new Set(selectedNames);
      if (next.has(entry.name)) next.delete(entry.name);
      else next.add(entry.name);
      selectedNames = next;
      lastSelectedName = entry.name;
      return;
    }
    selectedNames = new Set([entry.name]);
    lastSelectedName = entry.name;
  }

  function selectAll() {
    focusPane();
    selectedNames = new Set(visibleEntries.map((entry) => entry.name));
    focusedName = visibleEntries[0]?.name ?? null;
    lastSelectedName = focusedName;
  }

  function focusRelative(delta: number) {
    focusPane();
    if (visibleEntries.length === 0) return;
    const current = Math.max(0, visibleEntries.findIndex((entry) => entry.name === focusedName));
    const next = Math.max(0, Math.min(visibleEntries.length - 1, current + delta));
    const entry = visibleEntries[next];
    if (!entry) return;
    focusedName = entry.name;
    selectedNames = new Set([entry.name]);
    lastSelectedName = entry.name;
  }

  function focusedDialogPosition(): { x: number; y: number } | undefined {
    if (menuOpen) return { x: menuX, y: menuY };
    if (lastActionPosition) return lastActionPosition;
    const row = paneEl?.querySelector<HTMLElement>('.local-row.focused');
    if (row) {
      const rect = row.getBoundingClientRect();
      return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + rect.height / 2) };
    }
    const rect = paneEl?.getBoundingClientRect();
    if (rect === undefined) return undefined;
    return { x: Math.round(rect.left + rect.width / 2), y: Math.round(rect.top + Math.min(rect.height / 2, 280)) };
  }

  function openMenu(entry: LocalEntry, ev: MouseEvent) {
    ev.preventDefault();
    ev.stopPropagation();
    focusPane();
    rememberActionPosition(ev);
    if (!selectedNames.has(entry.name)) {
      selectedNames = new Set([entry.name]);
      lastSelectedName = entry.name;
    }
    focusedName = entry.name;
    menuEntry = entry;
    menuX = ev.clientX;
    menuY = ev.clientY;
    lastActionPosition = { x: menuX, y: menuY };
    menuOpen = true;
  }

  function openPaneMenu(ev: MouseEvent) {
    ev.preventDefault();
    focusPane();
    rememberActionPosition(ev);
    menuEntry = null;
    focusedName = null;
    lastSelectedName = null;
    selectedNames = new Set();
    menuX = ev.clientX;
    menuY = ev.clientY;
    lastActionPosition = { x: menuX, y: menuY };
    menuOpen = true;
  }

  async function renameEntry(entry = visibleEntries.find((candidate) => candidate.name === focusedName)) {
    focusPane();
    closeMenu();
    if (!entry || loading || cwd === DRIVES_ROOT) return;
    const nextName = await appPrompt(i18n.t('sftp.renamePrompt'), { defaultValue: entry.name, position: focusedDialogPosition() });
    if (nextName === null) return;
    const errReason = validateEntryName(nextName);
    if (errReason) {
      onError?.(i18n.t('sftp.invalidName'));
      return;
    }
    const trimmed = nextName.trim();
    if (trimmed === entry.name) return;
    try {
      await tauriInvoke<void>('local_rename', { from: fullPath(entry), to: joinLocalPath(cwd, trimmed) });
      onRefresh();
    } catch (err) {
      reportError('rename', err);
    }
  }

  async function deleteEntries(items = selectedEntries) {
    focusPane();
    closeMenu();
    if (items.length === 0 || loading || cwd === DRIVES_ROOT) return;
    const label = items.length === 1 ? items[0]?.name ?? '' : i18n.t('sftp.deleteManyLabel', { count: items.length });
    const confirmed = await appConfirm(i18n.t('sftp.deleteConfirm', { name: label }), {
      danger: true,
      confirmLabel: i18n.t('common.delete'),
      position: focusedDialogPosition(),
    });
    if (!confirmed) return;
    try {
      for (const entry of items) {
        await tauriInvoke<boolean>('local_remove', { path: fullPath(entry), recursive: entry.kind === 'dir' });
      }
      selectedNames = new Set();
      focusedName = null;
      onRefresh();
    } catch (err) {
      reportError('delete', err);
    }
  }

  async function mkdirHere() {
    focusPane();
    closeMenu();
    if (loading || !canCreateHere) return;
    const name = await appPrompt(i18n.t('sftp.mkdirPrompt'), { position: focusedDialogPosition() });
    if (name === null) return;
    if (validateEntryName(name)) {
      onError?.(i18n.t('sftp.invalidName'));
      return;
    }
    try {
      await tauriInvoke<void>('local_mkdir', { path: joinLocalPath(cwd, name.trim()) });
      onRefresh();
    } catch (err) {
      reportError('mkdir', err);
    }
  }

  async function createFileHere() {
    focusPane();
    closeMenu();
    if (loading || !canCreateHere) return;
    const name = await appPrompt(i18n.t('sftp.newFilePrompt'), { position: focusedDialogPosition() });
    if (name === null) return;
    if (validateEntryName(name)) {
      onError?.(i18n.t('sftp.invalidName'));
      return;
    }
    try {
      await tauriInvoke<void>('local_create_file', { path: joinLocalPath(cwd, name.trim()) });
      onRefresh();
    } catch (err) {
      reportError('create file', err);
    }
  }

  async function copyLocation(entry: LocalEntry | null, part: 'full' | 'name') {
    const text = entry
      ? (part === 'full' ? fullPath(entry) : entry.name)
      : (part === 'full' ? cwd : (cwd.split(/[/\\]/).filter(Boolean).pop() ?? cwd));
    try {
      await navigator.clipboard.writeText(text);
    } catch (err) {
      reportError('copy', err);
    }
  }

  function openInTerminalFor(entry?: LocalEntry | null) {
    if (!canOpenTerminal || !onOpenInTerminal) return;
    const targetDir = entry?.kind === 'dir' ? fullPath(entry) : cwd;
    if (targetDir === DRIVES_ROOT) return;
    onOpenInTerminal(targetDir);
  }

  function openFocused() {
    const entry = visibleEntries.find((candidate) => candidate.name === focusedName);
    if (entry?.kind === 'dir') onNavigate(fullPath(entry));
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

  function onKeydown(e: KeyboardEvent) {
    if (isEditableTarget(e.target)) return;

    if (e.key === 'F5') {
      e.preventDefault();
      e.stopPropagation();
      onRefresh();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'l') {
      e.preventDefault();
      e.stopPropagation();
      void toolbarRef?.startPathEdit();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'f') {
      e.preventDefault();
      e.stopPropagation();
      void toolbarRef?.focusFilter();
      return;
    }
    if (e.altKey && !e.ctrlKey && e.key === 'ArrowLeft') {
      e.preventDefault();
      e.stopPropagation();
      onBack?.();
      return;
    }
    if (e.altKey && !e.ctrlKey && e.key === 'ArrowRight') {
      e.preventDefault();
      e.stopPropagation();
      onForward?.();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 't') {
      if (canOpenTerminal) {
        e.preventDefault();
        e.stopPropagation();
        openInTerminalFor(visibleEntries.find((candidate) => candidate.name === focusedName));
      }
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.altKey && e.key.toLowerCase() === 'c') {
      e.preventDefault();
      e.stopPropagation();
      void copyLocation(visibleEntries.find((candidate) => candidate.name === focusedName) ?? null, 'full');
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && e.key.toLowerCase() === 'c') {
      e.preventDefault();
      e.stopPropagation();
      void copyLocation(visibleEntries.find((candidate) => candidate.name === focusedName) ?? null, 'name');
      return;
    }
    if (loading) return;
    if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
      const targetEntry = visibleEntries.find((candidate) => candidate.name === focusedName);
      if (targetEntry) {
        e.preventDefault();
        e.stopPropagation();
        void openInEditorPath(fullPath(targetEntry));
      }
      return;
    }
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'c') {
      const targets = selectedEntries.length > 0 ? selectedEntries : visibleEntries.filter((c) => c.name === focusedName);
      if (targets.length > 0) {
        e.preventDefault();
        e.stopPropagation();
        copySelectedToClipboard(targets);
      }
      return;
    }
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'v') {
      if (sftpClipboard.payload) {
        e.preventDefault();
        e.stopPropagation();
        void pasteClipboardHere();
      }
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'a') {
      e.preventDefault();
      e.stopPropagation();
      selectAll();
      return;
    }
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      focusRelative(1);
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      focusRelative(-1);
      return;
    }
    if (e.key === 'Enter') {
      const targetEl = e.target instanceof Element ? e.target : null;
      if (targetEl?.closest('button, a, summary') && !targetEl.closest('tr.local-row')) {
        return;
      }
    }
    if (e.key === 'Enter' && e.shiftKey) {
      const focused = visibleEntries.find((candidate) => candidate.name === focusedName);
      if (focused?.kind === 'dir' && onOpenInNewTab) {
        e.preventDefault();
        e.stopPropagation();
        onOpenInNewTab(fullPath(focused));
      }
      return;
    }
    if (e.key === 'Enter') {
      e.preventDefault();
      openFocused();
      return;
    }
    if (e.key === 'F2') {
      e.preventDefault();
      e.stopPropagation();
      void renameEntry();
      return;
    }
    if (e.key === 'Delete') {
      e.preventDefault();
      e.stopPropagation();
      void deleteEntries();
    }
  }

  const contextMenuItems = $derived.by((): SftpMenuItem[] => {
    const entry = menuEntry;
    const targets = entry
      ? (selectedEntries.length > 1 && selectedNames.has(entry.name) ? selectedEntries : [entry])
      : [];
    const list: SftpMenuItem[] = [];
    const preferredEditor = sftpSettings.resolvePreferredEditor();
    const vscodeEditor = sftpSettings.resolveVsCodeEditor();

    if (entry) {
      if (targets.length === 1 && entry.kind === 'dir') {
        list.push({
          kind: 'action',
          id: 'ctx-open',
          label: i18n.t('sftp.contextOpen'),
          icon: Folder,
          shortcut: '↵',
          onSelect: () => onNavigate(fullPath(entry)),
        });
        if (onOpenInNewTab) {
          list.push({
            kind: 'action',
            id: 'ctx-new-tab',
            label: i18n.t('sftp.openInNewTab'),
            icon: Folder,
            shortcut: 'Shift+↵',
            onSelect: () => onOpenInNewTab?.(fullPath(entry)),
          });
        }
      }

      if (oppositeRemote && cwd !== DRIVES_ROOT) {
        list.push({
          kind: 'action',
          id: 'ctx-upload',
          label: targets.length > 1
            ? i18n.t('sftp.contextUploadSelected', { count: targets.length })
            : i18n.t('sftp.contextUpload'),
          icon: Upload,
          onSelect: () => uploadLocalEntries(targets),
        });
      }

      if (targets.length === 1 && desktopRuntime && cwd !== DRIVES_ROOT) {
        list.push(
          ...buildExternalOpenMenuItems({
            idPrefix: 'ctx-local',
            defaultShortcut: entry.kind === 'file' ? '↵' : undefined,
            preferredEditor,
            vscodeEditor,
            isDir: entry.kind === 'dir',
            onOpenDefault: () => { void openWithDefault(fullPath(entry)); },
            onOpenWith: () => { void openWithSystemDialog(fullPath(entry)); },
            onEditWithPreferred: () => { void openInEditorPath(fullPath(entry)); },
            onOpenInVsCodeFile: vscodeEditor
              ? () => { void openInEditorPath(fullPath(entry), vscodeEditor.command); }
              : undefined,
            onOpenInVsCodeFolder: vscodeEditor
              ? () => { void openInEditorPath(entry.kind === 'dir' ? fullPath(entry) : cwd, vscodeEditor.command); }
              : undefined,
          }),
        );
      }

      if (list.length > 0) list.push({ kind: 'separator', id: 'ctx-sep-clip' });
      if (cwd !== DRIVES_ROOT) {
        list.push({
          kind: 'action',
          id: 'ctx-copy-files',
          label: i18n.t('sftp.contextCopy'),
          icon: Copy,
          shortcut: 'Ctrl+C',
          onSelect: () => copySelectedToClipboard(targets),
        });
      }
      const targetFull = fullPath(entry);
      list.push({
        kind: 'submenu',
        id: 'ctx-copy-loc',
        label: i18n.t('sftp.copyLocation'),
        icon: Copy,
        items: [
          {
            kind: 'action',
            id: 'ctx-copy-full',
            label: targetFull,
            shortcut: 'Ctrl+Alt+C',
            onSelect: () => { void copyLocation(entry, 'full'); },
          },
          {
            kind: 'action',
            id: 'ctx-copy-name',
            label: entry.name,
            shortcut: 'Ctrl+Shift+C',
            onSelect: () => { void copyLocation(entry, 'name'); },
          },
        ],
      });
      if (sftpClipboard.payload && cwd !== DRIVES_ROOT && rpc) {
        list.push({
          kind: 'action',
          id: 'ctx-paste-files',
          label: i18n.t('sftp.contextPaste'),
          icon: Clipboard,
          shortcut: 'Ctrl+V',
          onSelect: () => { void pasteClipboardHere(); },
        });
      }

      if (desktopRuntime && cwd !== DRIVES_ROOT) {
        list.push({ kind: 'separator', id: 'ctx-sep-ops' });
        list.push({
          kind: 'submenu',
          id: 'ctx-compress',
          label: i18n.t('sftp.compressMenu'),
          icon: Archive,
          items: [
            {
              kind: 'action',
              id: 'ctx-compress-targz',
              label: i18n.t('sftp.compressTarGz'),
              onSelect: () => { void compressLocalEntries(targets, 'tar_gz'); },
            },
            {
              kind: 'action',
              id: 'ctx-compress-zip',
              label: i18n.t('sftp.compressZip'),
              onSelect: () => { void compressLocalEntries(targets, 'zip'); },
            },
          ],
        });
        if (targets.length === 1 && entry.kind === 'file' && isArchiveFilename(entry.name)) {
          list.push({
            kind: 'action',
            id: 'ctx-extract',
            label: i18n.t('sftp.extractHere'),
            icon: Archive,
            onSelect: () => { void extractLocalArchive(entry); },
          });
        }
      }
    } else if (sftpClipboard.payload && cwd !== DRIVES_ROOT && rpc) {
      list.push({
        kind: 'action',
        id: 'ctx-paste-files',
        label: i18n.t('sftp.contextPaste'),
        icon: Clipboard,
        shortcut: 'Ctrl+V',
        onSelect: () => { void pasteClipboardHere(); },
      });
    }

    if (canCreateHere) {
      list.push({
        kind: 'submenu',
        id: 'ctx-new',
        label: i18n.t('sftp.newMenu'),
        icon: FolderPlus,
        items: [
          {
            kind: 'action',
            id: 'ctx-new-file',
            label: i18n.t('sftp.newFile'),
            icon: FilePlus,
            onSelect: () => { void createFileHere(); },
          },
          {
            kind: 'action',
            id: 'ctx-new-folder',
            label: i18n.t('sftp.newFolder'),
            icon: FolderPlus,
            onSelect: () => { void mkdirHere(); },
          },
        ],
      });
    }

    if (canOpenTerminal) {
      const showRunScript = entry && entry.kind === 'file' && isScriptFilename(entry.name);
      list.push({
        kind: 'action',
        id: 'ctx-terminal',
        label: showRunScript ? i18n.t('sftp.runScriptInTerminal') : i18n.t('sftp.openInTerminal'),
        icon: showRunScript ? Terminal : SquareTerminal,
        shortcut: 'Ctrl+T',
        onSelect: () => openInTerminalFor(entry),
      });
    }

    if (entry && cwd !== DRIVES_ROOT) {
      list.push({ kind: 'separator', id: 'ctx-sep-2' });
      if (targets.length === 1) {
        list.push({
          kind: 'action',
          id: 'ctx-rename',
          label: i18n.t('sftp.contextRename'),
          icon: Pencil,
          shortcut: 'F2',
          onSelect: () => { void renameEntry(entry); },
        });
      }
      list.push({
        kind: 'action',
        id: 'ctx-delete',
        label: targets.length > 1
          ? i18n.t('sftp.contextDeleteSelected', { count: targets.length })
          : i18n.t('sftp.contextDelete'),
        icon: Trash2,
        shortcut: 'Delete',
        danger: true,
        onSelect: () => { void deleteEntries(targets); },
      });
    }
    return list;
  });
</script>

<div
  bind:this={paneEl}
  data-aerotab-sftp-pane=""
  class="local-pane-shell flex flex-col min-w-0 min-h-0 h-full outline-none"
  role="listbox"
  tabindex="0"
  aria-label={i18n.t('sftp.localPane')}
  onkeydown={onKeydown}
  ondragover={onDragOverPane}
  ondrop={(e) => {
    if (e.dataTransfer?.types.includes(SFTP_DRAG_LOCAL)) return;
    onDropRemote(e);
    onDropFiles(e);
  }}
  oncontextmenu={(e) => { openPaneMenu(e); }}
>
  {#if !embedded}
    <div class="local-pane-title px-2 py-1 shell-section-title border-b border-[var(--color-border-soft)]">
      {i18n.t('sftp.localPane')}
    </div>
  {/if}

  <SftpPaneToolbar
    bind:this={toolbarRef}
    {cwd}
    displayPath={cwd === DRIVES_ROOT ? 'This PC' : cwd}
    breadcrumbs={crumbs}
    {canBack}
    {canForward}
    {loading}
    {pinned}
    {pinnedPaths}
    {recentPaths}
    {filterOpen}
    {filterQuery}
    isRemote={false}
    {canOpenTerminal}
    canOpenNewTab={Boolean(onOpenInNewTab) && cwd !== DRIVES_ROOT}
    canCreateFile={canCreateHere}
    onBack={() => onBack?.()}
    onForward={() => onForward?.()}
    {onGoUp}
    {onNavigate}
    {onRefresh}
    {onTogglePin}
    onToggleFilter={() => {
      filterOpen = !filterOpen;
      if (!filterOpen) filterQuery = '';
    }}
    onFilterChange={(q) => { filterQuery = q; }}
    onOpenTerminal={() => openInTerminalFor(null)}
    onOpenNewTab={() => onOpenInNewTab?.(cwd)}
    onCopyFullPath={() => { void copyLocation(null, 'full'); }}
    onCopyName={() => { void copyLocation(null, 'name'); }}
    onNewFile={() => { void createFileHere(); }}
    onNewDir={() => { void mkdirHere(); }}
  />

  {#if listError}
    <div role="alert" class="mx-2 mt-1 px-2 py-2 text-[13px] text-[var(--color-danger)] break-words">{listError}</div>
  {/if}

  <div
    bind:this={scrollEl}
    role="presentation"
    class="local-table-scroll relative flex-1 min-h-0 overflow-y-auto select-none {loading && entries.length > 0 ? 'pointer-events-none opacity-70' : ''}"
    onmousedown={marquee.onMouseDown}
  >
    {#if loading && entries.length === 0 && !listError}
      <div class="px-3 py-4 text-[13px] text-[var(--color-fg-muted)]">{i18n.t('common.loading')}</div>
    {:else if visibleEntries.length === 0 && !listError}
      <div class="px-3 py-4 text-[13px] text-[var(--color-fg-muted)] italic">{i18n.t('sftp.emptyDirectory')}</div>
    {:else}
      <table class="local-table w-full">
        <thead class="sticky top-0 local-table-head">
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
            <th class="text-right w-[86px]" aria-sort={ariaSort('size')}>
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
          ondragover={onDragOverPane}
          ondrop={(e) => {
            e.stopPropagation();
            if (e.dataTransfer?.types.includes(SFTP_DRAG_LOCAL)) return;
            onDropRemote(e);
            onDropFiles(e);
          }}
        >
          {#each visibleEntries as e (e.name)}
            {@const path = fullPath(e)}
            {@const selected = selectedNames.has(e.name)}
            {@const focused = focusedName === e.name}
            <tr
              data-local-row={e.name}
              role="option"
              aria-selected={selected}
              class="local-row {selected ? 'selected' : ''} {focused ? 'focused' : ''}"
              oncontextmenu={(ev) => { openMenu(e, ev); }}
              onclick={(ev) => selectEntry(e, ev)}
              ondblclick={(ev) => { handleLocalDoubleClick(e, ev); }}
            >
              <td class="truncate">
                <div
                  role="presentation"
                  data-sftp-drag-handle=""
                  class="flex items-center gap-1.5 w-full text-left min-w-0"
                  draggable={e.kind === 'file' || e.kind === 'dir'}
                  ondragstart={(ev) => onDragStartLocal(ev, e, path)}
                >
                  {#if e.kind === 'dir'}
                    <Folder size={13} class="text-[var(--color-accent)] shrink-0" />
                  {:else}
                    <FileText size={13} class="text-[var(--color-fg-muted)] shrink-0" />
                  {/if}
                  <span class="truncate" title={e.name}>{e.name}</span>
                </div>
              </td>
              <td class="col-modified meta-cell">{formatFileDate(e.mtime)}</td>
              <td class="text-right meta-cell">
                {e.kind === 'file' ? formatSize(e.size) : ''}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
    {#if marqueeBox}
      <div
        class="sftp-marquee-box"
        style={`left:${marqueeBox.left}px;top:${marqueeBox.top}px;width:${marqueeBox.width}px;height:${marqueeBox.height}px;`}
      ></div>
    {/if}
  </div>

  <footer class="local-status-bar">
    <span>
      {i18n.t('sftp.selectedCount', { selected: selectedEntries.length, total: visibleEntries.length })}
      {#if filterQuery && visibleEntries.length !== entries.length}
        {i18n.t('sftp.filteredSuffix', { visible: visibleEntries.length, total: entries.length })}
      {/if}
    </span>
  </footer>
</div>

<SftpContextMenu
  open={menuOpen}
  x={menuX}
  y={menuY}
  items={contextMenuItems}
  onClose={closeMenu}
/>

<style>
  .local-pane-shell {
    font-size: var(--text-compact);
    line-height: 1.4;
    background: var(--color-bg-soft);
    container-type: inline-size;
  }
  .local-pane-title,
  .local-table-head {
    background: var(--color-surface-raised);
  }
  .local-pane-title {
    display: flex;
    align-items: center;
    min-height: 32px;
    font-size: var(--text-meta);
    font-weight: 600;
  }
  .local-table {
    table-layout: fixed;
    border-collapse: collapse;
  }
  .local-table-head {
    z-index: 2;
    border-bottom: 1px solid var(--color-border-soft);
  }
  .local-table th {
    padding: 0;
    font-weight: 500;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }
  .sort-btn {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 5px 8px;
    background: transparent;
    border: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
    text-align: left;
  }
  .sort-btn:hover {
    color: var(--color-fg);
    background: var(--color-surface-hover);
  }
  .local-table td {
    padding: 5px 8px;
    font-size: var(--text-compact);
    border-bottom: 1px solid color-mix(in oklab, var(--color-border-soft) 45%, transparent);
  }
  .meta-cell {
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .local-pane-shell button:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: -2px;
  }
  .local-row {
    cursor: default;
    color: var(--color-fg);
  }
  .local-row:hover {
    background: var(--color-surface-hover);
  }
  .local-row.selected {
    background: color-mix(in srgb, var(--color-accent) 20%, var(--color-panel-2));
  }
  .local-row.focused {
    box-shadow: inset 2px 0 0 var(--color-accent);
  }
  .sftp-marquee-box {
    position: absolute;
    z-index: 5;
    pointer-events: none;
    border: 1px solid var(--color-accent);
    background: color-mix(in oklab, var(--color-accent) 18%, transparent);
    border-radius: 2px;
  }
  .local-status-bar {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    min-height: 24px;
    padding: 2px 10px;
    border-top: 1px solid var(--color-border-soft);
    background: var(--color-panel);
    color: var(--color-fg-muted);
    font-size: var(--text-meta);
    font-variant-numeric: tabular-nums;
    flex-shrink: 0;
  }
  @container (max-width: 440px) {
    .col-modified {
      display: none;
    }
  }
</style>
