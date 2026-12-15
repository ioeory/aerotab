<script lang="ts">
  // Config Sync — single-page 3-card layout on top of sync.* IPC.
  // Non-secret settings persist under `settings.sync`; secrets stay in the OS keyring.

  import { onMount, onDestroy } from 'svelte';
  import {
    CheckCircle2,
    AlertCircle,
    Cloud,
    RefreshCw,
    Eye,
    EyeOff,
    FolderOpen,
    Trash2,
    ShieldCheck,
  } from '@lucide/svelte';
  import { syncTargetFingerprint, hasSyncApproval } from '../../../lib/syncWizard';
  import { b64decode, b64encode, type RpcClient } from '../../../lib/rpc';
  import { i18n } from '../../../lib/i18n.svelte';
  import { openExternalUrl } from '../../../lib/externalUrl';
  import { appConfirm } from '../../../lib/confirm.svelte';
  import { settingsCoord } from '../../../lib/settingsStore.svelte';
  import { pickPrivateKeyPath } from '../../../lib/localFiles';
  import {
    loadPersistedSyncSettings,
    applyPersistedAutoSync,
    bootstrapSyncEngine,
    configureSyncEngineFromSettings,
    clearGitHttpsPassword,
    hasGitHttpsPassword,
    inferGitAuthFromUrl,
    isSyncEngineConfigured,
    loadGitHttpsPassword,
    saveGitHttpsPassword,
    type GitAuthMode,
    type PersistedSyncSettings,
  } from '../../../lib/syncConfig';

  interface Props {
    rpc: RpcClient;
    onError: (msg: string) => void;
    /** Called after sync pulls data into local stores so the app can refresh. */
    onSyncApplied?: () => void | Promise<void>;
  }
  let { rpc, onError, onSyncApplied }: Props = $props();

  type Backend = 'webdav' | 'git' | 's3' | 'drive';
  type SyncGroup = import('../../../lib/syncConfig').SyncGroup;
  const syncGroups: SyncGroup[] = ['Connections', 'Appearance', 'Shortcuts', 'PluginCfg', 'Credentials', 'Notes'];

  function defaultEnabledGroups(): Record<SyncGroup, boolean> {
    return {
      Connections: true,
      Appearance: true,
      Shortcuts: true,
      PluginCfg: true,
      Credentials: false,
      Notes: false,
    };
  }

  function safeHttpsUrl(raw: string): string | null {
    try {
      const parsed = new URL(raw);
      if (parsed.protocol !== 'https:' || parsed.username || parsed.password) return null;
      return parsed.toString();
    } catch {
      return null;
    }
  }

  // ------ Storage & credentials state ------
  let backend = $state<Backend>('git');
  // WebDAV
  let webdavUrl = $state('');
  let webdavUser = $state('');
  let webdavPassword = $state('');
  // S3 & Drive
  let s3Endpoint = $state('');
  let s3Region = $state('us-east-1');
  let s3Bucket = $state('');
  let s3Prefix = $state('aerotab');
  let s3PathStyle = $state(true);
  let s3AccessKey = $state('');
  let s3SecretKey = $state('');
  let s3SessionToken = $state('');
  let driveClientId = $state('');
  let driveClientSecret = $state('');
  let drivePrefix = $state('aerotab');
  let cloudPreview = $state<{ objects: number; bytes: number } | null>(null);
  // Git
  let gitRepoPath = $state('');
  let gitRemoteUrl = $state('');
  let gitRemoteName = $state('origin');
  let gitRemoteBranch = $state('aerotab-sync');
  let gitAuthorName = $state('AeroTab');
  let gitAuthorEmail = $state('aerotab@localhost');
  let gitRemoteUser = $state('');
  let gitRemotePassword = $state('');
  let gitHttpsSaved = $state(false);
  let gitSshKeyPath = $state('');
  let gitSshPassphrase = $state('');
  let gitSshPort = $state(22);
  let gitAuthMode = $state<GitAuthMode>('none');
  let githubOAuthClientId = $state('');
  let gitlabOAuthClientId = $state('');
  let gitlabOAuthBaseUrl = $state('https://gitlab.com');
  let oauthDevice = $state<{
    provider: string;
    userCode: string;
    verificationUri: string;
    deviceCode: string;
    interval: number;
  } | null>(null);
  let oauthPollTimer: ReturnType<typeof setInterval> | null = null;
  let showGitToken = $state(false);

  const effectiveGitAuth = $derived.by<GitAuthMode>(() => {
    if (gitAuthMode === 'oauth_github' || gitAuthMode === 'oauth_gitlab') return gitAuthMode;
    const inferred = inferGitAuthFromUrl(gitRemoteUrl);
    if (inferred !== 'none') return inferred;
    return gitAuthMode;
  });

  // Master encryption password & keyring
  let masterPassword = $state('');
  let showMasterPassword = $state(false);
  let keyringAccount = $state('');
  let masterSecretSaved = $state(false);
  let secretBusy = $state(false);

  // Vault unlock for credential sync (manual per-process only)
  let vaultPassword = $state('');
  let vaultConfirmPassword = $state('');
  let vaultKeyringAccount = $state('sync.vault');
  let vaultBusy = $state(false);
  let vaultInfo = $state('');
  let vaultStatus = $state<{ configured: boolean; initialized: boolean; unlocked: boolean }>({
    configured: false,
    initialized: false,
    unlocked: false,
  });

  // Local state, auto-sync, content & approval
  let stateDir = $state('');
  let autoSyncEnabled = $state(false);
  let autoSyncMinutes = $state(15);
  let enabledGroups = $state<Record<SyncGroup, boolean>>(defaultEnabledGroups());
  let firstSyncApproved = $state(false);
  let approvedTarget = $state('');

  // Inspector
  let inspectorGroup = $state<SyncGroup>('Connections');
  let inspectorIds = $state<string[]>([]);
  let inspectorId = $state('');
  let inspectorPayload = $state('');
  let inspectorStatus = $state('');
  let inspectorBusy = $state(false);

  // Live status & maintenance
  let configured = $state(false);
  let deviceId = $state<string | null>(null);
  let lastSyncMs = $state<number | null>(null);
  let autoIntervalMs = $state<number | null>(null);
  let autoRunning = $state(false);
  let notesPausedDirty = $state(false);
  let kindLive = $state<Backend | null>(null);
  let protocol = $state<number>(3);
  let configuredProtocol = $state(3);
  let maintenancePending = $state<{
    pending: boolean;
    checkpointChanged?: boolean;
    blocked?: boolean;
    canCancel?: boolean;
    counts?: Record<string, { candidate: number; checkpoint: number; different: number; tombstones: number }>;
  }>({ pending: false });
  async function inspectMaintenance() {
    try {
      maintenancePending = await rpc.call('sync.maintenanceStatus', {});
    } catch (e) {
      setSyncInfo('err', (e as Error).message);
    }
  }
  async function cancelMaintenance() {
    if (!(await appConfirm(i18n.t('sync.pendingCancelConfirm')))) return;
    busy = true;
    try {
      await rpc.call('sync.maintenanceCancel', { confirm: 'CANCEL MAINTENANCE KEEP LOCAL' });
      maintenancePending = { pending: false };
      firstSyncApproved = false;
      approvedTarget = '';
      await refreshStatus();
      setSyncInfo('info', i18n.t('sync.pendingCancelled'));
    } catch (e) {
      setSyncInfo('err', (e as Error).message);
    } finally {
      busy = false;
    }
  }
  let recoveryArchive = $state<{ available: boolean; encrypted?: boolean; groups?: string[]; records?: number }>({
    available: false,
  });
  let recoveryError = $state('');
  let recoveryConfirm = $state('');
  let previewAccepted = $state(false);
  let previewToken = $state<string | null>(null);
  async function inspectRecovery() {
    try {
      const summary = await rpc.call<typeof recoveryArchive>('sync.recoveryInspect', {});
      recoveryArchive = summary;
      recoveryError = '';
    } catch (e) {
      recoveryError = (e as Error).message;
    }
  }
  async function exportRecovery() {
    busy = true;
    try {
      const result = await rpc.call<{ available: boolean; encrypted: boolean; bundle?: string }>(
        'sync.recoveryExport',
        {},
      );
      if (!result.available || result.encrypted !== true || !result.bundle) {
        throw new Error(i18n.t('sync.recoveryUnavailable'));
      }
      const bytes = Uint8Array.from(atob(result.bundle), (c) => c.charCodeAt(0));
      const url = URL.createObjectURL(new Blob([bytes], { type: 'application/octet-stream' }));
      try {
        const link = document.createElement('a');
        link.href = url;
        link.download = 'aerotab-sync-recovery.bin';
        link.click();
      } finally {
        URL.revokeObjectURL(url);
      }
      recoveryError = '';
    } catch (e) {
      recoveryError = (e as Error).message;
    } finally {
      busy = false;
    }
  }
  async function restoreRecovery() {
    if (busy || recoveryConfirm !== 'RESTORE LOCAL RECOVERY') return;
    if (!(await appConfirm(i18n.t('sync.recoveryRestoreConfirm'), { danger: true }))) return;
    busy = true;
    try {
      await rpc.call('sync.recoveryRestore', { confirm: recoveryConfirm });
      firstSyncApproved = false;
      previewAccepted = false;
      previewToken = null;
      recoveryConfirm = '';
      await refreshStatus();
      await inspectRecovery();
      setSyncInfo('info', i18n.t('sync.recoveryRestored'));
    } catch (e) {
      recoveryError = (e as Error).message;
    } finally {
      busy = false;
    }
  }
  let peers = $state<{ id: string; retired: boolean; self: boolean }[]>([]);
  async function refreshPeers() {
    if (protocol !== 3) return;
    try {
      const r = await rpc.call<{ devices: typeof peers }>('sync.devices', {});
      peers = r.devices;
    } catch (e) {
      onError((e as Error).message);
    }
  }
  async function migrateV3() {
    busy = true;
    try {
      const p = await rpc.call<{ previewToken: string; legacyObjects: number; groups: Record<string, number> }>(
        'sync.migrationPreview',
        {},
      );
      if (!(await appConfirm(i18n.t('sync.v3MigrationConfirm', { count: p.legacyObjects })))) return;
      await rpc.call('sync.migrateV3', { previewToken: p.previewToken, confirm: 'MIGRATE TO V3' });
      configuredProtocol = 3;
      firstSyncApproved = false;
      approvedTarget = '';
      await persist();
      await refreshStatus();
      setSyncInfo('ok', i18n.t('sync.v3MigrationDone'));
    } catch (e) {
      setSyncInfo('err', (e as Error).message);
    } finally {
      busy = false;
    }
  }
  async function rejoinDevice() {
    if (!(await appConfirm(i18n.t('sync.v3RejoinConfirm'), { danger: true }))) return;
    try {
      await rpc.call('sync.rejoin', { confirm: 'REJOIN AS NEW DEVICE' });
      firstSyncApproved = false;
      approvedTarget = '';
      await persist();
      await refreshStatus();
      await refreshPeers();
    } catch (e) {
      setSyncInfo('err', (e as Error).message);
    }
  }
  async function retirePeer(id: string) {
    if (!(await appConfirm(i18n.t('sync.v3RetireConfirm', { id }), { danger: true }))) return;
    try {
      await rpc.call('sync.retireDevice', { deviceId: id, confirm: id });
      await refreshPeers();
    } catch (e) {
      setSyncInfo('err', (e as Error).message);
    }
  }

  let ownSeq = $state<number | null>(null);
  let cursors = $state<Record<string, number> | null>(null);
  let lastOplog = $state<{
    bytesDownloaded?: number;
    bytesUploaded?: number;
    opsApplied?: number;
    snapshotUsed?: boolean;
    compacted?: boolean;
  } | null>(null);
  let capacity = $state<{
    worktreeBytes: number;
    gitBytes: number | null;
    totalBytes: number;
    opBytes: number;
    opFiles: number;
    snapshotBytes: number;
    snapshotFiles: number;
    commits: number | null;
    autoSquashThreshold?: number | null;
    branch?: string;
    headOid?: string;
    historyRewriteAllowed: boolean;
  } | null>(null);
  let rewriteConfirmation = $state('');

  let busy = $state(false);
  let syncingNow = $state(false);
  let info = $state('');
  let infoTone = $state<'info' | 'ok' | 'err'>('info');

  type SyncStatsPayload = { pushed?: number; pulled?: number; merged?: number; unchanged?: number };
  type OplogStatsPayload = {
    bytesDownloaded?: number;
    bytesUploaded?: number;
    opsApplied?: number;
    snapshotUsed?: boolean;
    compacted?: boolean;
  };

  interface SyncHistoryEntry {
    id: string;
    at_ms: number;
    trigger: string;
    ok: boolean;
    error?: string;
    groups: string[];
    pushed: number;
    pulled: number;
    merged: number;
    unchanged: number;
  }
  let syncHistory = $state<SyncHistoryEntry[]>([]);
  let statusTimer: ReturnType<typeof setInterval> | null = null;

  function setSyncInfo(tone: 'info' | 'ok' | 'err', message: string) {
    infoTone = tone;
    info = message;
  }

  function formatBytes(n: number | undefined): string {
    if (n == null) return '0 B';
    if (n < 1024) return `${n} B`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
    return `${(n / (1024 * 1024)).toFixed(2)} MiB`;
  }

  function formatSyncStats(stats: Record<string, unknown> | null | undefined): string {
    const bridge = stats?._bridge as
      | { credentials_skipped_locked?: boolean; credentials_skipped_uninitialized?: boolean }
      | undefined;
    const oplog = stats?._oplog as OplogStatsPayload | undefined;
    const entries = Object.entries(stats ?? {}).filter(([k]) => k !== '_bridge' && k !== '_oplog');
    if (entries.length === 0 && !oplog) {
      return i18n.t('sync.complete', { count: 0 });
    }
    let pushed = 0;
    let pulled = 0;
    let merged = 0;
    let unchanged = 0;
    for (const [, raw] of entries) {
      const s = raw as SyncStatsPayload;
      pushed += s.pushed ?? 0;
      pulled += s.pulled ?? 0;
      merged += s.merged ?? 0;
      unchanged += s.unchanged ?? 0;
    }
    const line = i18n.t('sync.statsLine', {
      groups: entries.length,
      pushed,
      pulled,
      merged,
      unchanged,
    });
    const notes: string[] = [];
    if (oplog) {
      notes.push(
        i18n.t('sync.oplogBytesLine', {
          up: formatBytes(oplog.bytesUploaded),
          down: formatBytes(oplog.bytesDownloaded),
          ops: oplog.opsApplied ?? 0,
        }),
      );
      if (oplog.snapshotUsed) notes.push(i18n.t('sync.oplogSnapshotUsed'));
      if (oplog.compacted) notes.push(i18n.t('sync.oplogCompacted'));
    }
    if (bridge?.credentials_skipped_locked) notes.push(i18n.t('sync.credentialsSkippedLocked'));
    if (bridge?.credentials_skipped_uninitialized) {
      notes.push(i18n.t('sync.credentialsSkippedUninitialized'));
    }
    if (pushed + pulled + merged === 0 && notes.length === 0) {
      return `${line} ${i18n.t('sync.noRecordsExchanged')}`;
    }
    return notes.length ? `${line} ${notes.join(' ')}` : line;
  }

  function fmtTime(ms: number | null): string {
    if (ms == null) return i18n.t('sync.never');
    return new Date(ms).toLocaleString();
  }

  function groupLabel(group: SyncGroup): string {
    return group;
  }

  function groupDescription(group: SyncGroup): string {
    switch (group) {
      case 'Connections':
        return i18n.t('sync.groupConnectionsDesc');
      case 'Appearance':
        return i18n.t('sync.groupAppearanceDesc');
      case 'Shortcuts':
        return i18n.t('sync.groupShortcutsDesc');
      case 'PluginCfg':
        return i18n.t('sync.groupPluginCfgDesc');
      case 'Credentials':
        return i18n.t('sync.groupCredentialsDesc');
      case 'Notes':
        return i18n.t('sync.notesDescription');
    }
  }

  function selectedGroups(): SyncGroup[] {
    return syncGroups.filter((group) => enabledGroups[group]);
  }

  const GIT_HTTPS_KEYRING = 'sync.git.https';

  function currentPersistedSettings(): PersistedSyncSettings {
    return {
      backend,
      protocol: configuredProtocol,
      s3Endpoint,
      s3Region,
      s3Bucket,
      s3Prefix,
      s3PathStyle,
      driveClientId,
      drivePrefix,
      firstSyncApproved,
      approvedTarget,
      setupVersion: 3,
      webdavUrl,
      webdavUser,
      webdavPassword,
      gitRepoPath,
      gitRemoteUrl,
      gitRemoteName,
      gitRemoteBranch,
      gitAuthorName,
      gitAuthorEmail,
      gitRemoteUser,
      gitSshKeyPath,
      gitSshPassphrase,
      gitSshPort,
      gitAuthMode: effectiveGitAuth,
      githubOAuthClientId,
      gitlabOAuthClientId,
      gitlabOAuthBaseUrl,
      stateDir,
      autoSyncEnabled,
      autoSyncMinutes,
      enabledGroups,
      keyringAccount,
      vaultKeyringAccount,
      gitHttpsKeyringAccount: GIT_HTTPS_KEYRING,
    };
  }

  function markDirty() {
    firstSyncApproved = false;
    approvedTarget = '';
    previewAccepted = false;
    previewToken = null;
    cloudPreview = null;
    void rpc.call('sync.stopAutoSync', {}).catch(() => {});
    void rpc
      .call('settings.get', { key: 'sync' })
      .then((result) => {
        const value = (result as { value?: PersistedSyncSettings }).value;
        if (value) {
          return rpc.call('settings.set', {
            key: 'sync',
            value: { ...value, setupVersion: 3, firstSyncApproved: false, approvedTarget: '' },
          });
        }
      })
      .catch(() => {});
    settingsCoord.markDirty('configsync');
  }

  async function saveTransportSecrets() {
    if (webdavPassword) {
      await rpc.call('secret.setMaster', { account: 'sync.webdav.password', secret: webdavPassword });
    }
    if (gitSshPassphrase) {
      await rpc.call('secret.setMaster', { account: 'sync.git.ssh', secret: gitSshPassphrase });
    }
    if (s3AccessKey && s3SecretKey) {
      await rpc.call('secret.setMaster', {
        account: 'sync.s3.credentials',
        secret: JSON.stringify({
          access_key_id: s3AccessKey,
          secret_access_key: s3SecretKey,
          session_token: s3SessionToken || undefined,
        }),
      });
    }
    webdavPassword = '';
    gitSshPassphrase = '';
    s3SecretKey = '';
    s3SessionToken = '';
    s3AccessKey = '';
  }

  function cloudParams() {
    return {
      provider: backend,
      endpoint: s3Endpoint,
      region: s3Region,
      bucket: s3Bucket,
      prefix: backend === 's3' ? s3Prefix : drivePrefix,
      path_style: s3PathStyle,
      client_id: driveClientId,
      master_password: '',
    };
  }

  async function loadPersisted() {
    try {
      const v = ((await loadPersistedSyncSettings(rpc)) ?? {}) as Record<string, unknown>;
      configuredProtocol = typeof v.protocol === 'number' ? v.protocol : 3;
      if (v.backend === 'webdav' || v.backend === 'git' || v.backend === 's3' || v.backend === 'drive') {
        backend = v.backend;
      }
      if (typeof v.s3Endpoint === 'string') s3Endpoint = v.s3Endpoint;
      if (typeof v.s3Region === 'string') s3Region = v.s3Region;
      if (typeof v.s3Bucket === 'string') s3Bucket = v.s3Bucket;
      if (typeof v.s3Prefix === 'string') s3Prefix = v.s3Prefix;
      if (typeof v.s3PathStyle === 'boolean') s3PathStyle = v.s3PathStyle;
      if (typeof v.driveClientId === 'string') driveClientId = v.driveClientId;
      if (typeof v.drivePrefix === 'string') drivePrefix = v.drivePrefix;
      firstSyncApproved = v.firstSyncApproved === true;
      approvedTarget = typeof v.approvedTarget === 'string' ? v.approvedTarget : '';
      if (typeof v.webdavUrl === 'string') webdavUrl = v.webdavUrl;
      if (typeof v.webdavUser === 'string') webdavUser = v.webdavUser;
      if (typeof v.webdavPassword === 'string') webdavPassword = v.webdavPassword;
      if (typeof v.gitRepoPath === 'string') gitRepoPath = v.gitRepoPath;
      if (typeof v.gitRemoteUrl === 'string') gitRemoteUrl = v.gitRemoteUrl;
      if (typeof v.gitRemoteName === 'string') gitRemoteName = v.gitRemoteName;
      if (typeof v.gitRemoteBranch === 'string' && v.gitRemoteBranch.trim()) {
        gitRemoteBranch = v.gitRemoteBranch;
      }
      if (typeof v.gitAuthorName === 'string') gitAuthorName = v.gitAuthorName;
      if (typeof v.gitAuthorEmail === 'string') gitAuthorEmail = v.gitAuthorEmail;
      if (typeof v.gitRemoteUser === 'string') gitRemoteUser = v.gitRemoteUser;
      gitRemotePassword = '';
      if (typeof v.gitSshKeyPath === 'string') gitSshKeyPath = v.gitSshKeyPath;
      if (typeof v.gitSshPassphrase === 'string') gitSshPassphrase = v.gitSshPassphrase;
      if (typeof v.gitSshPort === 'number' && v.gitSshPort > 0) gitSshPort = v.gitSshPort;
      if (
        v.gitAuthMode === 'none' ||
        v.gitAuthMode === 'https' ||
        v.gitAuthMode === 'ssh' ||
        v.gitAuthMode === 'oauth_github' ||
        v.gitAuthMode === 'oauth_gitlab'
      ) {
        gitAuthMode = v.gitAuthMode;
      }
      if (typeof v.githubOAuthClientId === 'string') githubOAuthClientId = v.githubOAuthClientId;
      if (typeof v.gitlabOAuthClientId === 'string') gitlabOAuthClientId = v.gitlabOAuthClientId;
      if (typeof v.gitlabOAuthBaseUrl === 'string') gitlabOAuthBaseUrl = v.gitlabOAuthBaseUrl;
      if (typeof v.keyringAccount === 'string') keyringAccount = v.keyringAccount;
      if (typeof v.vaultKeyringAccount === 'string') vaultKeyringAccount = v.vaultKeyringAccount;
      if (typeof v.stateDir === 'string') stateDir = v.stateDir;
      if (typeof v.autoSyncEnabled === 'boolean') autoSyncEnabled = v.autoSyncEnabled;
      if (typeof v.autoSyncMinutes === 'number') autoSyncMinutes = v.autoSyncMinutes;
      if (v.enabledGroups && typeof v.enabledGroups === 'object') {
        const raw = v.enabledGroups as Record<string, unknown>;
        const next = defaultEnabledGroups();
        for (const group of syncGroups) {
          if (typeof raw[group] === 'boolean') next[group] = raw[group];
        }
        enabledGroups = next;
      }
    } catch (e) {
      onError(`sync load: ${(e as Error).message}`);
    }
  }

  async function persist() {
    await saveTransportSecrets();
    await rpc.call('settings.set', {
      key: 'sync',
      value: {
        backend,
        s3Endpoint,
        s3Region,
        s3Bucket,
        s3Prefix,
        s3PathStyle,
        driveClientId,
        drivePrefix,
        firstSyncApproved,
        approvedTarget,
        setupVersion: 3,
        webdavUrl,
        webdavUser,
        gitRepoPath,
        gitRemoteUrl,
        gitRemoteName,
        gitRemoteBranch,
        gitAuthorName,
        gitAuthorEmail,
        gitRemoteUser,
        gitSshKeyPath,
        gitSshPort,
        gitAuthMode: effectiveGitAuth,
        githubOAuthClientId,
        gitlabOAuthClientId,
        gitlabOAuthBaseUrl,
        keyringAccount,
        vaultKeyringAccount,
        gitHttpsKeyringAccount: GIT_HTTPS_KEYRING,
        stateDir,
        autoSyncEnabled,
        autoSyncMinutes,
        enabledGroups,
        protocol: configuredProtocol,
      },
    });
  }

  async function refreshStatus() {
    try {
      const s = await rpc.call<{
        configured: boolean;
        kind: Backend | null;
        deviceId: string | null;
        lastSyncMs: number | null;
        autoIntervalMs: number | null;
        autoRunning?: boolean;
        notesPausedDirty?: boolean;
        protocol?: number;
        ownSeq?: number | null;
        cursors?: Record<string, number> | null;
        lastOplog?: OplogStatsPayload | null;
      }>('sync.status', {});
      configured = s.configured;
      kindLive = s.kind;
      deviceId = s.deviceId;
      lastSyncMs = s.lastSyncMs;
      autoIntervalMs = s.autoIntervalMs;
      autoRunning = s.autoRunning === true;
      notesPausedDirty = s.notesPausedDirty ?? false;
      protocol = s.protocol ?? (s.configured ? 2 : 1);
      ownSeq = s.ownSeq ?? null;
      cursors = s.cursors ?? null;
      lastOplog = s.lastOplog ?? null;
      if(configured) { await inspectMaintenance(); await inspectRecovery(); }
    } catch {
      /* engine not configured yet */
    }
  }

  function secretParams(): { account?: string } {
    const account = keyringAccount.trim();
    return account ? { account } : {};
  }

  async function refreshSecretStatus() {
    secretBusy = true;
    try {
      const r = await rpc.call<{ has: boolean }>('secret.hasMaster', secretParams());
      masterSecretSaved = r.has;
    } catch (e) {
      onError(`secret status: ${(e as Error).message}`);
    } finally {
      secretBusy = false;
    }
  }

  async function clearMasterSecret() {
    if (!(await appConfirm(i18n.t('sync.masterPasswordForgetConfirm')))) return;
    secretBusy = true;
    try {
      await rpc.call('secret.clearMaster', secretParams());
      await refreshSecretStatus();
    } catch (e) {
      onError(`secret clear: ${(e as Error).message}`);
    } finally {
      secretBusy = false;
    }
  }

  async function refreshGitHttpsSecretStatus() {
    try {
      gitHttpsSaved = await hasGitHttpsPassword(rpc, currentPersistedSettings());
    } catch {
      gitHttpsSaved = false;
    }
  }

  async function clearGitHttpsSecret() {
    if (!(await appConfirm(i18n.t('sync.gitHttpsForgetConfirm')))) return;
    secretBusy = true;
    try {
      await clearGitHttpsPassword(rpc, currentPersistedSettings());
      await refreshGitHttpsSecretStatus();
      setSyncInfo('info', i18n.t('sync.gitHttpsCleared'));
    } catch (e) {
      onError(`git token clear: ${(e as Error).message}`);
    } finally {
      secretBusy = false;
    }
  }

  async function masterPasswordForConfigure(): Promise<string | null> {
    if (masterPassword) return masterPassword;
    if (!masterSecretSaved) return null;
    const r = await rpc.call<{ secret: string }>('secret.getMaster', secretParams());
    return r.secret;
  }

  async function pickGitSshKey() {
    try {
      const path = await pickPrivateKeyPath();
      if (path) {
        gitSshKeyPath = path;
        markDirty();
      }
    } catch (e) {
      onError((e as Error).message);
    }
  }

  async function authorizeDrive() {
    busy = true;
    setSyncInfo('info', i18n.t('sync.cloudAuthorize'));
    try {
      const authParams: Record<string, string> = { client_id: driveClientId.trim() };
      if (driveClientSecret.trim()) {
        authParams.client_secret = driveClientSecret.trim();
      }
      await rpc.call('sync.driveAuthorize', authParams);
      await rpc.call('sync.driveFinishAuthorization', {});
      driveClientSecret = '';
      firstSyncApproved = false;
      approvedTarget = '';
      previewAccepted = false;
      previewToken = null;
      await persist();
      const result = await rpc.call<{ objects: number; bytes: number }>('sync.testCloud', cloudParams());
      cloudPreview = result;
      setSyncInfo('ok', i18n.t('sync.cloudPreview', { count: result.objects, bytes: result.bytes }));
    } catch (e) {
      setSyncInfo('err', (e as Error).message);
      onError((e as Error).message);
    } finally {
      busy = false;
    }
  }

  /** Single-step save credentials + test connectivity + configure engine + persist settings. */
  async function testAndConnect(event?: SubmitEvent) {
    event?.preventDefault();
    if (busy) return;

    if (backend === 'git' && !gitRemoteUrl.trim() && !gitRepoPath.trim()) {
      setSyncInfo('err', i18n.t('sync.gitRepoUrlRequired'));
      return;
    }
    if (backend === 'webdav' && !/^https:\/\//i.test(webdavUrl.trim())) {
      setSyncInfo('err', 'HTTPS WebDAV URL required');
      return;
    }
    if (
      backend === 's3' &&
      (!/^https:\/\//i.test(s3Endpoint.trim()) || !s3Bucket.trim() || !s3Region.trim())
    ) {
      setSyncInfo('err', 'S3 HTTPS endpoint, region, and bucket are required');
      return;
    }
    if (backend === 'drive' && !driveClientId.trim()) {
      setSyncInfo('err', 'Google Drive OAuth client ID is required');
      return;
    }

    const passwordForConfigure = await masterPasswordForConfigure().catch((e) => {
      onError(`secret read: ${(e as Error).message}`);
      return null;
    });
    if (!passwordForConfigure) {
      setSyncInfo('err', i18n.t('sync.masterRequired'));
      return;
    }

    busy = true;
    setSyncInfo('info', i18n.t('sync.testingAndConnecting'));
    try {
      await saveTransportSecrets();
      const snapshot = currentPersistedSettings();

      if (backend === 'git' && effectiveGitAuth === 'https') {
        if (gitRemotePassword.trim()) {
          await saveGitHttpsPassword(rpc, snapshot, gitRemotePassword);
          gitRemotePassword = '';
          await refreshGitHttpsSecretStatus();
        }
        const token = await loadGitHttpsPassword(rpc, snapshot);
        if (!token) {
          setSyncInfo('err', i18n.t('sync.gitHttpsRequired'));
          return;
        }
      }

      if (masterPassword.trim()) {
        await rpc.call('secret.setMaster', { ...secretParams(), secret: masterPassword });
        masterPassword = '';
        await refreshSecretStatus();
      }

      if (backend === 's3' || backend === 'drive') {
        const result = await rpc.call<{ objects: number; bytes: number }>('sync.testCloud', cloudParams());
        cloudPreview = result;
      } else {
        await rpc.call('sync.testProvider', { ...snapshot });
      }

      await configureSyncEngineFromSettings(rpc, snapshot, passwordForConfigure);
      previewAccepted = false;
      previewToken = null;
      await persist();
      await applyPersistedAutoSync(rpc, currentPersistedSettings());
      await refreshStatus();
      await loadSyncHistory();
      setSyncInfo('ok', i18n.t('sync.engineConfigured'));
    } catch (e) {
      const message = (e as Error).message;
      setSyncInfo('err', i18n.t('sync.configureFailed', { message }));
      onError(`sync connect: ${message}`);
    } finally {
      busy = false;
    }
  }

  async function requestMergePreviewAndConfirm(groups: SyncGroup[]): Promise<string | null> {
    const target = syncTargetFingerprint(currentPersistedSettings());
    const preview = await rpc.call<{
      added: number;
      changed: number;
      deleted: number;
      publish: number;
      conflicts: number;
      previewToken: string;
    }>('sync.preview', { groups });
    const confirmed = await appConfirm(
      i18n.t('sync.mergePreview', {
        added: preview.added,
        changed: preview.changed,
        deleted: preview.deleted,
        publish: preview.publish,
        conflicts: preview.conflicts,
      }),
    );
    if (!confirmed || target !== syncTargetFingerprint(currentPersistedSettings())) return null;
    previewAccepted = true;
    previewToken = preview.previewToken;
    return preview.previewToken;
  }

  async function syncNow() {
    if (busy) return;
    try {
      await refreshStatus();
      if (!configured) {
        setSyncInfo('err', i18n.t('sync.notConfiguredHint'));
        return;
      }
    } catch (e) {
      setSyncInfo('err', (e as Error).message);
      return;
    }
    const groups = selectedGroups();
    if (groups.length === 0) {
      setSyncInfo('err', i18n.t('sync.noGroups'));
      return;
    }
    if (!(await ensureVaultForSync())) return;

    let tokenToUse: string | null = null;
    if (!hasSyncApproval(currentPersistedSettings())) {
      busy = true;
      try {
        tokenToUse = await requestMergePreviewAndConfirm(groups);
        if (!tokenToUse) return;
      } catch (e) {
        setSyncInfo('err', (e as Error).message);
        onError((e as Error).message);
        return;
      } finally {
        busy = false;
      }
    }

    busy = true;
    syncingNow = true;
    setSyncInfo('info', i18n.t('sync.syncing'));
    try {
      let stats: Record<string, unknown>;
      try {
        stats = await rpc.call<Record<string, unknown>>(
          'sync.now',
          tokenToUse ? { groups, preview_token: tokenToUse } : { groups },
        );
      } catch (firstErr) {
        const msg = (firstErr as Error).message ?? '';
        if (!tokenToUse && /preview|complete setup/i.test(msg)) {
          const retryToken = await requestMergePreviewAndConfirm(groups);
          if (!retryToken) {
            setSyncInfo('info', '');
            return;
          }
          stats = await rpc.call<Record<string, unknown>>('sync.now', {
            groups,
            preview_token: retryToken,
          });
        } else {
          throw firstErr;
        }
      }
      firstSyncApproved = true;
      approvedTarget = syncTargetFingerprint(currentPersistedSettings());
      await persist();
      await applyPersistedAutoSync(rpc, currentPersistedSettings());
      setSyncInfo('ok', formatSyncStats(stats));
      await refreshStatus();
      await loadSyncHistory();
      await onSyncApplied?.();
    } catch (e) {
      const message = (e as Error).message;
      setSyncInfo('err', i18n.t('sync.failed', { message }));
      onError(`sync now: ${message}`);
    } finally {
      busy = false;
      syncingNow = false;
    }
  }

  async function onAutoSyncSettingsChanged() {
    settingsCoord.markDirty('configsync');
    try {
      await persist();
      if (configured && hasSyncApproval(currentPersistedSettings())) {
        await applyPersistedAutoSync(rpc, currentPersistedSettings(), { force: true });
        await refreshStatus();
      }
    } catch (e) {
      onError(`auto sync: ${(e as Error).message}`);
    }
  }

  async function setGroupEnabled(group: SyncGroup, checked: boolean) {
    let nextChecked = checked;
    if (group === 'Credentials' && checked) {
      nextChecked = await appConfirm(i18n.t('sync.credentialSyncEnableConfirm'));
    }
    enabledGroups = { ...enabledGroups, [group]: nextChecked };
    markDirty();
  }

  async function refreshVaultStatus() {
    try {
      vaultStatus = await rpc.call('vault.status', {});
    } catch {
      vaultStatus = { configured: false, initialized: false, unlocked: false };
    }
  }

  async function unlockVaultNow() {
    if (!vaultPassword) {
      vaultInfo = i18n.t('sync.vaultPasswordRequired');
      return;
    }
    vaultBusy = true;
    try {
      const r = await rpc.call<{ unlocked: boolean; initialized: boolean }>('sync.ensureVaultUnlock', {
        password: vaultPassword || undefined,
      });
      if (!r.initialized) {
        vaultInfo = i18n.t('sync.vaultNotInitialized');
        return;
      }
      if (r.unlocked) {
        vaultPassword = '';
        vaultInfo = i18n.t('sync.vaultUnlocked');
        await refreshVaultStatus();
      } else {
        vaultInfo = i18n.t('sync.vaultUnlockFailed');
      }
    } catch (e) {
      onError(`vault unlock: ${(e as Error).message}`);
    } finally {
      vaultBusy = false;
    }
  }

  async function initializeVaultForSync() {
    if (!vaultPassword) {
      vaultInfo = i18n.t('sync.vaultPasswordRequired');
      return;
    }
    if (vaultPassword !== vaultConfirmPassword) {
      vaultInfo = i18n.t('sync.vaultPasswordMismatch');
      return;
    }
    vaultBusy = true;
    try {
      await rpc.call('vault.initialize', { password: vaultPassword });
      await rpc.call('vault.unlock', { password: vaultPassword });
      vaultPassword = '';
      vaultConfirmPassword = '';
      vaultInfo = i18n.t('sync.vaultUnlocked');
      await refreshVaultStatus();
    } catch (e) {
      onError(`vault initialize: ${(e as Error).message}`);
    } finally {
      vaultBusy = false;
    }
  }

  async function lockVaultForSync() {
    vaultPassword = '';
    vaultConfirmPassword = '';
    try {
      await rpc.call('vault.lock', {});
      vaultInfo = i18n.t('sync.vaultLocked');
      await refreshVaultStatus();
    } catch (e) {
      onError(`vault lock: ${(e as Error).message}`);
    }
  }

  /** Credential sync only uses a vault already manually unlocked this process. */
  async function ensureVaultForSync(): Promise<boolean> {
    if (!enabledGroups.Credentials) return true;
    await refreshVaultStatus();
    if (vaultStatus.unlocked) return true;
    setSyncInfo('err', i18n.t(vaultStatus.initialized ? 'sync.vaultUnlockRequired' : 'sync.vaultNotInitialized'));
    return false;
  }

  async function compactNow() {
    if (!configured) return;
    busy = true;
    setSyncInfo('info', i18n.t('sync.compacting'));
    try {
      const result = await rpc.call<{ compacted: boolean }>('sync.compact', { groups: selectedGroups() });
      setSyncInfo(
        result.compacted ? 'ok' : 'info',
        i18n.t(result.compacted ? 'sync.compactDone' : 'sync.partialSnapshotRefused'),
      );
      await refreshCapacity();
      await refreshStatus();
    } catch (e) {
      setSyncInfo('err', i18n.t('sync.compactFailed', { message: (e as Error).message }));
      onError(`sync compact: ${(e as Error).message}`);
    } finally {
      busy = false;
    }
  }

  async function purgeV1() {
    if (!configured) return;
    if (!(await appConfirm(i18n.t('sync.purgeV1Confirm'), { danger: true, confirmLabel: i18n.t('common.delete') }))) {
      return;
    }
    busy = true;
    try {
      const r = await rpc.call<{ deleted: number }>('sync.purgeV1', {});
      setSyncInfo('ok', i18n.t('sync.purgeV1Done', { count: r.deleted }));
      await refreshStatus();
    } catch (e) {
      setSyncInfo('err', (e as Error).message);
      onError(`sync purgeV1: ${(e as Error).message}`);
    } finally {
      busy = false;
    }
  }

  async function refreshCapacity() {
    try {
      capacity = await rpc.call('sync.capacity', {});
    } catch (e) {
      onError(`sync capacity: ${(e as Error).message}`);
    }
  }

  async function rewriteHistory() {
    if (!capacity?.headOid || rewriteConfirmation !== 'REWRITE SYNC HISTORY') return;
    if (!(await appConfirm(i18n.t('sync.rewriteConfirm'), { danger: true }))) return;
    busy = true;
    try {
      await rpc.call('sync.rewriteHistory', {
        expectedOid: capacity.headOid,
        confirmation: rewriteConfirmation,
      });
      rewriteConfirmation = '';
      await refreshCapacity();
      setSyncInfo('ok', i18n.t('sync.rewriteDone'));
    } catch (e) {
      setSyncInfo('err', (e as Error).message);
    } finally {
      busy = false;
    }
  }

  async function loadSyncHistory() {
    try {
      syncHistory = await rpc.call<SyncHistoryEntry[]>('sync.history', {});
    } catch {
      syncHistory = [];
    }
  }

  async function clearSyncHistory() {
    if (
      !(await appConfirm(i18n.t('sync.historyClearConfirm'), {
        danger: true,
        confirmLabel: i18n.t('common.delete'),
      }))
    ) {
      return;
    }
    try {
      await rpc.call('sync.historyClear', {});
      syncHistory = [];
    } catch (e) {
      onError(`sync history clear: ${(e as Error).message}`);
    }
  }

  async function listSyncRecords() {
    inspectorBusy = true;
    inspectorStatus = '';
    try {
      inspectorIds = await rpc.call<string[]>('sync.list', { group: inspectorGroup });
      if (!inspectorIds.includes(inspectorId)) inspectorId = inspectorIds[0] ?? '';
      inspectorStatus = `${inspectorIds.length} local record${inspectorIds.length === 1 ? '' : 's'}`;
    } catch (e) {
      onError(`sync list: ${(e as Error).message}`);
    } finally {
      inspectorBusy = false;
    }
  }

  async function readSyncRecord(id = inspectorId) {
    if (!id) return;
    inspectorBusy = true;
    inspectorPayload = '';
    try {
      const r = await rpc.call<{ data: string } | null>('sync.get', { group: inspectorGroup, id });
      if (!r?.data) {
        inspectorStatus = 'record not found';
        return;
      }
      const bytes = b64decode(r.data);
      inspectorPayload = new TextDecoder().decode(bytes);
      inspectorStatus = `read ${bytes.length} byte${bytes.length === 1 ? '' : 's'}`;
    } catch (e) {
      onError(`sync get: ${(e as Error).message}`);
    } finally {
      inspectorBusy = false;
    }
  }

  async function writeSyncRecord() {
    if (!inspectorId.trim()) {
      inspectorStatus = 'Record id is required';
      return;
    }
    if (!(await appConfirm(i18n.t('sync.recordWriteConfirm')))) return;
    inspectorBusy = true;
    try {
      await rpc.call('sync.put', {
        group: inspectorGroup,
        id: inspectorId.trim(),
        data: b64encode(new TextEncoder().encode(inspectorPayload)),
      });
      inspectorStatus = 'record written';
      await listSyncRecords();
    } catch (e) {
      onError(`sync put: ${(e as Error).message}`);
    } finally {
      inspectorBusy = false;
    }
  }

  async function deleteSyncRecord(id = inspectorId) {
    if (!id) return;
    if (
      !(await appConfirm(i18n.t('sync.recordDeleteConfirm', { id }), {
        danger: true,
        confirmLabel: i18n.t('common.delete'),
      }))
    ) {
      return;
    }
    inspectorBusy = true;
    try {
      await rpc.call('sync.delete', { group: inspectorGroup, id });
      inspectorPayload = '';
      inspectorStatus = 'record deleted';
      await listSyncRecords();
    } catch (e) {
      onError(`sync delete: ${(e as Error).message}`);
    } finally {
      inspectorBusy = false;
    }
  }

  function stopOAuthPoll() {
    if (oauthPollTimer) {
      clearInterval(oauthPollTimer);
      oauthPollTimer = null;
    }
  }

  function oauthClientId(provider: 'github' | 'gitlab'): string {
    return (provider === 'github' ? githubOAuthClientId : gitlabOAuthClientId).trim();
  }

  async function startOAuthDevice(provider: 'github' | 'gitlab') {
    const clientId = oauthClientId(provider);
    if (!clientId) {
      setSyncInfo('err', provider === 'github' ? 'GitHub client id required' : 'GitLab application id required');
      return;
    }
    stopOAuthPoll();
    busy = true;
    setSyncInfo('info', 'Starting device flow…');
    try {
      const start = await rpc.call<{
        deviceCode: string;
        userCode: string;
        verificationUri: string;
        interval: number;
      }>('sync.oauthDeviceStart', {
        provider,
        client_id: clientId,
        gitlab_base_url: provider === 'gitlab' ? gitlabOAuthBaseUrl : undefined,
      });
      oauthDevice = {
        provider,
        userCode: start.userCode,
        verificationUri: start.verificationUri,
        deviceCode: start.deviceCode,
        interval: start.interval || 5,
      };
      gitAuthMode = provider === 'github' ? 'oauth_github' : 'oauth_gitlab';
      setSyncInfo('info', 'Waiting for authorization…');
      const tickMs = Math.max(3, oauthDevice.interval) * 1000;
      oauthPollTimer = setInterval(() => {
        void pollOAuthDevice(provider);
      }, tickMs);
      void pollOAuthDevice(provider);
    } catch (e) {
      oauthDevice = null;
      setSyncInfo('err', (e as Error).message);
      onError(`oauth start: ${(e as Error).message}`);
    } finally {
      busy = false;
    }
  }

  async function pollOAuthDevice(provider: 'github' | 'gitlab') {
    if (!oauthDevice || oauthDevice.provider !== provider) return;
    const clientId = oauthClientId(provider);
    if (!clientId) return;
    try {
      const r = await rpc.call<{ status: string }>('sync.oauthDevicePoll', {
        provider,
        client_id: clientId,
        device_code: oauthDevice.deviceCode,
        gitlab_base_url: provider === 'gitlab' ? gitlabOAuthBaseUrl : undefined,
      });
      if (r.status === 'ok') {
        stopOAuthPoll();
        oauthDevice = null;
        setSyncInfo('ok', `${provider} OAuth connected`);
      } else if (r.status === 'slow_down' && oauthPollTimer) {
        stopOAuthPoll();
        const slower = Math.max(10, (oauthDevice?.interval ?? 5) + 5);
        oauthPollTimer = setInterval(() => {
          void pollOAuthDevice(provider);
        }, slower * 1000);
      }
    } catch (e) {
      stopOAuthPoll();
      oauthDevice = null;
      onError(`oauth poll: ${(e as Error).message}`);
    }
  }

  async function clearOAuth(provider: 'github' | 'gitlab') {
    stopOAuthPoll();
    oauthDevice = null;
    try {
      await rpc.call('sync.oauthClear', { provider });
      setSyncInfo('info', `${provider} token cleared`);
    } catch (e) {
      onError(`oauth clear: ${(e as Error).message}`);
    }
  }

  onMount(() => {
    settingsCoord.registerSaver('configsync', persist);
    void (async () => {
      await loadPersisted();
      await refreshSecretStatus();
      await refreshVaultStatus();
      await refreshGitHttpsSecretStatus();
      if (await isSyncEngineConfigured(rpc)) {
        await refreshStatus();
      } else {
        const boot = await bootstrapSyncEngine(rpc);
        if (boot === 'configured') {
          setSyncInfo('ok', i18n.t('sync.engineRestored'));
        }
        await refreshStatus();
      }
      await loadSyncHistory();
    })().catch(() => setSyncInfo('err', i18n.t('sync.restoreFailed')));
    statusTimer = setInterval(async () => {
      await refreshStatus();
      await loadSyncHistory();
    }, 5000);
  });

  onDestroy(() => {
    settingsCoord.unregisterSaver('configsync');
    if (statusTimer) clearInterval(statusTimer);
    stopOAuthPoll();
  });
</script>

<div class="settings-section sync-page">
  <header class="sync-header">
    <h2>{i18n.t('settings.nav.configSync')}</h2>
  </header>

  <!-- Card 1: Status & Quick Actions -->
  <section class="sync-card" aria-labelledby="sync-status-heading">
    <div class="card-top">
      <div class="status-title-row">
        <h3 id="sync-status-heading" class="card-title">{i18n.t('sync.cardStatusTitle')}</h3>
        {#if configured}
          <span class="status-pill ok">
            <CheckCircle2 size={13} aria-hidden="true" />
            {i18n.t('sync.connectedReady')}
          </span>
        {:else}
          <span class="status-pill idle">
            <Cloud size={13} aria-hidden="true" />
            {i18n.t('sync.notConfigured')}
          </span>
        {/if}
      </div>
      <button
        type="button"
        class="btn-primary"
        disabled={busy || !configured}
        onclick={() => void syncNow()}
      >
        <RefreshCw size={14} class={syncingNow ? 'spin-icon' : ''} aria-hidden="true" />
        {syncingNow ? i18n.t('sync.syncing') : i18n.t('sync.syncNow')}
      </button>
    </div>

    <div class="status-meta tabular-nums">
      {#if configured}
        <span><code>{kindLive ?? '?'}</code></span>
        <span>&middot; <code>v{protocol}</code></span>
        {#if deviceId}
          <span>&middot; <code class="text-[11px]">{deviceId.slice(0, 8)}</code></span>
        {/if}
        <span>&middot; {i18n.t('sync.lastSyncLabel')}: <strong>{fmtTime(lastSyncMs)}</strong></span>
        {#if autoRunning && autoIntervalMs}
          <span class="text-[var(--color-accent)]">
            &middot; {i18n.t('sync.autoSyncActive', { minutes: Math.round(autoIntervalMs / 60_000) })}
          </span>
        {/if}
      {:else}
        <span>{i18n.t('sync.notConfiguredHint')}</span>
      {/if}
    </div>

    <div class="autosync-row">
      <label class="autosync-label">
        <input
          type="checkbox"
          bind:checked={autoSyncEnabled}
          onchange={() => void onAutoSyncSettingsChanged()}
        />
        <span>{i18n.t('sync.autoSyncEvery')}</span>
      </label>
      <input
        type="number"
        min="1"
        max="1440"
        aria-label={i18n.t('sync.autoSyncMinutes')}
        bind:value={autoSyncMinutes}
        onchange={() => void onAutoSyncSettingsChanged()}
        class="input autosync-minutes tabular-nums"
      />
      <span class="autosync-unit">{i18n.t('sync.autoSyncMinutes')}</span>
    </div>

    {#if notesPausedDirty}
      <p class="help" role="status">{i18n.t('sync.notesPausedDirty')}</p>
    {/if}
    {#if autoSyncEnabled && !autoRunning}
      <p class="help" role="status">
        {i18n.t(hasSyncApproval(currentPersistedSettings()) ? 'sync.autoSyncStopped' : 'sync.autoSyncNeedsApproval')}
      </p>
    {/if}

    {#if info}
      <div
        class="sync-feedback"
        class:ok={infoTone === 'ok'}
        class:err={infoTone === 'err'}
        role="status"
        aria-live="polite"
      >
        {#if infoTone === 'ok'}
          <CheckCircle2 size={14} aria-hidden="true" />
        {:else if infoTone === 'err'}
          <AlertCircle size={14} aria-hidden="true" />
        {/if}
        <span>{info}</span>
      </div>
    {/if}

    {#if configured && maintenancePending.pending}
      <div role="status" class="maintenance-alert">
        <strong>{i18n.t('sync.pendingMaintenance')}</strong>
        <p>{i18n.t(maintenancePending.checkpointChanged ? 'sync.pendingChanged' : 'sync.pendingCheckpoint')}</p>
        {#each Object.entries(maintenancePending.counts ?? {}) as [group, count]}
          <p class="tabular-nums">
            {group}: {i18n.t('sync.pendingCounts', {
              candidate: count.candidate,
              checkpoint: count.checkpoint,
              different: count.different,
            })} / {count.tombstones} {i18n.t('sync.pendingTombstones')}
          </p>
        {/each}
        <button
          type="button"
          class="btn-secondary"
          disabled={busy || maintenancePending.blocked || !maintenancePending.canCancel}
          onclick={() => void cancelMaintenance()}
        >
          {i18n.t('sync.pendingCancel')}
        </button>
      </div>
    {/if}
  </section>

  <!-- Card 2: Storage & Encryption -->
  <form class="sync-card" aria-labelledby="sync-storage-heading" onsubmit={(e) => void testAndConnect(e)}>
    <h3 id="sync-storage-heading" class="card-title">{i18n.t('sync.cardStorageTitle')}</h3>

    <fieldset class="backend-fieldset">
      <legend class="lbl">{i18n.t('sync.backendLabel')}</legend>
      <div class="backend-radios">
        <label class="backend-pill" class:selected={backend === 'git'}>
          <input type="radio" name="sync-backend" value="git" bind:group={backend} onchange={markDirty} />
          <span>{i18n.t('sync.backendGit')}</span>
        </label>
        <label class="backend-pill" class:selected={backend === 'webdav'}>
          <input type="radio" name="sync-backend" value="webdav" bind:group={backend} onchange={markDirty} />
          <span>{i18n.t('sync.backendWebdav')}</span>
        </label>
        <label class="backend-pill" class:selected={backend === 's3'}>
          <input type="radio" name="sync-backend" value="s3" bind:group={backend} onchange={markDirty} />
          <span>{i18n.t('sync.backendS3')}</span>
        </label>
        <label class="backend-pill" class:selected={backend === 'drive'}>
          <input type="radio" name="sync-backend" value="drive" bind:group={backend} onchange={markDirty} />
          <span>{i18n.t('sync.backendDrive')}</span>
        </label>
      </div>
    </fieldset>

    {#if backend === 'git'}
      <div class="field-stack">
        <div class="field">
          <div class="label-row">
            <label for="cs-remote-url" class="lbl">{i18n.t('sync.gitRepoUrlLabel')}</label>
            <span class="auth-badge">
              {#if effectiveGitAuth === 'https'}
                {i18n.t('sync.gitAuthDetectedHttps')}
              {:else if effectiveGitAuth === 'ssh'}
                {i18n.t('sync.gitAuthDetectedSsh')}
              {:else if effectiveGitAuth === 'oauth_github'}
                {i18n.t('sync.gitAuthOAuthActive', { provider: 'GitHub' })}
              {:else if effectiveGitAuth === 'oauth_gitlab'}
                {i18n.t('sync.gitAuthOAuthActive', { provider: 'GitLab' })}
              {:else}
                {i18n.t('sync.gitAuthDetectedNone')}
              {/if}
            </span>
          </div>
          <input
            id="cs-remote-url"
            type="text"
            bind:value={gitRemoteUrl}
            oninput={markDirty}
            autocorrect="off"
            autocapitalize="none"
            spellcheck="false"
            placeholder={i18n.t('sync.gitRepoUrlPlaceholder')}
            class="input"
          />
          <span class="help">{i18n.t('sync.gitRepoUrlHint')}</span>
        </div>

        {#if effectiveGitAuth === 'https'}
          <div class="field">
            <div class="label-row">
              <label for="cs-r-pass" class="lbl">{i18n.t('sync.gitTokenLabel')}</label>
              {#if gitHttpsSaved && !gitRemotePassword}
                <span class="saved-inline">
                  {i18n.t('sync.gitHttpsSavedHint')}
                  <button
                    type="button"
                    class="link-btn"
                    disabled={secretBusy}
                    onclick={() => void clearGitHttpsSecret()}
                  >
                    {i18n.t('sync.gitHttpsClear')}
                  </button>
                </span>
              {/if}
            </div>
            <div class="input-with-action">
              <input
                id="cs-r-pass"
                type={showGitToken ? 'text' : 'password'}
                bind:value={gitRemotePassword}
                oninput={markDirty}
                autocomplete="off"
                placeholder={i18n.t('sync.gitTokenPlaceholder')}
                class="input"
              />
              <button
                type="button"
                class="btn-secondary icon-toggle"
                aria-pressed={showGitToken}
                aria-label={showGitToken ? i18n.t('sync.hidePassword') : i18n.t('sync.showPassword')}
                onclick={() => {
                  showGitToken = !showGitToken;
                }}
              >
                {#if showGitToken}
                  <EyeOff size={14} aria-hidden="true" />
                {:else}
                  <Eye size={14} aria-hidden="true" />
                {/if}
              </button>
            </div>
          </div>
        {:else if effectiveGitAuth === 'ssh'}
          <div class="field">
            <label for="cs-ssh-key" class="lbl">{i18n.t('sync.gitSshKeyLabel')}</label>
            <div class="input-with-action">
              <input
                id="cs-ssh-key"
                type="text"
                bind:value={gitSshKeyPath}
                oninput={markDirty}
                autocorrect="off"
                autocapitalize="none"
                spellcheck="false"
                placeholder="~/.ssh/id_ed25519"
                class="input"
              />
              <button type="button" class="btn-secondary" onclick={() => void pickGitSshKey()}>
                <FolderOpen size={14} aria-hidden="true" />
                {i18n.t('sync.gitSshKeyBrowse')}
              </button>
            </div>
          </div>
          <div class="field">
            <label for="cs-ssh-pp" class="lbl">{i18n.t('sync.gitSshPassphraseLabel')}</label>
            <input
              id="cs-ssh-pp"
              type="password"
              bind:value={gitSshPassphrase}
              oninput={markDirty}
              autocomplete="off"
              class="input"
            />
          </div>
        {:else if effectiveGitAuth === 'oauth_github' || effectiveGitAuth === 'oauth_gitlab'}
          <div class="oauth-active-bar">
            <span>
              {i18n.t('sync.gitAuthOAuthActive', {
                provider: effectiveGitAuth === 'oauth_github' ? 'GitHub' : 'GitLab',
              })}
            </span>
            <button
              type="button"
              class="btn-secondary"
              onclick={() => {
                gitAuthMode = 'none';
                markDirty();
              }}
            >
              {i18n.t('sync.gitAuthSwitchAuto')}
            </button>
          </div>
        {/if}

        <details class="sync-details">
          <summary>{i18n.t('sync.gitAdvancedSummary')}</summary>
          <div class="details-body field-stack">
            <div class="grid-2">
              <div class="field">
                <label for="cs-remote-branch" class="lbl">{i18n.t('sync.gitBranchLabel')}</label>
                <input
                  id="cs-remote-branch"
                  type="text"
                  bind:value={gitRemoteBranch}
                  oninput={markDirty}
                  autocorrect="off"
                  autocapitalize="none"
                  spellcheck="false"
                  class="input"
                />
              </div>
              <div class="field">
                <label for="cs-r-user" class="lbl">{i18n.t('sync.gitHttpsUserLabel')}</label>
                <input
                  id="cs-r-user"
                  type="text"
                  bind:value={gitRemoteUser}
                  oninput={markDirty}
                  autocorrect="off"
                  autocapitalize="none"
                  spellcheck="false"
                  placeholder={i18n.t('sync.gitHttpsUserPlaceholder')}
                  class="input"
                />
              </div>
            </div>
            <p class="help">{i18n.t('sync.gitBranchHint')}</p>

            <div class="grid-2">
              <div class="field">
                <label for="cs-ssh-port" class="lbl">{i18n.t('sync.gitSshPort')}</label>
                <input
                  id="cs-ssh-port"
                  type="number"
                  min="1"
                  max="65535"
                  bind:value={gitSshPort}
                  oninput={markDirty}
                  class="input tabular-nums"
                />
              </div>
              <div class="field">
                <label for="cs-repo" class="lbl">{i18n.t('sync.gitLocalPathLabel')}</label>
                <input
                  id="cs-repo"
                  type="text"
                  bind:value={gitRepoPath}
                  oninput={markDirty}
                  autocorrect="off"
                  autocapitalize="none"
                  spellcheck="false"
                  placeholder={i18n.t('sync.gitLocalPathPlaceholder')}
                  class="input"
                />
              </div>
            </div>

            <div class="grid-2">
              <div class="field">
                <label for="cs-author-name" class="lbl">{i18n.t('sync.gitAuthorNameLabel')}</label>
                <input id="cs-author-name" type="text" bind:value={gitAuthorName} oninput={markDirty} class="input" />
              </div>
              <div class="field">
                <label for="cs-author-email" class="lbl">{i18n.t('sync.gitAuthorEmailLabel')}</label>
                <input id="cs-author-email" type="email" bind:value={gitAuthorEmail} oninput={markDirty} class="input" />
              </div>
            </div>

            <div class="sub-block">
              <div class="lbl">{i18n.t('sync.gitOAuthSection')}</div>
              <div class="grid-2">
                <div class="field">
                  <label for="cs-auth-mode" class="lbl">Mode</label>
                  <select id="cs-auth-mode" bind:value={gitAuthMode} onchange={markDirty} class="select">
                    <option value="none">Auto (HTTPS / SSH)</option>
                    <option value="https">Force HTTPS Token</option>
                    <option value="ssh">Force SSH Key</option>
                    <option value="oauth_github">GitHub OAuth (device)</option>
                    <option value="oauth_gitlab">GitLab OAuth (device)</option>
                  </select>
                </div>
                {#if gitAuthMode === 'oauth_github'}
                  <div class="field">
                    <label class="lbl" for="cs-github-client">GitHub OAuth client id</label>
                    <input
                      id="cs-github-client"
                      bind:value={githubOAuthClientId}
                      oninput={markDirty}
                      class="input"
                      placeholder="GitHub OAuth App client id"
                    />
                  </div>
                {:else if gitAuthMode === 'oauth_gitlab'}
                  <div class="field">
                    <label class="lbl" for="cs-gitlab-client">GitLab OAuth application id</label>
                    <input id="cs-gitlab-client" bind:value={gitlabOAuthClientId} oninput={markDirty} class="input" />
                  </div>
                {/if}
              </div>
              {#if gitAuthMode === 'oauth_gitlab'}
                <div class="field">
                  <label class="lbl" for="cs-gitlab-base">GitLab base URL</label>
                  <input id="cs-gitlab-base" bind:value={gitlabOAuthBaseUrl} oninput={markDirty} class="input" />
                </div>
              {/if}
              {#if gitAuthMode === 'oauth_github' || gitAuthMode === 'oauth_gitlab'}
                <div class="oauth-row">
                  <button
                    type="button"
                    class="btn-secondary"
                    disabled={busy}
                    onclick={() => void startOAuthDevice(gitAuthMode === 'oauth_github' ? 'github' : 'gitlab')}
                  >
                    Sign in (device flow)
                  </button>
                  <button
                    type="button"
                    class="btn-secondary"
                    disabled={busy}
                    onclick={() => void clearOAuth(gitAuthMode === 'oauth_github' ? 'github' : 'gitlab')}
                  >
                    Clear token
                  </button>
                </div>
                {#if oauthDevice}
                  {@const safeVerificationUri = safeHttpsUrl(oauthDevice.verificationUri)}
                  <div class="oauth-hint">
                    Open
                    {#if safeVerificationUri}
                      <a
                        href={safeVerificationUri}
                        target="_blank"
                        rel="noopener noreferrer"
                        onclick={(e) => {
                          e.preventDefault();
                          void openExternalUrl(safeVerificationUri);
                        }}
                      >
                        {safeVerificationUri}
                      </a>
                    {:else}
                      <span>{oauthDevice.verificationUri}</span>
                    {/if}
                    and enter code <strong>{oauthDevice.userCode}</strong>
                  </div>
                {/if}
              {/if}
            </div>
          </div>
        </details>
      </div>
    {:else if backend === 'webdav'}
      <div class="field-stack">
        <div class="field">
          <label for="cs-url" class="lbl">HTTPS Base URL</label>
          <input
            id="cs-url"
            type="url"
            pattern="https://.*"
            bind:value={webdavUrl}
            oninput={markDirty}
            autocorrect="off"
            autocapitalize="none"
            spellcheck="false"
            placeholder="https://webdav.example.com/aerotab"
            class="input"
          />
        </div>
        <div class="grid-2">
          <div class="field">
            <label for="cs-user" class="lbl">Username (optional)</label>
            <input
              id="cs-user"
              type="text"
              bind:value={webdavUser}
              oninput={markDirty}
              autocorrect="off"
              autocapitalize="none"
              spellcheck="false"
              class="input"
            />
          </div>
          <div class="field">
            <label for="cs-pw" class="lbl">Password (optional)</label>
            <input id="cs-pw" type="password" bind:value={webdavPassword} oninput={markDirty} class="input" />
          </div>
        </div>
      </div>
    {:else if backend === 's3'}
      <div class="field-stack">
        <div class="field">
          <label class="lbl" for="s3-endpoint">HTTPS endpoint</label>
          <input
            id="s3-endpoint"
            type="url"
            pattern="https://.*"
            class="input"
            bind:value={s3Endpoint}
            oninput={markDirty}
            autocorrect="off"
            autocapitalize="none"
            spellcheck="false"
            placeholder="https://s3.example.com"
          />
        </div>
        <div class="grid-2">
          <div class="field">
            <label class="lbl" for="s3-region">Region</label>
            <input id="s3-region" class="input" bind:value={s3Region} oninput={markDirty} />
          </div>
          <div class="field">
            <label class="lbl" for="s3-bucket">Bucket</label>
            <input id="s3-bucket" class="input" bind:value={s3Bucket} oninput={markDirty} />
          </div>
        </div>
        <div class="grid-2">
          <div class="field">
            <label class="lbl" for="s3-access">Access key ID</label>
            <input id="s3-access" class="input" bind:value={s3AccessKey} oninput={markDirty} autocomplete="off" />
          </div>
          <div class="field">
            <label class="lbl" for="s3-secret">Secret access key</label>
            <input
              id="s3-secret"
              class="input"
              type="password"
              bind:value={s3SecretKey}
              oninput={markDirty}
              autocomplete="new-password"
            />
          </div>
        </div>
        <details class="sync-details">
          <summary>{i18n.t('sync.s3AdvancedSummary')}</summary>
          <div class="details-body field-stack">
            <div class="grid-2">
              <div class="field">
                <label class="lbl" for="s3-prefix">Prefix</label>
                <input id="s3-prefix" class="input" bind:value={s3Prefix} oninput={markDirty} />
              </div>
              <div class="field">
                <label class="lbl" for="s3-token">Session token (optional)</label>
                <input
                  id="s3-token"
                  class="input"
                  type="password"
                  bind:value={s3SessionToken}
                  oninput={markDirty}
                  autocomplete="off"
                />
              </div>
            </div>
            <label class="autosync-label">
              <input type="checkbox" bind:checked={s3PathStyle} onchange={markDirty} />
              <span>Path style</span>
            </label>
            <p class="help">{i18n.t('sync.cloudPermissions')}</p>
          </div>
        </details>
      </div>
    {:else}
      <div class="field-stack">
        <div class="field">
          <label class="lbl" for="drive-client">OAuth client ID</label>
          <div class="input-with-action">
            <input
              id="drive-client"
              class="input"
              bind:value={driveClientId}
              oninput={markDirty}
              autocorrect="off"
              autocapitalize="none"
              spellcheck="false"
            />
            <button
              type="button"
              class="btn-secondary"
              disabled={busy || !driveClientId.trim()}
              onclick={() => void authorizeDrive()}
            >
              {i18n.t('sync.cloudAuthorize')}
            </button>
          </div>
        </div>
        <div class="field">
          <label class="lbl" for="drive-client-secret">OAuth client secret</label>
          <input
            id="drive-client-secret"
            type="password"
            class="input"
            bind:value={driveClientSecret}
            placeholder="Google Desktop OAuth client secret"
            autocomplete="off"
            autocorrect="off"
            autocapitalize="none"
            spellcheck="false"
          />
        </div>
        <details class="sync-details">
          <summary>{i18n.t('sync.driveAdvancedSummary')}</summary>
          <div class="details-body field-stack">
            <div class="field">
              <label class="lbl" for="drive-prefix">Prefix</label>
              <input id="drive-prefix" class="input" bind:value={drivePrefix} oninput={markDirty} />
            </div>
            <p class="help">{i18n.t('sync.driveRegistration')}</p>
          </div>
        </details>
      </div>
    {/if}

    {#if cloudPreview}
      <p class="help tabular-nums">
        {i18n.t('sync.cloudPreview', { count: cloudPreview.objects, bytes: cloudPreview.bytes })}
      </p>
    {/if}

    <div class="master-divider">
      <div class="field">
        <div class="label-row">
          <label for="cs-mp" class="lbl inline-label">
            <ShieldCheck size={13} aria-hidden="true" />
            <span>{i18n.t('sync.masterPasswordLabel')}</span>
          </label>
          {#if masterSecretSaved && !masterPassword}
            <span class="saved-inline">
              {i18n.t('sync.masterPasswordSavedHint')}
              <button
                type="button"
                class="link-btn"
                disabled={secretBusy}
                onclick={() => void clearMasterSecret()}
              >
                {i18n.t('sync.masterPasswordForget')}
              </button>
            </span>
          {/if}
        </div>
        <div class="input-with-action">
          <input
            id="cs-mp"
            type={showMasterPassword ? 'text' : 'password'}
            bind:value={masterPassword}
            oninput={() => {
              firstSyncApproved = false;
              approvedTarget = '';
              void rpc.call('sync.stopAutoSync', {}).catch(() => {});
            }}
            autocomplete="current-password"
            placeholder={i18n.t('sync.masterPasswordPlaceholder')}
            class="input"
          />
          <button
            type="button"
            class="btn-secondary icon-toggle"
            aria-pressed={showMasterPassword}
            aria-label={showMasterPassword ? i18n.t('sync.hidePassword') : i18n.t('sync.showPassword')}
            onclick={() => {
              showMasterPassword = !showMasterPassword;
            }}
          >
            {#if showMasterPassword}
              <EyeOff size={14} aria-hidden="true" />
            {:else}
              <Eye size={14} aria-hidden="true" />
            {/if}
          </button>
        </div>
        <span class="help">{i18n.t('sync.masterPasswordHelp')}</span>
      </div>

      <div class="card-actions">
        <button type="submit" class="btn-primary" disabled={busy}>
          {busy ? i18n.t('sync.testingAndConnecting') : i18n.t('sync.testAndConnect')}
        </button>
      </div>
    </div>
  </form>

  <!-- Card 3: Sync Content -->
  <section class="sync-card" aria-labelledby="sync-content-heading">
    <fieldset class="groups-fieldset">
      <legend id="sync-content-heading" class="card-title">{i18n.t('sync.cardContentTitle')}</legend>
      <div class="group-grid">
        {#each syncGroups as group (group)}
          <label
            class="group-card"
            class:enabled={enabledGroups[group]}
            class:credentials={group === 'Credentials'}
          >
            <input
              type="checkbox"
              checked={enabledGroups[group]}
              onchange={(e) => {
                void setGroupEnabled(group, (e.currentTarget as HTMLInputElement).checked);
              }}
            />
            <span class="group-main">
              <span class="group-title">{groupLabel(group)}</span>
              <span class="group-desc">{groupDescription(group)}</span>
            </span>
          </label>
        {/each}
      </div>
    </fieldset>
    <p class="help">{i18n.t('sync.credentialsOptInHint')}</p>

    {#if enabledGroups.Credentials}
      <div class="vault-box">
        <div class="label-row">
          <span class="lbl">{i18n.t('sync.vaultSectionTitle')}</span>
          <span class="text-[12px] text-[var(--color-fg-muted)]">
            {#if vaultStatus.unlocked}
              <span class="text-[var(--color-accent)]">{i18n.t('sync.vaultStatusUnlocked')}</span>
            {:else if vaultStatus.initialized}
              <span>{i18n.t('sync.vaultStatusLocked')}</span>
            {:else}
              <span>{i18n.t('sync.vaultStatusNotInitialized')}</span>
            {/if}
          </span>
        </div>
        <p class="help">{i18n.t('sync.vaultSectionHelp')}</p>

        {#if !vaultStatus.initialized}
          <div class="grid-2">
            <div class="field">
              <label for="cs-vault-pw-init" class="lbl">{i18n.t('sync.vaultPassword')}</label>
              <input id="cs-vault-pw-init" type="password" bind:value={vaultPassword} class="input" />
            </div>
            <div class="field">
              <label for="cs-vault-pw2" class="lbl">{i18n.t('sync.vaultPasswordConfirm')}</label>
              <input id="cs-vault-pw2" type="password" bind:value={vaultConfirmPassword} class="input" />
            </div>
          </div>
          <button
            type="button"
            class="btn-secondary mt-2"
            disabled={vaultBusy}
            onclick={() => void initializeVaultForSync()}
          >
            {i18n.t('sync.vaultInitialize')}
          </button>
        {:else}
          <div class="input-with-action">
            <input
              id="cs-vault-pw"
              type="password"
              bind:value={vaultPassword}
              aria-label={i18n.t('sync.vaultPassword')}
              class="input"
              placeholder={i18n.t('sync.vaultPasswordPlaceholder')}
            />
            <button type="button" class="btn-secondary" disabled={vaultBusy} onclick={() => void unlockVaultNow()}>
              {i18n.t('sync.vaultUnlock')}
            </button>
            <button
              type="button"
              class="btn-secondary"
              disabled={vaultBusy || !vaultStatus.unlocked}
              onclick={() => void lockVaultForSync()}
            >
              {i18n.t('sync.vaultLock')}
            </button>
          </div>
        {/if}
        {#if vaultInfo}
          <p class="help mt-1">{vaultInfo}</p>
        {/if}
      </div>
    {/if}
  </section>

  <!-- Unified Advanced & Maintenance Disclosure -->
  <details class="sync-details advanced-card">
    <summary>{i18n.t('sync.advancedMaintenance')}</summary>
    <div class="details-body field-stack">
      {#if configured && protocol >= 2}
        <div class="adv-section">
          <div class="section-h">{i18n.t('sync.capacityTitle')}</div>
          <div class="text-[12px] text-[var(--color-fg-muted)] tabular-nums">
            {i18n.t('sync.oplogOwnSeq')}: <code>{ownSeq ?? 0}</code>
            {#if lastOplog}
              &middot; ↑{formatBytes(lastOplog.bytesUploaded)}
              &middot; ↓{formatBytes(lastOplog.bytesDownloaded)}
              &middot; ops {lastOplog.opsApplied ?? 0}
              {#if lastOplog.snapshotUsed}&middot; {i18n.t('sync.oplogSnapshotUsed')}{/if}
              {#if lastOplog.compacted}&middot; {i18n.t('sync.oplogCompacted')}{/if}
            {/if}
          </div>
          {#if cursors && Object.keys(cursors).length > 0}
            <div class="font-mono text-[11px] max-h-24 overflow-auto border border-[var(--color-border-soft)] rounded px-2 py-1 tabular-nums">
              {#each Object.entries(cursors) as [id, seq] (id)}
                <div>{id.slice(0, 8)}… → {seq}</div>
              {/each}
            </div>
          {/if}
          <div class="flex gap-2 flex-wrap pt-1">
            <button type="button" class="btn-secondary" disabled={busy} onclick={() => void refreshCapacity()}>
              {i18n.t('sync.capacityRefresh')}
            </button>
            <button type="button" class="btn-secondary" disabled={busy} onclick={() => void compactNow()}>
              {i18n.t('sync.compactNow')}
            </button>
            <button type="button" class="btn-secondary" disabled={busy} onclick={() => void purgeV1()}>
              {i18n.t('sync.purgeV1')}
            </button>
          </div>
          {#if capacity}
            <div class="capacity-grid tabular-nums">
              <div>{i18n.t('sync.capacityWorktree')}: <strong>{formatBytes(capacity.worktreeBytes)}</strong></div>
              <div>.git: <strong>{capacity.gitBytes === null ? '—' : formatBytes(capacity.gitBytes)}</strong></div>
              <div>{i18n.t('sync.capacityTotal')}: <strong>{formatBytes(capacity.totalBytes)}</strong></div>
              <div>
                ops: {capacity.opFiles} / {formatBytes(capacity.opBytes)} · snapshots: {capacity.snapshotFiles} / {formatBytes(capacity.snapshotBytes)}
              </div>
              <div>
                commits: <strong>{capacity.commits ?? '—'}</strong>
                {#if capacity.autoSquashThreshold}
                  ({i18n.t('sync.capacityThreshold', { count: capacity.autoSquashThreshold })})
                {/if}
              </div>
            </div>
            <p class="help">{i18n.t('sync.capacityScope')}</p>
            {#if kindLive === 'git'}
              {#if !capacity.historyRewriteAllowed}
                <p class="help">{i18n.t('sync.capacityNonDedicatedNote')}</p>
              {:else}
                <div class="sub-block field-stack">
                  <p class="help">{i18n.t('sync.rewriteHelp')} ({capacity.branch ?? '—'})</p>
                  <label for="sync-rewrite-confirm" class="lbl">REWRITE SYNC HISTORY</label>
                  <div class="input-with-action">
                    <input id="sync-rewrite-confirm" class="input" bind:value={rewriteConfirmation} autocomplete="off" />
                    <button
                      type="button"
                      class="btn-secondary"
                      disabled={busy || !capacity.historyRewriteAllowed || !capacity.headOid || rewriteConfirmation !== 'REWRITE SYNC HISTORY'}
                      onclick={() => void rewriteHistory()}
                    >
                      {i18n.t('sync.rewriteAction')}
                    </button>
                  </div>
                </div>
              {/if}
            {/if}
          {/if}
          {#if protocol === 2}
            <p class="help">{i18n.t('sync.oplogHelp')}</p>
          {/if}
        </div>
      {/if}

      <div class="adv-section">
        <div class="label-row">
          <span class="section-h">{i18n.t('sync.historyTitle')}</span>
          <button
            type="button"
            class="btn-secondary text-[11px] py-1 px-2"
            disabled={syncHistory.length === 0}
            onclick={() => void clearSyncHistory()}
          >
            <Trash2 size={12} aria-hidden="true" />
            {i18n.t('sync.historyClear')}
          </button>
        </div>
        {#if syncHistory.length === 0}
          <p class="help">{i18n.t('sync.historyEmpty')}</p>
        {:else}
          <div class="sync-history-table">
            <table>
              <thead>
                <tr>
                  <th>{i18n.t('sync.historyColTime')}</th>
                  <th>{i18n.t('sync.historyColTrigger')}</th>
                  <th>{i18n.t('sync.historyColResult')}</th>
                  <th>{i18n.t('sync.historyColStats')}</th>
                </tr>
              </thead>
              <tbody class="tabular-nums">
                {#each syncHistory as row (row.id)}
                  <tr class:sync-history-err={!row.ok}>
                    <td>{new Date(row.at_ms).toLocaleString()}</td>
                    <td>{row.trigger === 'auto' ? i18n.t('sync.historyTriggerAuto') : i18n.t('sync.historyTriggerManual')}</td>
                    <td>
                      {#if row.ok}
                        <span class="text-[var(--color-success)]">{i18n.t('sync.historyOk')}</span>
                      {:else}
                        <span class="text-[var(--color-danger)]" title={row.error ?? ''}>{i18n.t('sync.historyFailed')}</span>
                      {/if}
                    </td>
                    <td class="text-[11px]">
                      {#if row.ok}
                        +{row.pushed} / ↓{row.pulled} / ⇄{row.merged} / ={row.unchanged}
                      {:else}
                        <span class="truncate max-w-[200px] inline-block align-bottom" title={row.error}>{row.error}</span>
                      {/if}
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </div>

      {#if configured && protocol === 2}
        <div class="adv-section">
          <p class="help">{i18n.t('sync.v3MigrationHelp')}</p>
          <button type="button" class="btn-secondary" disabled={busy} onclick={() => void migrateV3()}>
            {i18n.t('sync.v3Migrate')}
          </button>
        </div>
      {/if}

      {#if configured && protocol === 3}
        <div class="adv-section">
          <div class="label-row">
            <span class="section-h">Protocol v3</span>
            <button type="button" class="btn-secondary" onclick={() => void refreshPeers()}>
              {i18n.t('sync.v3Devices')}
            </button>
          </div>
          <p class="help">{i18n.t('sync.v3MaintenanceHelp')}</p>
          {#each peers as peer (peer.id)}
            <div class="peer-row">
              <code>{peer.id}</code>
              <span>{peer.retired ? i18n.t('sync.v3Retired') : ''}</span>
              {#if peer.retired && peer.self}
                <button type="button" class="btn-secondary" disabled={busy} onclick={() => void rejoinDevice()}>
                  {i18n.t('sync.v3Rejoin')}
                </button>
              {/if}
              {#if !peer.retired && !peer.self}
                <button type="button" class="btn-secondary" disabled={busy} onclick={() => void retirePeer(peer.id)}>
                  {i18n.t('sync.v3Retire')}
                </button>
              {/if}
            </div>
          {/each}
        </div>
      {/if}

      <div class="adv-section field-stack">
        <div class="section-h">{i18n.t('sync.recoveryTitle')}</div>
        <div class="flex gap-2 flex-wrap">
          <button type="button" class="btn-secondary" disabled={busy} onclick={() => void inspectRecovery()}>
            {i18n.t('sync.recoveryInspect')}
          </button>
          {#if configured}
            <button type="button" class="btn-secondary" disabled={busy} onclick={() => void inspectMaintenance()}>
              {i18n.t('sync.pendingInspect')}
            </button>
          {/if}
        </div>
        {#if recoveryError}
          <p role="alert" class="text-[var(--color-danger)]">{recoveryError}</p>
        {/if}
        {#if recoveryArchive.available}
          <p>{i18n.t('sync.recoverySummary', { count: recoveryArchive.records ?? 0, groups: (recoveryArchive.groups ?? []).join(', ') })}</p>
          <p class="help">{i18n.t('sync.recoveryCiphertext')}</p>
          <div class="flex gap-2 flex-wrap">
            <button type="button" class="btn-secondary" disabled={busy} onclick={() => void exportRecovery()}>
              {i18n.t('sync.recoveryExport')}
            </button>
          </div>
          <div class="input-with-action">
            <input
              bind:value={recoveryConfirm}
              aria-label={i18n.t('sync.recoveryPhrase')}
              autocomplete="off"
              spellcheck="false"
              placeholder="RESTORE LOCAL RECOVERY"
              class="input"
            />
            <button
              type="button"
              class="btn-secondary"
              disabled={busy || recoveryConfirm !== 'RESTORE LOCAL RECOVERY'}
              onclick={() => void restoreRecovery()}
            >
              {i18n.t('sync.recoveryRestore')}
            </button>
          </div>
        {:else}
          <p class="help">{i18n.t('sync.recoveryUnavailable')}</p>
        {/if}

        <div class="grid-2">
          <div class="field">
            <label for="cs-statedir" class="lbl">State directory (optional)</label>
            <input
              id="cs-statedir"
              bind:value={stateDir}
              oninput={markDirty}
              placeholder="(default: device-local settings storage)"
              class="input"
            />
          </div>
          <div class="field">
            <label for="cs-keyring-account" class="lbl">Keyring account (optional)</label>
            <input id="cs-keyring-account" bind:value={keyringAccount} placeholder="default: sync.master" class="input" />
          </div>
        </div>
        <p class="help">{i18n.t('sync.localStateHelp')}</p>
      </div>

      <details class="sync-details">
        <summary>{i18n.t('sync.localRecordsSummary')}</summary>
        <div class="details-body field-stack">
          <div class="grid grid-cols-[160px_1fr_auto] gap-2 items-end">
            <div class="field">
              <label for="cs-inspector-group" class="lbl">Group</label>
              <select id="cs-inspector-group" bind:value={inspectorGroup} class="select">
                {#each syncGroups as group (group)}
                  <option value={group}>{group}</option>
                {/each}
              </select>
            </div>
            <div class="field">
              <label for="cs-inspector-id" class="lbl">Record id</label>
              <input
                id="cs-inspector-id"
                bind:value={inspectorId}
                class="input"
                placeholder="uuid"
                list="cs-sync-records"
              />
              <datalist id="cs-sync-records">
                {#each inspectorIds as id (id)}
                  <option value={id}></option>
                {/each}
              </datalist>
            </div>
            <button
              type="button"
              class="btn-secondary"
              disabled={inspectorBusy || !configured}
              onclick={() => void listSyncRecords()}
            >
              <RefreshCw size={12} aria-hidden="true" />
              List
            </button>
          </div>
          {#if inspectorIds.length > 0}
            <div class="border border-[var(--color-border-soft)] rounded divide-y divide-[var(--color-border-soft)] max-h-28 overflow-auto">
              {#each inspectorIds as id (id)}
                <button
                  type="button"
                  class="w-full text-left px-2 py-1 text-[11px] font-mono hover:bg-[var(--color-panel-2)]"
                  onclick={() => {
                    inspectorId = id;
                    void readSyncRecord(id);
                  }}
                >
                  {id}
                </button>
              {/each}
            </div>
          {/if}
          <label for="cs-inspector-payload" class="lbl">Payload text</label>
          <textarea
            id="cs-inspector-payload"
            bind:value={inspectorPayload}
            rows="4"
            class="input font-mono text-[11px]"
            placeholder="Read a record, or enter text to write as a local sync payload"
          ></textarea>
          <div class="flex gap-2 items-center flex-wrap">
            <button
              type="button"
              class="btn-secondary"
              disabled={inspectorBusy || !configured || !inspectorId.trim()}
              onclick={() => void readSyncRecord()}
            >
              Read
            </button>
            <button
              type="button"
              class="btn-secondary"
              disabled={inspectorBusy || !configured || !inspectorId.trim()}
              onclick={() => void writeSyncRecord()}
            >
              Write
            </button>
            <button
              type="button"
              class="btn-secondary"
              disabled={inspectorBusy || !configured || !inspectorId.trim()}
              onclick={() => void deleteSyncRecord()}
            >
              Delete
            </button>
            {#if inspectorStatus}
              <span class="text-[12px] text-[var(--color-fg-muted)]">{inspectorStatus}</span>
            {/if}
          </div>
        </div>
      </details>
    </div>
  </details>
</div>

<style>
  .sync-page {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .sync-header h2 {
    margin: 0;
  }

  .sync-card {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 16px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-md);
    background: var(--color-bg-soft);
  }

  .card-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .status-title-row {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .card-title {
    margin: 0;
    padding: 0;
    font-size: 13px;
    font-weight: 600;
    color: var(--color-fg);
    text-transform: none;
    letter-spacing: normal;
  }

  .status-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 8px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 600;
    border: 1px solid var(--color-border-soft);
  }

  .status-pill.ok {
    color: var(--color-success);
    border-color: color-mix(in oklab, var(--color-success) 45%, var(--color-border-soft));
    background: color-mix(in oklab, var(--color-success) 10%, transparent);
  }

  .status-pill.idle {
    color: var(--color-fg-muted);
    background: var(--color-panel-2);
  }

  .status-meta {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    font-size: 12px;
    color: var(--color-fg-muted);
  }

  .autosync-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    padding-top: 4px;
    border-top: 1px solid var(--color-border-soft);
  }

  .autosync-label {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    font-size: 12.5px;
  }

  .autosync-minutes {
    width: 72px;
    text-align: center;
  }

  .autosync-unit {
    font-size: 12.5px;
    color: var(--color-fg-muted);
  }

  .sync-feedback {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    font-size: 12px;
    line-height: 1.45;
    border: 1px solid var(--color-border-soft);
    background: var(--color-panel-2);
    color: var(--color-fg-muted);
  }

  .sync-feedback.ok {
    color: var(--color-success);
    border-color: color-mix(in oklab, var(--color-success) 45%, var(--color-border-soft));
    background: color-mix(in oklab, var(--color-success) 10%, transparent);
  }

  .sync-feedback.err {
    color: var(--color-danger);
    border-color: color-mix(in oklab, var(--color-danger) 50%, var(--color-border-soft));
    background: var(--color-danger-soft);
  }

  .maintenance-alert {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid color-mix(in oklab, var(--color-warning) 50%, var(--color-border-soft));
    background: color-mix(in oklab, var(--color-warning) 10%, transparent);
    font-size: 12px;
  }

  .backend-fieldset,
  .groups-fieldset {
    border: 0;
    margin: 0;
    padding: 0;
    min-width: 0;
  }

  .backend-fieldset legend,
  .groups-fieldset legend {
    margin-bottom: 8px;
  }

  .backend-radios {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(120px, 1fr));
    gap: 8px;
  }

  .backend-pill {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    min-height: 36px;
    padding: 6px 10px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-panel-2);
    color: var(--color-fg-muted);
    cursor: pointer;
    font-weight: 500;
    transition: border-color var(--duration-fast, 150ms) ease, background-color var(--duration-fast, 150ms) ease;
  }

  .backend-pill input[type='radio'] {
    accent-color: var(--color-accent);
  }

  .backend-pill:has(input:focus-visible) {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: 2px;
  }

  .backend-pill.selected {
    color: var(--color-accent-text);
    background: var(--color-surface-selected);
    border-color: color-mix(in oklab, var(--color-accent) 55%, var(--color-border-soft));
    font-weight: 600;
  }

  .field-stack {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .field :global(input:user-invalid) {
    border-color: var(--color-danger);
  }

  .label-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .auth-badge {
    font-size: 11px;
    padding: 1px 7px;
    border-radius: 999px;
    background: var(--color-panel-2);
    border: 1px solid var(--color-border-soft);
    color: var(--color-accent-text);
  }

  .saved-inline {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 11.5px;
    color: var(--color-success);
  }

  .link-btn {
    border: 0;
    background: transparent;
    padding: 0;
    color: var(--color-fg-muted);
    text-decoration: underline;
    cursor: pointer;
    font-size: 11.5px;
  }

  .link-btn:hover:not(:disabled) {
    color: var(--color-danger);
  }

  .input-with-action {
    display: flex;
    gap: 6px;
    align-items: stretch;
  }

  .input-with-action .input {
    flex: 1 1 auto;
    min-width: 0;
  }

  .icon-toggle {
    flex-shrink: 0;
    min-width: 34px;
    padding-inline: 8px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  .grid-2 {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 10px;
  }

  .oauth-active-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--color-panel-2);
    border: 1px solid var(--color-border-soft);
    font-size: 12px;
  }

  .master-divider {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding-top: 12px;
    border-top: 1px solid var(--color-border-soft);
  }

  .inline-label {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }

  .card-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  .group-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 8px;
  }

  .group-card {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 9px 10px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-panel-2);
    color: var(--color-fg);
    cursor: pointer;
    transition: border-color var(--duration-fast, 150ms) ease;
  }

  .group-card.enabled {
    border-color: color-mix(in srgb, var(--color-accent) 55%, var(--color-border-soft));
  }

  .group-card.credentials.enabled {
    border-color: color-mix(in srgb, var(--color-danger) 55%, var(--color-border-soft));
  }

  .group-main {
    min-width: 0;
    display: grid;
    gap: 2px;
  }

  .group-title {
    font-size: 12.5px;
    font-weight: 600;
  }

  .group-desc {
    font-size: 11px;
    color: var(--color-fg-muted);
    line-height: 1.3;
  }

  .vault-box,
  .sub-block {
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--color-border-soft);
    background: var(--color-panel-2);
  }

  .sync-details {
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-panel);
  }

  .sync-details.advanced-card {
    border-radius: var(--radius-md);
    background: var(--color-bg-soft);
  }

  .sync-details > summary {
    list-style: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    cursor: pointer;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--color-fg);
    user-select: none;
  }

  .sync-details > summary::-webkit-details-marker {
    display: none;
  }

  .sync-details > summary::before {
    content: '▸';
    display: inline-block;
    font-size: 11px;
    color: var(--color-fg-muted);
    transition: rotate 0.18s ease;
  }

  .sync-details[open] > summary::before {
    rotate: 90deg;
  }

  .sync-details > summary:hover {
    background: var(--color-surface-hover);
  }

  .sync-details::details-content {
    interpolate-size: allow-keywords;
    overflow: clip;
    contain: layout;
  }

  .sync-details:not([open])::details-content {
    block-size: 0;
  }

  @media (prefers-reduced-motion: no-preference) {
    .sync-details::details-content {
      transition: block-size 0.22s ease-in-out, content-visibility 0.22s ease-in-out;
      transition-behavior: allow-discrete;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .sync-details > summary::before {
      transition: none;
    }
  }

  .details-body {
    padding: 12px;
    border-top: 1px solid var(--color-border-soft);
  }

  .adv-section {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-bottom: 10px;
    border-bottom: 1px solid var(--color-border-soft);
  }

  .adv-section:last-of-type {
    padding-bottom: 0;
    border-bottom: 0;
  }

  .capacity-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(170px, 1fr));
    gap: 6px 12px;
    font-size: 12px;
    color: var(--color-fg-muted);
  }

  .peer-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    font-size: 12px;
  }

  .oauth-row {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 8px;
  }

  .oauth-hint {
    margin-top: 6px;
    font-size: 12px;
    color: var(--color-fg-muted);
  }

  .sync-history-table {
    max-height: 220px;
    overflow: auto;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
  }

  .sync-history-table table {
    width: 100%;
    border-collapse: collapse;
    font-size: 11px;
  }

  .sync-history-table th,
  .sync-history-table td {
    padding: 6px 8px;
    text-align: left;
    border-bottom: 1px solid var(--color-border-soft);
  }

  .sync-history-table th {
    position: sticky;
    top: 0;
    background: var(--color-panel-2);
    color: var(--color-fg-muted);
    font-weight: 600;
  }

  .sync-history-table tr.sync-history-err td {
    background: color-mix(in srgb, var(--color-danger) 8%, transparent);
  }

  .tabular-nums {
    font-variant-numeric: tabular-nums;
  }

  :global(.spin-icon) {
    animation: sync-spin 1s linear infinite;
  }

  @keyframes sync-spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    :global(.spin-icon) {
      animation: none;
    }
  }
</style>
