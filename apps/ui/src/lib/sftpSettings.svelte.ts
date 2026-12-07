import type { RpcClient } from './rpc';
import { tauriInvoke } from './rpc';
import { isDesktopRuntime } from './webCapabilities';
import {
  DEFAULT_SFTP_INTERACTION_SETTINGS,
  normalizeSftpInteractionSettings,
  type DetectedEditor,
  type LocalDoubleClickAction,
  type RemoteDoubleClickAction,
  type SftpInteractionSettings,
} from './sftpInteractionConfig';

export type {
  DetectedEditor,
  LocalDoubleClickAction,
  RemoteDoubleClickAction,
  SftpInteractionSettings,
};
export { DEFAULT_SFTP_INTERACTION_SETTINGS, normalizeSftpInteractionSettings };

class SftpSettingsStore {
  interaction = $state<SftpInteractionSettings>({ ...DEFAULT_SFTP_INTERACTION_SETTINGS });
  detectedEditors = $state<DetectedEditor[]>([]);
  private loaded = false;
  private editorsLoaded = false;

  async ensureLoaded(rpc: RpcClient): Promise<void> {
    if (!this.loaded) {
      this.loaded = true;
      try {
        const res = await rpc.call<{ value: unknown }>('settings.get', { key: 'sftp' });
        this.interaction = normalizeSftpInteractionSettings(res?.value);
      } catch {
        /* keep defaults */
      }
    }
    await this.ensureEditorsDetected();
  }

  async reload(rpc: RpcClient): Promise<void> {
    try {
      const res = await rpc.call<{ value: unknown }>('settings.get', { key: 'sftp' });
      this.interaction = normalizeSftpInteractionSettings(res?.value);
      this.loaded = true;
    } catch {
      /* ignore */
    }
  }

  async ensureEditorsDetected(): Promise<void> {
    if (this.editorsLoaded || !isDesktopRuntime()) return;
    this.editorsLoaded = true;
    try {
      const list = await tauriInvoke<DetectedEditor[]>('local_detect_editors');
      if (Array.isArray(list)) this.detectedEditors = list;
    } catch {
      /* ignore */
    }
  }

  async updateInteraction(rpc: RpcClient, patch: Partial<SftpInteractionSettings>): Promise<void> {
    const next = normalizeSftpInteractionSettings({ ...this.interaction, ...patch });
    this.interaction = next;
    try {
      const cur = await rpc.call<{ value: unknown }>('settings.get', { key: 'sftp' });
      const base = cur?.value && typeof cur.value === 'object' ? (cur.value as Record<string, unknown>) : {};
      await rpc.call('settings.set', {
        key: 'sftp',
        value: { ...base, ...next },
      });
    } catch {
      /* handled by caller if needed */
    }
  }

  /** Resolve preferred editor label + command from auto-detected editors or custom command. */
  resolvePreferredEditor(): DetectedEditor | null {
    const pref = this.interaction.preferredEditor;
    if (pref === 'auto') {
      return this.detectedEditors[0] ?? null;
    }
    const byId = this.detectedEditors.find((e) => e.id === pref || e.command === pref);
    if (byId) return byId;
    if (pref.trim()) {
      const base = pref.replace(/\\/g, '/').split('/').pop() ?? pref;
      return { id: 'custom', name: base.replace(/\.(exe|cmd|bat)$/i, ''), command: pref.trim() };
    }
    return this.detectedEditors[0] ?? null;
  }

  resolveVsCodeEditor(): DetectedEditor | null {
    return this.detectedEditors.find((e) => e.id === 'vscode') ?? null;
  }
}

export const sftpSettings = new SftpSettingsStore();
