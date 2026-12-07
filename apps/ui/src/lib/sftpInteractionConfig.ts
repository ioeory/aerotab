export type LocalDoubleClickAction = 'transfer' | 'openDefault' | 'openEditor' | 'none';
export type RemoteDoubleClickAction = 'transfer' | 'openDefault' | 'openEditor' | 'builtinEdit' | 'none';

export interface DetectedEditor {
  id: string;
  name: string;
  command: string;
}

export interface SftpInteractionSettings {
  localDoubleClick: LocalDoubleClickAction;
  remoteDoubleClick: RemoteDoubleClickAction;
  preferredEditor: string;
  externalEditAutoSync: boolean;
}

export const DEFAULT_SFTP_INTERACTION_SETTINGS: SftpInteractionSettings = {
  localDoubleClick: 'transfer',
  remoteDoubleClick: 'transfer',
  preferredEditor: 'auto',
  externalEditAutoSync: true,
};

export function normalizeSftpInteractionSettings(raw: unknown): SftpInteractionSettings {
  if (!raw || typeof raw !== 'object') return { ...DEFAULT_SFTP_INTERACTION_SETTINGS };
  const obj = raw as Record<string, unknown>;
  const localDoubleClick: LocalDoubleClickAction =
    obj.localDoubleClick === 'transfer'
      || obj.localDoubleClick === 'openDefault'
      || obj.localDoubleClick === 'openEditor'
      || obj.localDoubleClick === 'none'
      ? obj.localDoubleClick
      : DEFAULT_SFTP_INTERACTION_SETTINGS.localDoubleClick;
  const remoteDoubleClick: RemoteDoubleClickAction =
    obj.remoteDoubleClick === 'transfer'
      || obj.remoteDoubleClick === 'openDefault'
      || obj.remoteDoubleClick === 'openEditor'
      || obj.remoteDoubleClick === 'builtinEdit'
      || obj.remoteDoubleClick === 'none'
      ? obj.remoteDoubleClick
      : DEFAULT_SFTP_INTERACTION_SETTINGS.remoteDoubleClick;
  const preferredEditor =
    typeof obj.preferredEditor === 'string' && obj.preferredEditor.trim()
      ? obj.preferredEditor.trim()
      : 'auto';
  const externalEditAutoSync =
    typeof obj.externalEditAutoSync === 'boolean' ? obj.externalEditAutoSync : true;
  return {
    localDoubleClick,
    remoteDoubleClick,
    preferredEditor,
    externalEditAutoSync,
  };
}
