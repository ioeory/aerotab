import type { SshProfileSpec } from './types';

export interface SftpClipboardItem {
  path: string;
  name: string;
  kind: 'File' | 'Dir';
  size: number;
}

export interface SftpClipboardPayload {
  endpoint: 'local' | 'remote';
  baseDir: string;
  sessionId?: string;
  profileId?: string;
  label?: string;
  profile?: SshProfileSpec;
  items: SftpClipboardItem[];
  copiedAt: number;
}

class SftpClipboardStore {
  payload = $state<SftpClipboardPayload | null>(null);

  copy(data: Omit<SftpClipboardPayload, 'copiedAt'>): void {
    if (data.items.length === 0) return;
    this.payload = {
      ...data,
      items: data.items.map((item) => ({ ...item })),
      copiedAt: Date.now(),
    };
  }

  clear(): void {
    this.payload = null;
  }
}

export const sftpClipboard = new SftpClipboardStore();
