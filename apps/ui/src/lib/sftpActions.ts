import type { RpcClient } from './rpc';
import { tauriInvoke } from './rpc';
import type { TransferQueue } from './transferQueue';
import type { SftpClipboardPayload } from './sftpClipboard.svelte';
import { joinLocalPath } from './sftpLocal';
import type { DetectedEditor } from './sftpSettings.svelte';
import { i18n } from './i18n.svelte';
import type { SftpMenuItem } from '../components/SftpContextMenu.svelte';
import { BookOpen, ExternalLink, FileCode2, FolderOpen } from '@lucide/svelte';

export function buildExternalOpenMenuItems(opts: {
  idPrefix: string;
  defaultShortcut?: string;
  preferredEditor: DetectedEditor | null;
  vscodeEditor: DetectedEditor | null;
  isDir: boolean;
  onOpenDefault: () => void;
  onOpenWith: () => void;
  onEditWithPreferred: () => void;
  onOpenInVsCodeFile?: () => void;
  onOpenInVsCodeFolder?: () => void;
}): SftpMenuItem[] {
  const items: SftpMenuItem[] = [
    {
      kind: 'action',
      id: `${opts.idPrefix}-open-default`,
      label: i18n.t('sftp.openWithDefault'),
      icon: BookOpen,
      shortcut: opts.defaultShortcut,
      onSelect: opts.onOpenDefault,
    },
    {
      kind: 'action',
      id: `${opts.idPrefix}-open-with`,
      label: i18n.t('sftp.openWith'),
      icon: ExternalLink,
      onSelect: opts.onOpenWith,
    },
  ];

  items.push({
    kind: 'action',
    id: `${opts.idPrefix}-edit-preferred`,
    label: opts.preferredEditor
      ? i18n.t('sftp.editWith', { name: opts.preferredEditor.name })
      : i18n.t('sftp.editWithExternal'),
    icon: FileCode2,
    shortcut: 'Ctrl+↵',
    onSelect: opts.onEditWithPreferred,
  });

  if (opts.vscodeEditor && (opts.onOpenInVsCodeFile || opts.onOpenInVsCodeFolder)) {
    const sub: SftpMenuItem[] = [];
    if (!opts.isDir && opts.onOpenInVsCodeFile) {
      sub.push({
        kind: 'action',
        id: `${opts.idPrefix}-vscode-file`,
        label: i18n.t('sftp.openFileInEditor'),
        icon: FileCode2,
        onSelect: opts.onOpenInVsCodeFile,
      });
    }
    if (opts.onOpenInVsCodeFolder) {
      sub.push({
        kind: 'action',
        id: `${opts.idPrefix}-vscode-folder`,
        label: i18n.t('sftp.openFolderInEditor'),
        icon: FolderOpen,
        onSelect: opts.onOpenInVsCodeFolder,
      });
    }
    items.push({
      kind: 'submenu',
      id: `${opts.idPrefix}-vscode`,
      label: i18n.t('sftp.openInEditor', { name: opts.vscodeEditor.name }),
      icon: FileCode2,
      items: sub,
    });
  }

  return items;
}

export async function pasteClipboardItems(opts: {
  clipboard: SftpClipboardPayload;
  destination:
    | { kind: 'local'; dir: string }
    | { kind: 'remote'; dir: string; sessionId: string; profileId?: string; label?: string };
  rpc: RpcClient;
  queue: TransferQueue;
  onLocalRefresh?: () => void;
  onRemoteRefresh?: () => Promise<void> | void;
}): Promise<void> {
  const { clipboard, destination, rpc, queue } = opts;
  if (clipboard.items.length === 0) return;

  if (clipboard.endpoint === 'local' && destination.kind === 'local') {
    await tauriInvoke('local_copy_paths', {
      sources: clipboard.items.map((item) => item.path),
      destDir: destination.dir,
    });
    opts.onLocalRefresh?.();
    return;
  }

  if (
    clipboard.endpoint === 'remote'
    && destination.kind === 'remote'
    && clipboard.sessionId
    && clipboard.sessionId === destination.sessionId
  ) {
    await rpc.call('sftp.copyPaths', {
      id: destination.sessionId,
      sources: clipboard.items.map((item) => item.path),
      dest_dir: destination.dir,
    });
    await opts.onRemoteRefresh?.();
    return;
  }

  const remoteJoin = (base: string, name: string) =>
    `${base.replace(/\/$/, '') || ''}/${name}`.replace(/^\/\//, '/');

  for (const item of clipboard.items) {
    if (clipboard.endpoint === 'local' && destination.kind === 'remote') {
      queue.enqueue({
        name: item.name,
        source: { kind: 'local', path: item.path, label: clipboard.label },
        destination: {
          kind: 'remote',
          sessionId: destination.sessionId,
          profileId: destination.profileId,
          path: remoteJoin(destination.dir, item.name),
          label: destination.label,
        },
        entryKind: item.kind,
        size: item.size,
      });
    } else if (clipboard.endpoint === 'remote' && destination.kind === 'local') {
      if (!clipboard.sessionId && !clipboard.profileId) {
        throw new Error(i18n.t('transfer.sessionClosed'));
      }
      queue.enqueue({
        name: item.name,
        source: {
          kind: 'remote',
          sessionId: clipboard.sessionId,
          profileId: clipboard.profileId,
          path: item.path,
          label: clipboard.label,
        },
        destination: {
          kind: 'local',
          path: joinLocalPath(destination.dir, item.name),
        },
        entryKind: item.kind,
        size: item.size,
      });
    } else if (clipboard.endpoint === 'remote' && destination.kind === 'remote') {
      if (!clipboard.sessionId && !clipboard.profileId) {
        throw new Error(i18n.t('transfer.sessionClosed'));
      }
      queue.enqueue({
        name: item.name,
        source: {
          kind: 'remote',
          sessionId: clipboard.sessionId,
          profileId: clipboard.profileId,
          path: item.path,
          label: clipboard.label,
        },
        destination: {
          kind: 'remote',
          sessionId: destination.sessionId,
          profileId: destination.profileId,
          path: remoteJoin(destination.dir, item.name),
          label: destination.label,
        },
        entryKind: item.kind,
        size: item.size,
      });
    }
  }
}
