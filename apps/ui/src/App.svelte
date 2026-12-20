<script lang="ts">
  import { onMount, onDestroy, tick, untrack } from 'svelte';
  import ResourceWorkspace from './components/hosts/ResourceWorkspace.svelte';
  import PrimaryNav from './components/PrimaryNav.svelte';
  import type { WorkspacePage } from './lib/workspacePages';
  import { getHostMonitoring } from './lib/hostMonitoring.svelte';
  import { snapshotSessionLayout, parseSessionLayout, instantiateLayout } from './lib/sessionLayout';
  import Workbench from './components/Workbench.svelte';
  import AIChat from './components/AIChat.svelte';
  import { aiPaneLabel, buildAiPaneDirectory } from './lib/aiPaneDirectory';
  import { incidentEvidenceLimit, type IncidentEvidence, type IncidentRecord, type InspectionPane } from './lib/operationsWorkbench';
  import { operationsMessages } from './lib/operationsMessages';
  import type { EventScene, SceneNode } from './lib/opsProject';
  import { sanitizeTroubleshootText, type TroubleshootEvidenceTarget, type TroubleshootSeed } from './lib/aiTroubleshoot';
  import HostSystemPanel from './components/HostSystemPanel.svelte';
  import type { SftpTerminalRequest } from './components/FileWorkspaceSide.svelte';
  import TabBar from './components/TabBar.svelte';
  import PaneGrid from './components/PaneGrid.svelte';
  import AppConfirmDialog from './components/AppConfirmDialog.svelte';
  import McpBatchApproval from './components/McpBatchApproval.svelte';
  import ProfileModal from './components/ProfileModal.svelte';
  import { appConfirm, appPrompt } from './lib/confirm.svelte';
  import VaultUnlockModal from './components/VaultUnlockModal.svelte';
  import SerialModal from './components/SerialModal.svelte';
  import CommandPalette, { type Action } from './components/CommandPalette.svelte';

  const lazyComponentCache = new Map<string, Promise<unknown>>();
  function loadLazy<T>(key: string, loader: () => Promise<{ default: T }>): Promise<{ default: T }> {
    let pending = lazyComponentCache.get(key);
    if (!pending) {
      pending = loader();
      lazyComponentCache.set(key, pending);
    }
    return pending as Promise<{ default: T }>;
  }
  import { parseQuickConnectAddress } from './lib/quickConnect';
  import type { PickerItem } from './components/ProfileSelector.svelte';
  import { selectClient, uuidv4 } from './lib/rpc';
  import { tabs, type PaneNode, type SplitDir, type SplitSide, type Tab } from './lib/tabs.svelte';
  import { applyStoredSettingsToUi } from './lib/applyStoredSettings';
  import { loadAppliedAppearance } from './lib/appliedAppearance';
  import { applyCustomCss, applyLigatures } from './lib/customCss';
  import { applyWindowSettings, getWindowSettings } from './lib/windowSettings';
  import { settingsCoord } from './lib/settingsStore.svelte';
  import { i18n } from './lib/i18n.svelte';
  import { categoryForStatus, diagnostics, exportDiagnosticPack, instrumentRpcClient, sanitizeMessage } from './lib/diagnostics.svelte';
  import type { HostStats, SessionMeta, SshProfileSpec, StoredProfile } from './lib/types';
  import { hotkeys, hotkeyLabel, isAiCopyShortcut, isEditableTarget, shouldDeferToTextInput } from './lib/hotkeys';
  import { quotePosixPath } from './lib/sftpFormatting';
  import { dispatchFitAllPanes, dispatchFocusPane } from './lib/focusPane';
  import { isOverlayBlockingInput, shouldAutoFocusTerminal } from './lib/modalFocus';
  import { focusTrace, focusWebviewDesktop } from './lib/desktopFocus';
  import {
    getWebEventsStatus,
    invokeTauri,
    listenTauriEvent,
    subscribeWebEventsStatus,
    type WebEventsStatus,
  } from './lib/tauriBridge';
  import { syncAerotabOverlayMarker } from './lib/overlayMarker';
  import { installPaneDragGlobalHandlers, subscribePanePointerDrop } from './lib/paneDrag';
  import { b64encode } from './lib/rpc';
  import { withRpcTimeout } from './lib/rpcTimeout';
  import { closeSessionsInBackground, markRemoteSession } from './lib/sessionClose';
  import { notifySessionsClosing } from './lib/sessionLifecycle';
  import { queueTabClose, queueTabsClose, type TabCloseSink } from './lib/tabCloseQueue';
  import { broadcastTargetIds } from './lib/broadcast';
  import {
    bootstrapSyncEngine,
    ensureSyncEngineConfigured,
    loadPersistedSyncSettings,
    selectedSyncGroups,
  } from './lib/syncConfig';
  import { bootstrapVault } from './lib/vaultBootstrap';
  import { profileVisualsStore } from './lib/profileVisualsStore.svelte';
  import { sshProfileFromSshConfig, type SshConfigEntry } from './lib/sshConfigJump';
  import { PROFILES_CHANGED } from './lib/profileEvents';
  import { getProfileCatalog } from './lib/profileCatalog.svelte';
  import { getNotesStore } from './lib/notes.svelte';
  import { IMPORT_CONNECTIONS_OPEN } from './lib/importConnections';
  import { profileEndpointLabel } from './lib/profileMeta';
  import { startHorizontalPanelResize } from './lib/panelResize';
  import {
    dockTargetFromState,
    fetchProfileDockTarget,
    isDockTargetLoading,
    isSshPane,
    resolveDockTargetState,
    resolveTabActivePane,
    type DockProfileCacheEntry,
    type SftpDockTarget,
  } from './lib/sftpDockTarget';
  import { transferTabBridge } from './lib/transferTabBridge.svelte';
  import type { LocalUploadTransferRequest, RemoteCrossTransferRequest } from './lib/sftpTransferTypes';
  import { sidebarFocus } from './lib/sidebarFocus.svelte';
  import { sessionEndedGate } from './lib/sessionEndedGate.svelte';
  import { terminalUi } from './lib/terminalUi.svelte';
  import {
    getSidebarProfileHandlers,
  } from './lib/sidebarProfileBridge';
  import {
    PROFILE_SIDEBAR_ACTION_IDS,
    runProfileSidebarAction,
    type ProfileSidebarActionKey,
  } from './lib/profileSidebarShortcuts';
  import { FolderOpen, LogOut, PanelLeftClose, PanelLeftOpen, PanelRightOpen, RefreshCw, SlidersHorizontal, X } from '@lucide/svelte';
  import logoUrl from './assets/logo.png';
  import WebAuthGate from './components/WebAuthGate.svelte';
  import {
    DEFAULT_DESKTOP_CAPABILITIES,
    DEFAULT_WEB_CAPABILITIES,
    fetchWebAuthStatus,
    getWebCapabilities,
    isDesktopRuntime,
    logoutWeb,
    setWebCapabilities,
    WEB_AUTH_REQUIRED_EVENT,
    type WebCapabilities,
  } from './lib/webCapabilities';

  const rpc = instrumentRpcClient(selectClient());
  const buildId = '0.4.0-pro-ui';
  type SettingsSectionId =
    | 'application'
    | 'appearance'
    | 'profiles'
    | 'terminal'
    | 'ai'
    | 'colorscheme'
    | 'configsync'
    | 'hotkeys'
    | 'plugins'
    | 'shell'
    | 'ssh'
    | 'vault'
    | 'window'
    | 'configfile';
  type StatusLevel = 'info' | 'error';
  interface StatusState {
    id: number;
    text: string;
    level: StatusLevel;
    expiresAt?: number;
  }
  let status = $state(i18n.t('app.status.idle'));
  let statusState = $state<StatusState>({ id: 0, text: i18n.t('app.status.idle'), level: 'info' });
  let statusSeq = 0;
  let statusTimer: ReturnType<typeof setTimeout> | null = null;
  let coreVersion = $state<string | null>(null);
  const isDesktop = isDesktopRuntime();
  let webAuthChecked = $state(isDesktop);
  let webAuthenticated = $state(isDesktop);
  let webWsStatus = $state<WebEventsStatus>(getWebEventsStatus());
  let webCapabilities = $state<WebCapabilities>(
    isDesktop ? DEFAULT_DESKTOP_CAPABILITIES : DEFAULT_WEB_CAPABILITIES,
  );
  let appHydrated = false;
  let authRequiredListener: (() => void) | null = null;
  let mobileNavOpen = $state(false);
  let hostStats = $state<HostStats | null>(null);
  let hostStatsStatus = $state<'idle' | 'loading' | 'ok' | 'unavailable'>('idle');
  let hostStatsEnabled = $state(true);
  let hostStatsIntervalSec = $state(30);
  let remoteDesktopDefaultMode = $state<'builtin' | 'external'>('builtin');
  let hostStatsPollHandle: number | null = null;
  let hostStatsSeq = 0;
  let hostStatsUpdatedAt = $state<number | null>(null);

  let profileModal: {
    open: (
      existing?: StoredProfile,
      options?: import('./components/ProfileModal.svelte').ProfileModalOpenOptions,
    ) => void;
  } | null = $state(null);
  let vaultUnlockModal: { open: () => Promise<void> } | null = $state(null);
  let serialModal: { open: () => Promise<void> } | null = $state(null);
  let sidebar: { refresh: () => Promise<void> } | null = $state(null);
  let settingsOpen = $state(false);
  let settingsInitialSection = $state<SettingsSectionId>('appearance');
  let settingsRev = $state(0);
  let paletteOpen = $state(false);
  let batchCommandOpen = $state(false);
  let importWizardOpen = $state(false);
  let pickerOpen = $state(false);
  let pickerConnecting = $state(false);
  import { openProfileConnection, reconnectRemotePane, retryProfileConnection, type ProfileSplitTarget } from './lib/profileConnection';
  const sharedCatalog = getProfileCatalog(rpc);
  let savedProfiles = $derived(sharedCatalog.profiles);
  $effect(() => { getHostMonitoring(rpc).setProfiles(savedProfiles); });
  let sessionWorkspaces = $state<SessionWorkspace[]>([]);
  let workspaceOpening = $state(false);
  const WORKSPACE_SESSION_TIMEOUT_MS = 20_000;
  let workspacePage = $state<WorkspacePage>('hosts');
  let filesWorkspace: { openEndpoint: (side: 'left' | 'right', profileId: string, path?: string) => void } | null = $state(null);
  let filesWorkspaceMounted = $state(false);
  let pendingFilesRightProfileId = $state<string | null>(null);
  $effect(() => {
    if (workspacePage === 'files') filesWorkspaceMounted = true;
  });
  $effect(() => {
    if (filesWorkspace && pendingFilesRightProfileId) {
      const id = pendingFilesRightProfileId;
      pendingFilesRightProfileId = null;
      filesWorkspace.openEndpoint('right', id);
    }
  });
  let sessionPanelVisible = $state({ notes: false, system: false });
  let aiVisible = $state(false);
  let opacityPopoverOpen = $state(false);
  let quickOpacity = $state(100);
  let launchedOpaque = $state(true);
  let opacityPopoverRef: HTMLDivElement | null = $state(null);

  function syncQuickOpacity() {
    const cur = getWindowSettings().opacity;
    if (typeof cur === 'number' && Number.isFinite(cur)) {
      quickOpacity = Math.round(Math.max(40, Math.min(100, cur)));
    }
  }

  function previewQuickOpacity(value: number) {
    const clamped = Math.round(Math.max(40, Math.min(100, value)));
    quickOpacity = clamped;
    applyWindowSettings({ ...getWindowSettings(), opacity: clamped });
  }

  async function commitQuickOpacity(value: number) {
    const clamped = Math.round(Math.max(40, Math.min(100, value)));
    quickOpacity = clamped;
    applyWindowSettings({ ...getWindowSettings(), opacity: clamped });
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'window' });
      const base = r.value && typeof r.value === 'object' ? { ...(r.value as Record<string, unknown>) } : {};
      const next = { ...base, opacity: clamped };
      await rpc.call('settings.set', { key: 'window', value: next });
      applyWindowSettings(next, { replace: true });
      settingsCoord.bumpRev();
    } catch (e) {
      onError(`window opacity save: ${(e as Error).message ?? String(e)}`);
    }
  }

  $effect(() => {
    syncQuickOpacity();
    const onSettingsChanged = (ev: Event) => {
      const detail = (ev as CustomEvent<unknown>).detail;
      if (!detail || detail === 'window') syncQuickOpacity();
    };
    document.addEventListener('aerotab:settings-changed', onSettingsChanged);
    return () => document.removeEventListener('aerotab:settings-changed', onSettingsChanged);
  });

  $effect(() => {
    if (!opacityPopoverOpen) return;
    const onDocPointerDown = (ev: PointerEvent) => {
      if (opacityPopoverRef && ev.target instanceof Node && !opacityPopoverRef.contains(ev.target)) {
        opacityPopoverOpen = false;
      }
    };
    const onDocKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') opacityPopoverOpen = false;
    };
    document.addEventListener('pointerdown', onDocPointerDown, true);
    document.addEventListener('keydown', onDocKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onDocPointerDown, true);
      document.removeEventListener('keydown', onDocKeyDown, true);
    };
  });
  let aiTroubleshootEnabled = $state(false);
  let troubleshootSeed = $state<TroubleshootSeed>();
  let troubleshootNonce = 0;
  const aiPaneDirectory = $derived(buildAiPaneDirectory(tabs.tabs, tabs.activeId));
  const operationsText = $derived(operationsMessages[i18n.resolvedLocale]);
  let operationsVisible = $state(false);
  let incident = $state<IncidentRecord>({ title: '', conclusion: '', evidence: [], steps: [] });
  const inspectionPanes = $derived.by<InspectionPane[]>(() => tabs.tabs.flatMap((tab, index) => tab.kind !== 'terminal' ? [] : tab.panes.flatMap((pane, paneIndex) => {
    if (!isSshPane(pane)) return [];
    const ssh = pane.sshProfile;
    const hostKey = pane.profileId ? `profile:${pane.profileId}`
      : ssh ? `inline:${JSON.stringify([ssh.host, ssh.port, ssh.user, ssh.proxy_id, ssh.jump_profile_ids, ssh.jump_via?.map(hop => [hop.host, hop.port, hop.user])])}`
        : `pane:${pane.id}`;
    const label = pane.connection ? `${index + 1}. ${tab.title} / #${paneIndex + 1} ${pane.title}`
      : aiPaneLabel(pane, aiPaneDirectory, i18n.resolvedLocale);
    return [{ id: pane.id, kind: 'Ssh', hostKey, hostLabel: ssh?.host ?? pane.title, label,
      pending: pane.connection?.status, profileId: pane.profileId }];
  })));
  function addIncidentEvidence(entry: IncidentEvidence) {
    if (incident.evidence.length >= incidentEvidenceLimit) return false;
    const text = Array.from(sanitizeTroubleshootText(entry.text)).slice(0, 4000).join('');
    if (!text) return false;
    incident.evidence.push({ label: sanitizeTroubleshootText(entry.label).slice(0, 240), text, source: entry.source, at: entry.at ?? Date.now() });
    operationsVisible = true;
    return true;
  }
  function showInspectionPane(id: string) {
    const tab = tabs.tabs.find(candidate => candidate.panes.some(pane => pane.id === id));
    if (!tab) return;
    if (tab.maximizedPaneId && tab.maximizedPaneId !== id) tabs.toggleMaximize(tab.id, tab.maximizedPaneId);
    tabs.focusPane(tab.id, id);
    requestAnimationFrame(() => dispatchFocusPane(id));
  }
  function stageAiTroubleshoot(id: string, text: string, evidence?: TroubleshootEvidenceTarget) {
    const source = aiPaneDirectory.find(entry => entry.id === id);
    if (!aiTroubleshootEnabled || !source) return;
    const preview = sanitizeTroubleshootText(text);
    if (!preview) return;
    troubleshootSeed = { id, text: preview, label: aiPaneLabel(source, aiPaneDirectory), nonce: ++troubleshootNonce, evidence };
    aiVisible = true;
  }
  function toggleSessionAuxiliary(panel: 'system' | 'notes') {
    if (!tabs.activeId) return;
    sessionPanelVisible = { ...sessionPanelVisible, [panel]: !sessionPanelVisible[panel] };
    requestAnimationFrame(() => {
      dispatchFitAllPanes(tabs.tabs.flatMap(tab => tab.panes.map(pane => pane.id)));
      focusActivePane();
    });
  }
  let observedActiveTab: string | null = null;
  let observedSessionIds = new Set<string>();
  // A new or explicitly activated tab reveals the workspace without unmounting it.
  $effect(() => {
    const active = tabs.activeId;
    const ids = tabs.tabs.flatMap(tab => tab.panes.map(pane => pane.id));
    const openedSession = ids.some(id => !observedSessionIds.has(id));
    if ((active && active !== observedActiveTab) || openedSession) workspacePage = 'sessions';
    const legacyTransfer = tabs.tabs.find(tab => tab.id === active && tab.kind === 'transfer');
    if (legacyTransfer) {
      const bootstrap = legacyTransfer.transferBootstrap;
      workspacePage = 'files';
      requestAnimationFrame(() => {
        if (bootstrap?.leftId) filesWorkspace?.openEndpoint('left', bootstrap.leftId);
        const right = bootstrap?.rightId ?? bootstrap?.rightProfileId;
        if (right) filesWorkspace?.openEndpoint('right', right);
        tabs.remove(legacyTransfer.id);
        observedActiveTab = tabs.activeId;
        workspacePage = 'files';
      });
    }
    observedActiveTab = active;
    observedSessionIds = new Set(ids);
  });
  function navigateWorkspace(page: WorkspacePage) {
    if (page === 'files') {
      workspacePage = 'files';
    } else {
      workspacePage = page;
      if (page === 'sessions') requestAnimationFrame(() => { dispatchFitAllPanes(tabs.tabs.flatMap(tab => tab.panes.map(pane => pane.id))); focusActivePane(); });
    }
  }
  let sidebarVisible = $state(true);
  const SIDEBAR_WIDTH_MIN = 180;
  const SIDEBAR_WIDTH_MAX = 480;
  const SIDEBAR_WIDTH_DEFAULT = 240;
  let sidebarWidthPx = $state(SIDEBAR_WIDTH_DEFAULT);
  const SFTP_DOCK_WIDTH_MIN = 280;
  const SFTP_DOCK_WIDTH_MAX = 720;
  let sftpDockWidthPx = $state(400);
  let sftpDockTransferHeightPx = $state(200);

  interface SftpWindow {
    id: string;
    target: SftpDockTarget;
  }
  const GLOBAL_SFTP_KEY = '__global__';
  /** Tab (or global) id → dock visible. Target follows the tab's active SSH pane. */
  let sftpDockOpen = $state<Record<string, boolean>>({});
  /** Fallback target when dock is open but the active pane is not SSH (e.g. sidebar / global). */
  let sftpDockPinned = $state<Record<string, SftpDockTarget>>({});
  let sftpDockCollapsed = $state<Record<string, boolean>>({});
  let sftpWindows = $state<SftpWindow[]>([]);
  let sftpWindowSeq = 0;
  /** Per-tab resolved profile when active pane only has profileId. */
  let dockProfileByTab = $state<Record<string, DockProfileCacheEntry>>({});
  let dockProfileLoadingByTab = $state<Record<string, boolean>>({});
  let dockProfileFetchSeq = $state<Record<string, number>>({});
  let dockTransferCounts = $state<Record<string, number>>({});
  const SFTP_DOCK_TRANSFER_HEIGHT_MIN = 120;
  const SFTP_DOCK_TRANSFER_HEIGHT_MAX = 360;
  /** Per-tab broadcast mode: one keystroke → all SSH panes in the tab. */
  let broadcastByTab = $state<Record<string, boolean>>({});

  const activeSftpKey = $derived(tabs.activeId ?? GLOBAL_SFTP_KEY);
  const activeTab = $derived(tabs.tabs.find((t) => t.id === tabs.activeId));
  const activePane = $derived(activeTab ? tabs.activePane(activeTab) : undefined);
  const broadcastOn = $derived(!!(tabs.activeId && broadcastByTab[tabs.activeId]));
  /** Actual mounted terminal frontend for the focused pane (footer chip). */
  const terminalFrontendKind = $derived.by(() => {
    void terminalUi.revision;
    const pane = activePane;
    if (!pane?.id || pane.kind === 'Rdp' || pane.kind === 'Vnc') return null;
    return terminalUi.bySession[pane.id] ?? 'pending';
  });

  const broadcastTargets = $derived(broadcastTargetIds(activeTab));

  /** Tabs with an open SFTP dock (kept mounted across tab switches). */
  const sftpDockKeepAliveTabs = $derived(
    tabs.tabs.filter((t) => t.kind !== 'transfer' && !!sftpDockOpen[t.id]),
  );

  $effect(() => {
    void tabs.revision;
    void tabs.activeId;
    for (const tab of tabs.tabs) {
      if (tab.kind === 'transfer') continue;
      const tabId = tab.id;
      if (!sftpDockOpen[tabId]) continue;

      const pane = resolveTabActivePane(tab.panes, tab.activePaneId);
      if (!pane?.profileId || pane.sshProfile) continue;

      const profileId = pane.profileId;
      const cached = dockProfileByTab[tabId];
      if (cached?.profileId === profileId) continue;
      if (dockProfileLoadingByTab[tabId]) continue;

      const seq = (dockProfileFetchSeq[tabId] ?? 0) + 1;
      dockProfileFetchSeq = { ...dockProfileFetchSeq, [tabId]: seq };
      dockProfileLoadingByTab = { ...dockProfileLoadingByTab, [tabId]: true };

      void fetchProfileDockTarget(rpc, profileId)
        .then((target) => {
          if (dockProfileFetchSeq[tabId] !== seq) return;
          dockProfileByTab = {
            ...dockProfileByTab,
            [tabId]: { profileId, target },
          };
          dockProfileLoadingByTab = { ...dockProfileLoadingByTab, [tabId]: false };
        })
        .catch(() => {
          if (dockProfileFetchSeq[tabId] !== seq) return;
          dockProfileByTab = {
            ...dockProfileByTab,
            [tabId]: { profileId, target: null },
          };
          dockProfileLoadingByTab = { ...dockProfileLoadingByTab, [tabId]: false };
        });
    }
  });

  function dockPaneForTab(tab: Tab): SessionMeta | undefined {
    return resolveTabActivePane(tab.panes, tab.activePaneId);
  }

  function dockStateForTab(tab: Tab) {
    const pane = dockPaneForTab(tab);
    return resolveDockTargetState(
      !!sftpDockOpen[tab.id],
      sftpDockPinned[tab.id],
      pane,
      dockProfileByTab[tab.id],
      !!dockProfileLoadingByTab[tab.id],
    );
  }

  function sftpDockTargetForTab(tab: Tab): SftpDockTarget | null {
    return dockTargetFromState(dockStateForTab(tab));
  }

  function sftpDockLoadingForTab(tab: Tab): boolean {
    return isDockTargetLoading(dockStateForTab(tab));
  }

  const currentSftpDock = $derived.by((): SftpDockTarget | null => {
    const tab = activeTab;
    if (!tab || tab.kind === 'transfer') return sftpDockOpen[activeSftpKey] ? sftpDockPinned[activeSftpKey] ?? null : null;
    return sftpDockTargetForTab(tab);
  });
  const currentSftpDockLoading = $derived.by((): boolean => {
    const tab = activeTab;
    if (!tab || tab.kind === 'transfer') return false;
    return sftpDockLoadingForTab(tab);
  });
  const currentSftpCollapsed = $derived(sftpDockCollapsed[activeSftpKey] ?? false);
  const sftpDockSessionId = $derived(
    activePane && isSshPane(activePane) ? activePane.id : null,
  );

  function sftpDockSessionIdForTab(tab: Tab): string | null {
    const pane = dockPaneForTab(tab);
    return pane && isSshPane(pane) ? pane.id : null;
  }

  /** SFTP dock column visible only for the active tab (each tab keeps its own open/collapsed state). */
  const hasOpenSftpDock = $derived.by(() => {
    const tabId = tabs.activeId;
    if (!tabId) return false;
    const tab = tabs.tabs.find((t) => t.id === tabId);
    if (!tab || tab.kind === 'transfer') return false;
    return !!sftpDockOpen[tabId];
  });

  // ── M9 — session restore ────────────────────────────────────────────────
  // A `Restorable` describes how to re-open a session after a restart. We
  // Keep safe recipes in a local-only, versioned complete pane-tree snapshot.
  type Restorable =
    | { kind: 'local' }
    | { kind: 'shell'; command: string; args: string[]; label: string }
    | { kind: 'ssh-profile'; id: string }
    | { kind: 'rdp-profile'; id: string }
    | { kind: 'vnc-profile'; id: string }
    | { kind: 'ssh'; title: string; profile: Record<string, unknown> };
  interface OpenedRestorable {
    session: SessionMeta;
    restore: Restorable;
  }
  type WorkspaceNode =
    | { type: 'leaf'; paneIndex: number }
    | { type: 'split'; direction: SplitDir; ratios: number[]; children: WorkspaceNode[] };
  interface WorkspaceTab {
    title: string;
    customTitle?: string | null;
    layout: WorkspaceNode;
    activePaneIndex: number;
    maximizedPaneIndex?: number | null;
    panes: Restorable[];
    /** `true` = dock open (target follows active SSH pane); legacy snapshots may store a full target. */
    sftpDock?: boolean | SftpDockTarget | null;
    sftpDockCollapsed?: boolean;
  }
  interface SessionWorkspace {
    id: string;
    name: string;
    createdAt: number;
    updatedAt: number;
    tabs: WorkspaceTab[];
  }
  const restoreMap = new Map<string, Restorable>();
  let restoreReady = false; // suppress persistence until first load completes

  let persistOpenTabsTimer: ReturnType<typeof setTimeout> | null = null;

  function recordRestore(sessionId: string, r: Restorable) {
    restoreMap.set(sessionId, r);
    schedulePersistOpenTabs();
  }

  function persistOpenTabsNow() {
    if (!restoreReady) return;
    // Local-only layout, not settings sync: full tree, safe recipes, no inline auth.
    try { localStorage.setItem('aerotab.sessions.layout.v1', JSON.stringify(snapshotSessionLayout(tabs.tabs, restoreMap))); } catch { /* storage unavailable */ }
  }

  function schedulePersistOpenTabs() {
    if (!restoreReady) return;
    if (persistOpenTabsTimer) clearTimeout(persistOpenTabsTimer);
    persistOpenTabsTimer = setTimeout(() => {
      persistOpenTabsTimer = null;
      persistOpenTabsNow();
    }, 250);
  }

  function restorableLabel(r: Restorable): string {
    if (r.kind === 'ssh-profile' || r.kind === 'rdp-profile' || r.kind === 'vnc-profile') return `profile:${r.id}`;
    if (r.kind === 'ssh') return r.title;
    if (r.kind === 'shell') return r.label;
    return r.kind;
  }

  async function openRestorableSession(r: Restorable): Promise<OpenedRestorable> {
    if (r.kind === 'local') {
      const meta = await rpc.call<{ id: string; kind: string; title: string }>(
        'session.openLocal', {},
      );
      return { session: { id: meta.id, kind: meta.kind, title: meta.title }, restore: { kind: 'local' } };
    }
    if (r.kind === 'shell') {
      const meta = await rpc.call<{ id: string; kind: string; title: string }>(
        'session.openLocal',
        { title: r.label, shell: r.command, shell_args: r.args },
      );
      return {
        session: { id: meta.id, kind: meta.kind, title: meta.title, shellCommand: r.command, shellArgs: r.args },
        restore: r,
      };
    }
    if (r.kind === 'ssh-profile') {
      const meta = await rpc.call<{ id: string; kind: string; title: string }>(
        'session.openSshProfile', { profile_id: r.id },
      );
      return { session: { id: meta.id, kind: meta.kind, title: meta.title, profileId: r.id }, restore: r };
    }
    if (r.kind === 'rdp-profile' || r.kind === 'vnc-profile') {
      const res = await rpc.call<{ id: string; kind: string; host: string; port: number; ws_port?: number; ws_token?: string }>(
        'remoteDesktop.openProfile', { profile_id: r.id },
      );
      markRemoteSession(res.id);
      const matched = savedProfiles.find((p) => p.id === r.id);
      const spec = matched?.kind === 'rdp' ? matched.rdp : matched?.kind === 'vnc' ? matched.vnc : undefined;
      const isVnc = r.kind === 'vnc-profile';
      return {
        session: {
          id: res.id,
          kind: isVnc ? 'Vnc' : 'Rdp',
          title: matched?.name ?? res.host,
          profileId: r.id,
          remote: {
            kind: isVnc ? 'vnc' : 'rdp',
            profileId: r.id,
            host: res.host,
            port: res.port,
            wsPort: res.ws_port,
            wsToken: res.ws_token,
            scaleMode: spec?.scale_mode ?? 'dynamic',
            rdpAudio: !isVnc && (spec?.rdp_audio ?? true),
            ignoreCert: !!spec?.ignore_cert,
            preferExternal: !!spec?.prefer_external,
          },
        },
        restore: r,
      };
    }
    const meta = await rpc.call<{ id: string; kind: string; title: string }>(
      'session.openSsh', { title: r.title, profile: r.profile },
    );
    return {
      session: { id: meta.id, kind: meta.kind, title: meta.title, sshProfile: r.profile as unknown as SshProfileSpec },
      restore: r,
    };
  }

  async function openRestorableSessionTimed(r: Restorable): Promise<OpenedRestorable> {
    return withRpcTimeout(
      openRestorableSession(r),
      WORKSPACE_SESSION_TIMEOUT_MS,
      restorableLabel(r),
    );
  }

  async function replayRestorable(r: Restorable) {
    try {
      const opened = await openRestorableSession(r);
      tabs.add(opened.session);
      restoreMap.set(opened.session.id, opened.restore);
    } catch (e) {
      console.warn('restore', r, e);
    }
  }

  function cloneJson<T>(value: T): T {
    return JSON.parse(JSON.stringify(value)) as T;
  }

  function normalizeRatios(ratios: number[], count: number): number[] {
    const values = ratios.slice(0, count).map((value) => (Number.isFinite(value) && value > 0 ? value : 1));
    while (values.length < count) values.push(1);
    const total = values.reduce((sum, value) => sum + value, 0) || count || 1;
    return values.map((value) => value / total);
  }

  function snapshotWorkspaceNode(node: PaneNode, paneIndex: Map<string, number>): WorkspaceNode | null {
    if (node.type === 'leaf') {
      const index = paneIndex.get(node.pane.id);
      return typeof index === 'number' ? { type: 'leaf', paneIndex: index } : null;
    }
    const children: WorkspaceNode[] = [];
    const ratios: number[] = [];
    for (let index = 0; index < node.children.length; index++) {
      const child = node.children[index];
      if (!child) continue;
      const snap = snapshotWorkspaceNode(child, paneIndex);
      if (!snap) continue;
      children.push(snap);
      ratios.push(node.ratios[index] ?? 1);
    }
    if (children.length === 0) return null;
    if (children.length === 1) return children[0] ?? null;
    return { type: 'split', direction: node.direction, ratios: normalizeRatios(ratios, children.length), children };
  }

  function instantiateWorkspaceNode(node: WorkspaceNode, opened: Array<OpenedRestorable | null>): PaneNode | null {
    if (node.type === 'leaf') {
      const item = opened[node.paneIndex];
      return item ? { type: 'leaf', id: item.session.id, pane: item.session } : null;
    }
    const children: PaneNode[] = [];
    const keptRatios: number[] = [];
    node.children.forEach((child,index)=>{const built=instantiateWorkspaceNode(child,opened);if(built){children.push(built);keptRatios.push(node.ratios[index]??1);}});
    if (children.length === 0) return null;
    if (children.length === 1) return children[0] ?? null;
    return {
      type: 'split',
      id: uuidv4(),
      direction: node.direction,
      children,
      ratios: normalizeRatios(keptRatios, children.length),
    };
  }

  function captureOperationsScene(paneId?: string): EventScene | null {
    const tab = paneId ? tabs.tabs.find(item => item.panes.some(pane => pane.id === paneId)) : activeTab;
    if (!tab || tab.kind !== 'terminal' || !tab.layout) return null;
    const profileByPane = new Map(tab.panes.flatMap(pane => pane.profileId && isSshPane(pane) ? [[pane.id, pane.profileId] as const] : []));
    const capture = (node: PaneNode): SceneNode | null => {
      if (node.type === 'leaf') {
        const profileId = profileByPane.get(node.pane.id);
        return profileId ? { profileId } : null;
      }
      const children: SceneNode[] = [], ratios: number[] = [];
      node.children.forEach((child, index) => { const value = capture(child); if (value) { children.push(value); ratios.push(node.ratios[index] ?? 1); } });
      return children.length < 2 ? children[0] ?? null : { direction: node.direction, ratios: normalizeRatios(ratios, children.length), children };
    };
    const layout = capture(tab.layout);
    return layout ? { title: sanitizeTroubleshootText(tabs.displayTitle(tab)).slice(0, 100), layout } : null;
  }

  async function reopenOperationsScene(scene: EventScene): Promise<boolean> {
    const panes: Restorable[] = [];
    function decode(node: SceneNode): WorkspaceNode {
      if ('profileId' in node) return { type: 'leaf', paneIndex: panes.push({ kind: 'ssh-profile', id: node.profileId }) - 1 };
      return { type: 'split', direction: node.direction, ratios: [...node.ratios], children: node.children.map(decode) };
    }
    const layout = decode(scene.layout);
    if (!panes.length || panes.some(pane => pane.kind !== 'ssh-profile' || !sharedCatalog.profiles.some(profile => profile.kind === 'ssh' && profile.id === pane.id))) return false;
    const opened: Array<OpenedRestorable | null> = [];
    for (const pane of panes) {
      try { opened.push(await openRestorableSessionTimed(pane)); }
      catch { opened.push(null); }
    }
    const restored = instantiateWorkspaceNode(layout, opened);
    if (!restored) return false;
    tabs.addLayout(scene.title, restored);
    for (const entry of opened) if (entry) recordRestore(entry.session.id, entry.restore);
    return opened.every(Boolean);
  }

  function normalizeSessionWorkspaces(value: unknown): SessionWorkspace[] {
    if (!Array.isArray(value)) return [];
    return value.filter((item): item is SessionWorkspace => {
      if (!item || typeof item !== 'object') return false;
      const row = item as Record<string, unknown>;
      return typeof row.id === 'string'
        && typeof row.name === 'string'
        && Array.isArray(row.tabs);
    });
  }

  async function loadSessionWorkspaces() {
    try {
      const result = await rpc.call<{ value: unknown }>('settings.get', { key: 'sessionWorkspaces' });
      sessionWorkspaces = normalizeSessionWorkspaces(result.value);
    } catch {
      sessionWorkspaces = [];
    }
  }

  async function saveSessionWorkspaces(next: SessionWorkspace[]) {
    sessionWorkspaces = next;
    await rpc.call('settings.set', { key: 'sessionWorkspaces', value: next });
  }

  function snapshotCurrentWorkspace(name: string): SessionWorkspace | null {
    const workspaceTabs: WorkspaceTab[] = [];
    for (const tab of tabs.tabs) {
      const paneIndex = new Map<string, number>();
      const panes: Restorable[] = [];
      for (const pane of tab.panes) {
        const restore = restoreMap.get(pane.id);
        if (!restore) continue;
        paneIndex.set(pane.id, panes.length);
        panes.push(cloneJson(restore));
      }
      const layout = snapshotWorkspaceNode(tab.layout, paneIndex);
      if (!layout || panes.length === 0) continue;
      const activePaneIndex = paneIndex.get(tab.activePaneId) ?? 0;
      const maximizedPaneIndex = tab.maximizedPaneId ? paneIndex.get(tab.maximizedPaneId) ?? null : null;
      workspaceTabs.push({
        title: tabs.displayTitle(tab),
        customTitle: tab.customTitle ?? null,
        layout,
        activePaneIndex,
        maximizedPaneIndex,
        panes,
        sftpDock: sftpDockOpen[tab.id] ? true : null,
        sftpDockCollapsed: !!sftpDockCollapsed[tab.id],
      });
    }
    if (workspaceTabs.length === 0) return null;
    const now = Date.now();
    return { id: uuidv4(), name, createdAt: now, updatedAt: now, tabs: workspaceTabs };
  }

  async function saveCurrentSessionWorkspace() {
    if (tabs.tabs.length === 0) {
      onError(i18n.t('workspace.noOpenTabs'));
      return;
    }
    const fallbackName = i18n.t('workspace.defaultName', { count: sessionWorkspaces.length + 1 });
    const name = (await appPrompt(i18n.t('workspace.namePrompt'), { defaultValue: fallbackName }))?.trim();
    if (!name) return;
    const snapshot = snapshotCurrentWorkspace(name);
    if (!snapshot) {
      onError(i18n.t('workspace.emptyNoRestorable'));
      return;
    }
    await saveSessionWorkspaces([snapshot, ...sessionWorkspaces.filter((item) => item.name !== name)]);
    setStatus(i18n.t('workspace.saved', { name }));
  }

  async function openSessionWorkspace(workspace: SessionWorkspace) {
    if (workspaceOpening) return;
    workspaceOpening = true;
    setStatus(i18n.t('workspace.opening', { name: workspace.name }));
    let openedTabs = 0;
    const nextSftpOpen = { ...sftpDockOpen };
    const nextSftpPinned = { ...sftpDockPinned };
    const nextSftpCollapsed = { ...sftpDockCollapsed };
    try {
      for (const tab of workspace.tabs) {
        const opened = await Promise.all(
          tab.panes.map(async (restore) => {
            try {
              return await openRestorableSessionTimed(restore);
            } catch (e) {
              onError(`workspace ${restorableLabel(restore)}: ${(e as Error).message}`);
              return null;
            }
          }),
        );
        const layout = instantiateWorkspaceNode(tab.layout, opened);
        if (!layout) continue;
        const active = opened[tab.activePaneIndex]?.session.id;
        const maximized = typeof tab.maximizedPaneIndex === 'number'
          ? opened[tab.maximizedPaneIndex]?.session.id ?? null
          : null;
        const created = tabs.addLayout(tab.title, layout, active, maximized);
        if (tab.customTitle?.trim()) {
          tabs.setCustomTitle(created.id, tab.customTitle);
        } else if (tab.title?.trim() && tab.title.trim() !== tabs.autoTitle(created)) {
          tabs.setCustomTitle(created.id, tab.title);
        }
        for (const item of opened) {
          if (item) restoreMap.set(item.session.id, item.restore);
        }
        if (tab.sftpDock) {
          nextSftpOpen[created.id] = true;
          if (typeof tab.sftpDock === 'object' && tab.sftpDock) {
            nextSftpPinned[created.id] = cloneJson(tab.sftpDock);
          }
          nextSftpCollapsed[created.id] = !!tab.sftpDockCollapsed;
        }
        openedTabs += 1;
        await tick();
        await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
      }
      if (openedTabs > 0) {
        sftpDockOpen = nextSftpOpen;
        sftpDockPinned = nextSftpPinned;
        sftpDockCollapsed = nextSftpCollapsed;
        schedulePersistOpenTabs();
        setStatus(i18n.t('workspace.opened', { name: workspace.name }));
      } else {
        onError(i18n.t('workspace.openFailed', { name: workspace.name }));
      }
    } finally {
      workspaceOpening = false;
    }
  }

  async function deleteSessionWorkspace(workspace: SessionWorkspace) {
    if (!(await appConfirm(i18n.t('workspace.deleteConfirm', { name: workspace.name }), { danger: true, confirmLabel: i18n.t('common.delete') }))) return;
    await saveSessionWorkspaces(sessionWorkspaces.filter((item) => item.id !== workspace.id));
    setStatus(i18n.t('workspace.deleted', { name: workspace.name }));
  }

  async function exportDiagnosticsFromPalette() {
    try {
      const result = await exportDiagnosticPack(buildId, coreVersion);
      if (result !== 'cancelled') setStatus(i18n.t('application.diagnostics.exported'));
    } catch (e) {
      onError(`diagnostics: ${(e as Error).message}`);
    }
  }

  async function showSyncStatusFromPalette() {
    try {
      const s = await rpc.call<{
        configured: boolean;
        kind: string | null;
        lastSyncMs: number | null;
        autoIntervalMs: number | null;
      }>('sync.status', {});
      if (!s.configured) {
        setStatus(i18n.t('sync.notConfigured'));
        return;
      }
      setStatus(i18n.t('sync.statusLine', {
        backend: s.kind ?? '?',
        last: s.lastSyncMs ? new Date(s.lastSyncMs).toLocaleString() : i18n.t('sync.never'),
      }));
    } catch (e) {
      onError(`sync status: ${(e as Error).message}`);
    }
  }

  /** Reload profiles, theme, hotkeys, etc. after sync or settings save. */
  async function refreshAppFromSettingsStore() {
    settingsRev += 1;
    sidebar?.refresh();
    await applyStoredSettingsToUi(rpc);
  }

  async function syncNowFromPalette() {
    try {
      await ensureSyncEngineConfigured(rpc);
      const settings = await loadPersistedSyncSettings(rpc);
      const groups = selectedSyncGroups(settings);
      if (groups.length === 0) {
        setStatus(i18n.t('sync.noGroups'));
        return;
      }
      setStatus(i18n.t('sync.syncing'));
      const stats = await rpc.call<Record<string, unknown>>('sync.now', { groups });
      await refreshAppFromSettingsStore();
      setStatus(i18n.t('sync.complete', { count: Object.keys(stats).filter((k) => k !== '_bridge').length }));
    } catch (e) {
      onError(`sync now: ${(e as Error).message}`);
    }
  }


  function handleWebAuthenticated(caps: WebCapabilities) {
    webCapabilities = caps;
    setWebCapabilities(caps);
    webAuthenticated = true;
    webAuthChecked = true;
    void hydrateApp();
  }

  async function handleWebLogout() {
    try {
      await logoutWeb();
    } finally {
      webAuthenticated = false;
    }
  }

  async function hydrateApp() {
    if (appHydrated) return;
    appHydrated = true;
    await i18n.load(rpc);
    await profileVisualsStore.load(rpc);
    await loadSftpDockSettings();
    await loadSessionWorkspaces();
    setStatus(i18n.t('app.status.idle'));
    try {
      const v = await rpc.call<{ version: string }>('core.version');
      coreVersion = v.version;
      setStatus(i18n.t('app.status.connectedCore', { version: v.version }));
    } catch (e) {
      setStatus(i18n.t('app.status.coreUnreachable'), 'error', 6000);
      console.error(e);
    }
    // Pull the persisted theme (if any) and apply before first paint of panes.
    try {
      await loadAppliedAppearance(rpc);
    } catch {
      /* settings store may not be available — keep CSS defaults. */
    }
    // Apply user custom CSS + ligature preference.
    try {
      const a = await rpc.call<{ value: unknown }>('settings.get', { key: 'appearance' });
      if (a.value && typeof a.value === 'object') {
        const v = a.value as Record<string, unknown>;
        if (typeof v.customCss === 'string') applyCustomCss(v.customCss);
        if (typeof v.ligatures === 'boolean') applyLigatures(v.ligatures);
      }
    } catch {
      /* ignore — appearance not configured yet. */
    }
    // Apply persisted window-chrome settings (opacity / spaciness / tabs
    // location / frame style) so the UI matches the saved config on launch.
    try {
      const w = await rpc.call<{ value: unknown }>('settings.get', { key: 'window' });
      if (w.value && typeof w.value === 'object') {
        const value = w.value as Record<string, unknown>;
        if (typeof value.sidebarVisible === 'boolean') sidebarVisible = value.sidebarVisible;
        if (typeof value.sidebarWidthPx === 'number') {
          sidebarWidthPx = Math.max(
            SIDEBAR_WIDTH_MIN,
            Math.min(SIDEBAR_WIDTH_MAX, value.sidebarWidthPx),
          );
        }
        const initialOpacity = typeof value.opacity === 'number' ? value.opacity : 100;
        const initialAcrylic = value.acrylic === true;
        const initialVibrancy = value.vibrancy === true;
        launchedOpaque = initialOpacity >= 99.5 && !initialAcrylic && !initialVibrancy;
        applyWindowSettings(value);
        syncQuickOpacity();
      }
    } catch { /* not configured yet */ }
    await loadHostStatsSettings();
    await loadRemoteDesktopSettings();
    void (async () => {
      try {
        const boot = await bootstrapSyncEngine(rpc);
        if (boot === 'no_keyring_secret' || boot === 'no_git_https_secret') {
          console.warn('sync bootstrap: credentials missing — open Config sync to re-key');
        }
      } catch (e) {
        console.warn('sync bootstrap:', e);
      }
    })();
    try {
      const vaultBoot = await bootstrapVault(rpc);
      if (vaultBoot === 'needs_password') {
        await vaultUnlockModal?.open();
      }
    } catch (e) {
      console.warn('vault bootstrap:', e);
    }
    // Startup behaviour: restore previously-open tabs (M9) and/or auto-open
    // a fresh local terminal. Both default to ON when not configured so a
    // fresh install gives the user a working terminal on launch and remembers
    // sessions across restarts. Set the flags to `false` explicitly to opt
    // out from the Terminal settings page.
    let restored = 0;
    try {
      const t = await rpc.call<{ value: unknown }>('settings.get', { key: 'terminal' });
      const v = (t.value ?? {}) as Record<string, unknown>;
      const wantRestore = v.restoreTabs !== false;
      const wantAutoOpen = v.autoOpenTerminal !== false;
      if (wantRestore) {
        try {
          let saved:unknown=null;
          try { const local=localStorage.getItem('aerotab.sessions.layout.v1');if(local)saved=JSON.parse(local); } catch { /* legacy migration */ }
          if(saved===null){try{const legacy=await rpc.call<{value:unknown}>('settings.get',{key:'openTabs'});saved=legacy.value;}catch{/* local restore does not depend on legacy settings */}}
          for (const entry of parseSessionLayout(saved)) {
            const opened:Array<OpenedRestorable|null>=[];
            for(const recipe of entry.panes){try{opened.push(await openRestorableSessionTimed(recipe));}catch{opened.push(null);}}
            const layout=instantiateLayout(entry.layout,opened.map(item=>item?.session??null),uuidv4);
            if(!layout)continue;
            const tab=tabs.addLayout(entry.customTitle??entry.title,layout,opened[entry.activePaneIndex]?.session.id,entry.maximizedPaneIndex==null?null:opened[entry.maximizedPaneIndex]?.session.id);
            for(const item of opened)if(item)restoreMap.set(item.session.id,item.restore);
            restored+=tab.panes.length;
          }
        } catch { /* nothing saved yet */ }
      }
      if (wantAutoOpen && webCapabilities.localShell && tabs.tabs.length === 0 && restored === 0) {
        void openLocal();
      }
    } catch {
      /* ignore */
    }
    restoreReady = true;
    // Startup session restore (M9) runs while the vault unlock modal may be
    // open, and the initial window-focus event fires before any restored tab
    // exists — every focus request is either occluded or has no target pane,
    // leaving the restored terminal keyboard-dead until a manual click.
    // Event-driven: whenever the occlusion clears (vault unlock can take
    // arbitrarily long), land focus on the restored active pane.
    if (restored > 0) {
      let settled = false;
      let timeout: ReturnType<typeof setTimeout> | undefined;
      const obs = new MutationObserver(() => tryFocus());
      const tryFocus = () => {
        if (settled) return;
        if (isOverlayBlockingInput()) return;
      if (document.querySelector('[data-remote-grab-active="true"]')) return; // overlay observer retries when cleared.
        settled = true;
        obs.disconnect();
        if (timeout !== undefined) clearTimeout(timeout);
        // One-shot OS focus confirm: the guard's startup Focused(true) fired
        // before this listener existed and is deduped away on the Rust side,
        // so Win32 focus may still sit on the frame. desktop_focus_webview
        // is foreground-gated, so this never steals focus from other apps.
        void focusWebviewDesktop().catch(() => {});
        requestAnimationFrame(() => focusActivePane());
        // Svelte effects (workspacePage -> sessions, pane mount) may not
        // have flushed yet at overlay-clear time; one delayed pass closes
        // the race without re-running the whole chain.
        setTimeout(() => focusActivePane(), 150);
      };
      obs.observe(document.body, {
        subtree: true,
        childList: true,
        attributes: true,
        attributeFilter: ['open', 'data-modal-overlay', 'data-aerotab-modal', 'data-aerotab-menu-open', 'data-aerotab-tab-list'],
      });
      timeout = setTimeout(() => obs.disconnect(), 10 * 60_000);
      tryFocus();
    }
  }

  onMount(async () => {
    if (!isDesktop) {
      authRequiredListener = () => {
        webAuthenticated = false;
      };
      window.addEventListener(WEB_AUTH_REQUIRED_EVENT, authRequiredListener);
      const authStatus = await fetchWebAuthStatus().catch(
        (): { authenticated: boolean; capabilities?: WebCapabilities } => ({ authenticated: false }),
      );
      webCapabilities = authStatus.capabilities ?? DEFAULT_WEB_CAPABILITIES;
      setWebCapabilities(webCapabilities);
      webAuthenticated = Boolean(authStatus.authenticated);
      webAuthChecked = true;
      if (!webAuthenticated) return;
    }
    await hydrateApp();
  });

  function setStatus(text: string, level: StatusLevel = 'info', autoHideMs = 0) {
    status = text;
    const id = ++statusSeq;
    const expiresAt = autoHideMs > 0 ? Date.now() + autoHideMs : undefined;
    statusState = { id, text, level, expiresAt };
    if (statusTimer) clearTimeout(statusTimer);
    statusTimer = null;
    if (autoHideMs > 0) {
      statusTimer = setTimeout(() => {
        if (statusState.id !== id) return;
        setStatus(i18n.t('app.status.idle'));
      }, autoHideMs);
    }
  }

  function dismissStatus() {
    setStatus(i18n.t('app.status.idle'));
  }

  function onError(error: unknown) {
    const message = sanitizeMessage(error);
    diagnostics.record(categoryForStatus(message), 'status', message, 'error');
    setStatus(message, 'error', 6000);
  }

  function focusActivePane() {
    if (workspacePage !== 'sessions') return;
    const tab = tabs.tabs.find((candidate) => candidate.id === tabs.activeId);
    const pane = tab ? tabs.activePane(tab) : undefined;
    if (pane) dispatchFocusPane(pane.id);
  }

  function openSettings(section: SettingsSectionId = 'appearance') {
    settingsInitialSection = section;
    settingsOpen = true;
  }

  function closeSettings() {
    settingsOpen = false;
    void loadAppliedAppearance(rpc).catch(onError);
    requestAnimationFrame(() => focusActivePane());
  }

  function toggleBroadcast() {
    const tabId = tabs.activeId;
    if (!tabId) return;
    broadcastByTab = { ...broadcastByTab, [tabId]: !broadcastByTab[tabId] };
  }

  function profileCommandSubtitle(p: StoredProfile): string {
    if (p.kind === 'rdp') return `${p.rdp.host}:${p.rdp.port} RDP`;
    if (p.kind === 'vnc') return `${p.vnc.host}:${p.vnc.port} VNC`;
    const pieces = [p.ssh.user ? `${p.ssh.user}@${p.ssh.host}` : p.ssh.host];
    if (p.group) pieces.push(`group:${p.group}`);
    if (p.tags?.length) pieces.push(p.tags.map((tag) => `tag:${tag}`).join(' '));
    if (p.favorite) pieces.push('favorite');
    return pieces.join(' · ');
  }

  function profileCommandKeywords(p: StoredProfile): string[] {
    const host =
      p.kind === 'ssh' ? p.ssh.host : p.kind === 'rdp' ? p.rdp.host : p.vnc.host;
    const user = p.kind === 'ssh' ? p.ssh.user ?? '' : '';
    return [
      p.name,
      p.group ?? '',
      ...(p.tags ?? []),
      host,
      user,
      p.kind,
      p.favorite ? 'favorite starred pinned' : '',
    ].filter(Boolean);
  }

  async function loadHostStatsSettings() {
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'ssh' });
      if (r.value && typeof r.value === 'object') {
        const v = r.value as Record<string, unknown>;
        hostStatsEnabled = typeof v.hostStatsEnabled === 'boolean' ? v.hostStatsEnabled : true;
        if (typeof v.hostStatsIntervalSec === 'number') {
          hostStatsIntervalSec = Math.max(10, Math.min(3600, v.hostStatsIntervalSec));
        }
      }
    } catch {
      hostStatsEnabled = true;
      hostStatsIntervalSec = 30;
    }
  }

  async function loadRemoteDesktopSettings() {
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'remoteDesktop' });
      if (r.value && typeof r.value === 'object') {
        const mode = (r.value as Record<string, unknown>).defaultMode;
        remoteDesktopDefaultMode = mode === 'external' ? 'external' : 'builtin';
        return;
      }
    } catch {
      // Fall back to built-in default viewer.
    }
    remoteDesktopDefaultMode = 'builtin';
  }

  function currentActivePane(): SessionMeta | undefined {
    const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
    return tab ? tabs.activePane(tab) : undefined;
  }

  function activeHostStatsKey(): string | null {
    const pane = currentActivePane();
    if (!pane || pane.kind === 'Rdp' || pane.kind === 'Vnc') return null;
    if (pane.sshProfile) return `ssh:${pane.sshProfile.user}@${pane.sshProfile.host}:${pane.sshProfile.port}`;
    if (pane.profileId) return `profile:${pane.profileId}`;
    return null;
  }

  async function resolveHostStatsTarget(): Promise<SshProfileSpec | null> {
    const pane = currentActivePane();
    if (!pane || pane.kind === 'Rdp' || pane.kind === 'Vnc') return null;
    if (pane.sshProfile) return pane.sshProfile;
    if (pane.profileId) {
      const profile = await rpc.call<StoredProfile>('profile.get', { id: pane.profileId });
      return profile.kind === 'ssh' ? profile.ssh : null;
    }
    return null;
  }

  function clearHostStatsPoll() {
    if (hostStatsPollHandle != null) {
      window.clearInterval(hostStatsPollHandle);
      hostStatsPollHandle = null;
    }
  }

  async function refreshHostStats() {
    const seq = ++hostStatsSeq;
    if (!hostStatsEnabled) return;
    try {
      const pane = currentActivePane();
      if (!pane || pane.kind === 'Rdp' || pane.kind === 'Vnc') {
        hostStats = null;
        hostStatsStatus = 'idle';
        return;
      }
      const profileId = pane.profileId;
      const profile = profileId ? null : await resolveHostStatsTarget();
      if (seq !== hostStatsSeq) return;
      if (!profileId && !profile) {
        hostStats = null;
        hostStatsStatus = 'idle';
        return;
      }
      if (!hostStats) hostStatsStatus = 'loading';
      const stats = await rpc.call<HostStats>('ssh.hostStats', profileId ? { profile_id: profileId } : { profile });
      if (seq !== hostStatsSeq) return;
      hostStats = stats;
      hostStatsStatus = 'ok';
      hostStatsUpdatedAt = Date.now();
    } catch {
      if (seq !== hostStatsSeq) return;
      hostStats = null;
      hostStatsStatus = 'unavailable';
    }
  }

  function formatHostStatsUpdated(ts: number | null): string {
    if (!ts) return '';
    return new Date(ts).toLocaleTimeString();
  }

  function formatPercent(value: number | null | undefined): string {
    return typeof value === 'number' && Number.isFinite(value) ? `${value.toFixed(0)}%` : '—';
  }

  function formatUptime(seconds: number | null | undefined): string {
    if (typeof seconds !== 'number' || !Number.isFinite(seconds) || seconds < 0) return '—';
    const days = Math.floor(seconds / 86400);
    const hours = Math.floor((seconds % 86400) / 3600);
    const minutes = Math.floor((seconds % 3600) / 60);
    if (days > 0) return `${days}d ${hours}h`;
    if (hours > 0) return `${hours}h ${minutes}m`;
    return `${minutes}m`;
  }

  function formatHostStats(stats: HostStats): string {
    const parts: string[] = [];
    if (typeof stats.cpu_percent === 'number') parts.push(`CPU ${formatPercent(stats.cpu_percent)}`);
    if (typeof stats.mem_percent === 'number') parts.push(`Mem ${formatPercent(stats.mem_percent)}`);
    if (typeof stats.disk_percent === 'number') parts.push(`Disk ${formatPercent(stats.disk_percent)}`);
    if (typeof stats.uptime_seconds === 'number') parts.push(`Up ${formatUptime(stats.uptime_seconds)}`);
    return parts.join(' · ') || stats.hostname || i18n.t('app.footer.statsLoading');
  }

  function hostStatsTitle(stats: HostStats): string {
    const bits = [stats.hostname, stats.kernel, typeof stats.load1 === 'number' ? `load ${stats.load1.toFixed(2)}` : null]
      .filter(Boolean);
    return bits.join(' · ') || i18n.t('app.footer.hostStatsUnavailable');
  }

  async function openLocal(cwd?: string): Promise<string | null> {
    if (!isDesktopRuntime() && !getWebCapabilities().localShell) {
      onError(i18n.t('sftp.openTerminalUnsupported'));
      return null;
    }
    try {
      // Honour the "default shell" chosen on the Shell settings page if set.
      let extra: Record<string, unknown> = {};
      try {
        const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'defaultShell' });
        if (typeof r.value === 'string' && r.value) {
          const d = await rpc.call<{ shells: Array<{ id: string; command: string; args: string[]; label: string }> }>(
            'profile.discover',
          );
          const hit = d.shells.find((s) => s.id === r.value);
          if (hit) extra = { title: hit.label, shell: hit.command, shell_args: hit.args };
        }
      } catch { /* fall back to backend default */ }
      if (cwd && cwd !== '__drives__') {
        extra.cwd = cwd;
      }
      const meta = await rpc.call<{ id: string; kind: string; title: string }>(
        'session.openLocal', extra,
      );
      const session: SessionMeta = { id: meta.id, kind: meta.kind, title: meta.title };
      if (typeof extra.shell === 'string') {
        session.shellCommand = extra.shell;
        session.shellArgs = Array.isArray(extra.shell_args) ? extra.shell_args as string[] : [];
      }
      tabs.add(session);
      workspacePage = 'sessions';
      recordRestore(meta.id, { kind: 'local' });
      requestAnimationFrame(() => focusActivePane());
      return meta.id;
    } catch (e) {
      onError(`open local: ${(e as Error).message}`);
      return null;
    }
  }

  async function splitActive(direction: 'row' | 'col', side: SplitSide = 'after') {
    const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
    if (!tab) return openLocal();
    const activePane = tabs.activePane(tab);
    try {
      let session: SessionMeta;
      let restore: Restorable;
      if (activePane?.profileId) {
        const meta = await rpc.call<{ id: string; kind: string; title: string }>(
          'session.openSshProfile', { profile_id: activePane.profileId },
        );
        session = { id: meta.id, kind: meta.kind, title: meta.title, profileId: activePane.profileId, sshProfile: activePane.sshProfile };
        restore = { kind: 'ssh-profile', id: activePane.profileId };
      } else if (activePane?.sshProfile) {
        const meta = await rpc.call<{ id: string; kind: string; title: string }>(
          'session.openSsh', { title: activePane.title, profile: activePane.sshProfile },
        );
        session = { id: meta.id, kind: meta.kind, title: meta.title, sshProfile: activePane.sshProfile };
        restore = { kind: 'ssh', title: activePane.title, profile: activePane.sshProfile as unknown as Record<string, unknown> };
      } else if (activePane?.shellCommand) {
        const meta = await rpc.call<{ id: string; kind: string; title: string }>(
          'session.openLocal', { title: activePane.title, shell: activePane.shellCommand, shell_args: activePane.shellArgs ?? [] },
        );
        session = { id: meta.id, kind: meta.kind, title: meta.title, shellCommand: activePane.shellCommand, shellArgs: activePane.shellArgs ?? [] };
        restore = { kind: 'shell', command: activePane.shellCommand, args: activePane.shellArgs ?? [], label: activePane.title };
      } else {
        const meta = await rpc.call<{ id: string; kind: string; title: string }>(
          'session.openLocal', {},
        );
        session = { id: meta.id, kind: meta.kind, title: meta.title };
        restore = { kind: 'local' };
      }
      tabs.addPane(tab.id, session, direction, side);
      recordRestore(session.id, restore);
    } catch (e) { onError(`split: ${(e as Error).message}`); }
  }

  function cycleTab(delta: number) {
    if (tabs.tabs.length === 0) return;
    const i = tabs.tabs.findIndex((t) => t.id === tabs.activeId);
    const next = tabs.tabs[(i + delta + tabs.tabs.length) % tabs.tabs.length];
    if (next) {
      tabs.activate(next.id);
      requestAnimationFrame(() => focusActivePane());
    }
  }

  function cyclePane(delta: number) {
    const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
    if (!tab) return;
    const i = tab.panes.findIndex((p) => p.id === tab.activePaneId);
    const next = tab.panes[(i + delta + tab.panes.length) % tab.panes.length];
    if (next) {
      tabs.focusPane(tab.id, next.id);
      requestAnimationFrame(() => dispatchFocusPane(next.id));
    }
  }

  function focusPaneDirection(direction: 'left' | 'right' | 'up' | 'down') {
    const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
    if (!tab) return;
    tabs.focusDirectional(tab.id, direction);
    requestAnimationFrame(() => focusActivePane());
  }

  function closeActivePane() {
    const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
    if (!tab) return;
    const sid = tab.activePaneId;
    const r = tabs.removePane(tab.id, sid);
    if (!r) return;
    notifySessionsClosing([sid]);
    restoreMap.delete(sid);
    closeSessionsInBackground(rpc, [sid]);
  }

  function toggleActivePaneMaximize() {
    const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
    if (!tab) return;
    tabs.toggleMaximize(tab.id, tab.activePaneId);
    dispatchFitAllPanes(tab.panes.map((p) => p.id));
  }

  function clearSftpDockForTabIds(tabIds: Iterable<string>) {
    const drop = new Set(tabIds);
    if (drop.size === 0) return;
    sftpDockOpen = Object.fromEntries(Object.entries(sftpDockOpen).filter(([k]) => !drop.has(k)));
    sftpDockPinned = Object.fromEntries(Object.entries(sftpDockPinned).filter(([k]) => !drop.has(k)));
    sftpDockCollapsed = Object.fromEntries(Object.entries(sftpDockCollapsed).filter(([k]) => !drop.has(k)));
  }

  function clearRestoreForSessionIds(sessionIds: Iterable<string>) {
    for (const id of sessionIds) restoreMap.delete(id);
  }

  const tabCloseSink: TabCloseSink = {
    removeTabIds: (tabIds) => {
      tabs.removeMany(tabIds);
    },
    clearSftpTabIds: clearSftpDockForTabIds,
    clearRestoreSessionIds: clearRestoreForSessionIds,
    closeSessions: (sessionIds) => {
      closeSessionsInBackground(rpc, sessionIds);
    },
  };

  function closeTabSessions(tab: Tab) {
    if (!tabs.tabs.some((t) => t.id === tab.id)) return;
    queueTabClose(tab, tabCloseSink);
  }

  function closeTabsBatch(tabList: Tab[]) {
    queueTabsClose(tabList, tabCloseSink);
  }

  function closeOtherTabs(keepId: string) {
    closeTabsBatch(tabs.tabs.filter((t) => t.id !== keepId));
  }

  function closeTabsToRight(fromIndex: number) {
    closeTabsBatch(tabs.tabs.slice(fromIndex + 1));
  }

  function closeAllTabs() {
    closeTabsBatch([...tabs.tabs]);
  }

  async function duplicateTab(source: Tab) {
    const paneIndex = new Map<string, number>();
    const panes: Restorable[] = [];
    for (const pane of source.panes) {
      const restore = restoreMap.get(pane.id);
      if (!restore) {
        onError(i18n.t('tabbar.duplicateFailed'));
        return;
      }
      paneIndex.set(pane.id, panes.length);
      panes.push(cloneJson(restore));
    }
    const layoutSnap = snapshotWorkspaceNode(source.layout, paneIndex);
    if (!layoutSnap) {
      onError(i18n.t('tabbar.duplicateFailed'));
      return;
    }
    const opened: Array<OpenedRestorable | null> = [];
    const dupOpened = await Promise.all(
      panes.map(async (restore) => {
        try {
          return await openRestorableSessionTimed(restore);
        } catch (e) {
          onError(`duplicate ${restorableLabel(restore)}: ${(e as Error).message}`);
          return null;
        }
      }),
    );
    opened.push(...dupOpened);
    const layout = instantiateWorkspaceNode(layoutSnap, opened);
    if (!layout) return;
    const activeIdx = paneIndex.get(source.activePaneId) ?? 0;
    const active = opened[activeIdx]?.session.id;
    const maxIdx = source.maximizedPaneId ? paneIndex.get(source.maximizedPaneId) : undefined;
    const maximized = typeof maxIdx === 'number' ? opened[maxIdx]?.session.id ?? null : null;
    const baseName = tabs.displayTitle(source);
    const created = tabs.addLayout(`${baseName} (copy)`, layout, active, maximized);
    if (source.customTitle?.trim()) {
      tabs.setCustomTitle(created.id, `${source.customTitle} (copy)`);
    }
    for (const item of opened) {
      if (item) restoreMap.set(item.session.id, item.restore);
    }
    if (sftpDockOpen[source.id]) {
      sftpDockOpen = { ...sftpDockOpen, [created.id]: true };
      if (sftpDockCollapsed[source.id]) {
        sftpDockCollapsed = { ...sftpDockCollapsed, [created.id]: true };
      }
    }
    tabs.activate(created.id);
    requestAnimationFrame(() => focusActivePane());
  }

  async function loadSftpDockSettings() {
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'sftp' });
      if (r.value && typeof r.value === 'object') {
        const v = r.value as Record<string, unknown>;
        if (typeof v.dockWidthPx === 'number') {
          sftpDockWidthPx = Math.max(SFTP_DOCK_WIDTH_MIN, Math.min(SFTP_DOCK_WIDTH_MAX, v.dockWidthPx));
        }
        if (typeof v.dockTransferHeightPx === 'number') {
          sftpDockTransferHeightPx = Math.max(
            SFTP_DOCK_TRANSFER_HEIGHT_MIN,
            Math.min(SFTP_DOCK_TRANSFER_HEIGHT_MAX, v.dockTransferHeightPx),
          );
        }
      }
    } catch { /* optional */ }
  }

  async function persistSidebarWidth() {
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'window' });
      const current = r.value && typeof r.value === 'object' ? (r.value as Record<string, unknown>) : {};
      await rpc.call('settings.set', {
        key: 'window',
        value: { ...current, sidebarWidthPx: sidebarWidthPx },
      });
    } catch (e) {
      onError(`window settings: ${(e as Error).message}`);
    }
  }

  function onSidebarResizePointerDown(ev: PointerEvent) {
    startHorizontalPanelResize(ev, {
      startWidthPx: sidebarWidthPx,
      minPx: SIDEBAR_WIDTH_MIN,
      maxPx: SIDEBAR_WIDTH_MAX,
      growWhenDraggingRight: true,
      onWidth: (w) => { sidebarWidthPx = w; },
      onEnd: () => { void persistSidebarWidth(); },
    });
  }

  async function persistSftpDockSettings() {
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'sftp' });
      const current = r.value && typeof r.value === 'object' ? r.value as Record<string, unknown> : {};
      await rpc.call('settings.set', {
        key: 'sftp',
        value: {
          ...current,
          dockWidthPx: sftpDockWidthPx,
          dockTransferHeightPx: sftpDockTransferHeightPx,
        },
      });
    } catch (e) {
      onError(`sftp settings: ${(e as Error).message}`);
    }
  }

  function onSftpDockResizePointerDown(ev: PointerEvent) {
    startHorizontalPanelResize(ev, {
      startWidthPx: sftpDockWidthPx,
      minPx: SFTP_DOCK_WIDTH_MIN,
      maxPx: SFTP_DOCK_WIDTH_MAX,
      growWhenDraggingRight: false,
      onWidth: (w) => { sftpDockWidthPx = w; },
      onEnd: () => { void persistSftpDockSettings(); },
    });
  }

  function openSftpDock(target: SftpDockTarget, tabId = tabs.activeId ?? GLOBAL_SFTP_KEY) {
    sftpDockOpen = { ...sftpDockOpen, [tabId]: true };
    sftpDockCollapsed = { ...sftpDockCollapsed, [tabId]: false };
    sftpDockPinned = { ...sftpDockPinned, [tabId]: target };
  }

  function openSftpWindow(target: SftpDockTarget) {
    sftpWindowSeq += 1;
    sftpWindows = [
      ...sftpWindows,
      { id: `sftp-window-${Date.now()}-${sftpWindowSeq}`, target },
    ];
  }

  function closeSftpWindow(id: string) {
    sftpWindows = sftpWindows.filter((window) => window.id !== id);
  }

  function openFileTransferWindow(_initialTarget: SftpDockTarget | null = null, initialProfileId: string | null = null) {
    filesWorkspaceMounted = true;
    workspacePage = 'files';
    if (initialProfileId) {
      if (filesWorkspace) requestAnimationFrame(() => filesWorkspace?.openEndpoint('right', initialProfileId));
      else pendingFilesRightProfileId = initialProfileId;
    }
    return 'files';
  }

  function focusTransferTabId(): string {
    return openFileTransferWindow();
  }

  function routeCrossTransferToCenter(request: RemoteCrossTransferRequest) {
    const tabId = focusTransferTabId();
    transferTabBridge.enqueueRemote(tabId, request);
  }

  function routeLocalUploadToCenter(request: LocalUploadTransferRequest) {
    const tabId = focusTransferTabId();
    transferTabBridge.enqueueLocal(tabId, request);
  }

  function onDockRemoteCrossTransfer(request: RemoteCrossTransferRequest) {
    routeCrossTransferToCenter(request);
  }

  function onDockTransferCountChange(tabId: string, count: number) {
    if ((dockTransferCounts[tabId] ?? 0) === count) return;
    dockTransferCounts = { ...dockTransferCounts, [tabId]: count };
  }

  function closeCurrentTransferTab() {
    const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
    if (tab && tab.kind === 'transfer') {
      tabs.remove(tab.id);
    }
  }

  function closeSftpDock(tabId = activeSftpKey) {
    const { [tabId]: _open, ...restOpen } = sftpDockOpen;
    const { [tabId]: _pin, ...restPinned } = sftpDockPinned;
    const { [tabId]: _dropCollapsed, ...restCollapsed } = sftpDockCollapsed;
    const { [tabId]: _profile, ...restProfile } = dockProfileByTab;
    const { [tabId]: _loading, ...restLoading } = dockProfileLoadingByTab;
    const { [tabId]: _seq, ...restSeq } = dockProfileFetchSeq;
    const { [tabId]: _count, ...restCounts } = dockTransferCounts;
    sftpDockOpen = restOpen;
    sftpDockPinned = restPinned;
    sftpDockCollapsed = restCollapsed;
    dockProfileByTab = restProfile;
    dockProfileLoadingByTab = restLoading;
    dockProfileFetchSeq = restSeq;
    dockTransferCounts = restCounts;
  }

  function setCurrentSftpCollapsed(collapsed: boolean) {
    if (!sftpDockOpen[activeSftpKey]) return;
    sftpDockCollapsed = { ...sftpDockCollapsed, [activeSftpKey]: collapsed };
  }

  function toggleCurrentSftpDock() {
    if (!sftpDockOpen[activeSftpKey]) {
      void openSftpForActivePane();
      return;
    }
    setCurrentSftpCollapsed(!currentSftpCollapsed);
  }

  async function activeSftpTarget(): Promise<{ target: SftpDockTarget; tabId: string } | null> {
    const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
    if (!tab || tab.kind === 'transfer') {
      onError('sftp: no active SSH pane');
      return null;
    }
    const pane = dockPaneForTab(tab);
    if (!pane) {
      onError('sftp: no active SSH pane');
      return null;
    }
    if (!isSshPane(pane)) {
      onError('sftp: active pane is not an SSH session');
      return null;
    }
    if (pane.sshProfile) {
      return { target: { ...(pane.profileId ? { profileId: pane.profileId } : {}), name: pane.title || 'SSH session', ssh: pane.sshProfile }, tabId: tab.id };
    }
    if (pane.profileId) {
      try {
        const profile = await rpc.call<StoredProfile>('profile.get', { id: pane.profileId });
        if (profile.kind !== 'ssh') {
          onError('sftp: profile is not SSH');
          return null;
        }
        return { target: { profileId: profile.id, name: profile.name, ssh: profile.ssh }, tabId: tab.id };
      } catch (e) {
        onError(`sftp profile: ${(e as Error).message}`);
      }
      return null;
    }
    onError('sftp: active pane is not an SSH session');
    return null;
  }

  async function openSftpForActivePane() {
    const resolved = await activeSftpTarget();
    if (resolved) openSftpDock(resolved.target, resolved.tabId);
  }

  async function openSftpWindowForActivePane() {
    const resolved = await activeSftpTarget();
    if (resolved) openSftpWindow(resolved.target);
  }

  async function setSidebarVisible(visible: boolean, persist = true) {
    sidebarVisible = visible;
    applyWindowSettings({ sidebarVisible: visible });
    if (!persist) return;
    try {
      const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'window' });
      const current = r.value && typeof r.value === 'object' ? r.value as Record<string, unknown> : {};
      await rpc.call('settings.set', { key: 'window', value: { ...current, sidebarVisible: visible } });
    } catch (e) {
      onError(`sidebar: ${(e as Error).message}`);
    }
  }

  function syncSidebarFromWindowSettings() {
    const next = getWindowSettings().sidebarVisible;
    if (typeof next === 'boolean') sidebarVisible = next;
  }

  async function onAppSettingsChanged() {
    syncSidebarFromWindowSettings();
    await i18n.load(rpc);
    setStatus(coreVersion
      ? i18n.t('app.status.connectedCore', { version: coreVersion })
      : i18n.t('app.status.idle'));
    void loadHostStatsSettings();
    void loadRemoteDesktopSettings();
  }

  function sshSpecEndpointLabel(ssh: SshProfileSpec): string {
    const port = ssh.port === 22 ? '' : `:${ssh.port}`;
    return `${ssh.user}@${ssh.host}${port}`;
  }

  function profileConnectionDeps(onConnectedExtra?: (session: SessionMeta) => void) {
    return {
      rpc, tabs, uuid: uuidv4,
      isDesktop,
      remoteDefaultMode: remoteDesktopDefaultMode,
      onRemoteOpened: markRemoteSession,
      onStart: () => { pickerOpen = false; workspacePage = 'sessions'; },
      onError,
      onConnected: (session: SessionMeta) => {
        const restoreKind = session.kind === 'Rdp' ? 'rdp-profile' : session.kind === 'Vnc' ? 'vnc-profile' : 'ssh-profile';
        recordRestore(session.id, { kind: restoreKind, id: session.profileId! });
        onConnectedExtra?.(session);
        requestAnimationFrame(() => focusActivePane());
      },
    };
  }

  async function connectProfile(
    p: StoredProfile,
    target?: ProfileSplitTarget,
    onConnectedExtra?: (session: SessionMeta) => void,
  ): Promise<boolean> {
    return openProfileConnection(p, target, profileConnectionDeps(onConnectedExtra));
  }

  async function openTerminalFromSftp(req: SftpTerminalRequest) {
    if (req.kind === 'local') {
      await openLocal(req.cwd);
      return;
    }
    if (req.sudo) {
      setStatus(i18n.t('sftp.openTerminalRootNotice'));
    }
    const sendInitialCd = (session: SessionMeta) => {
      const quoted = quotePosixPath(req.cwd);
      if (!quoted || req.cwd === '.' || req.cwd === '~') return;
      // shortcut: 350ms settle delay before cd; SSH shells have no uniform prompt-ready event.
      setTimeout(() => {
        const owner = tabs.tabOf(session.id);
        const live = owner?.panes.find((p) => p.id === session.id);
        if (!live || live.kind !== 'Ssh' || live.connection?.status === 'failed') return;
        const cmd = `cd -- ${quoted}\n`;
        void rpc.call('session.write', {
          id: session.id,
          data: b64encode(new TextEncoder().encode(cmd)),
        }).catch(() => { /* ignore if session closed */ });
      }, 350);
    };

    if (req.profileId) {
      const profile = savedProfiles.find((p) => p.id === req.profileId);
      if (profile) {
        await connectProfile(profile, undefined, sendInitialCd);
        return;
      }
    }
    if (req.source) {
      try {
        const meta = await rpc.call<{ id: string; kind: string; title: string }>(
          'session.openSsh',
          { title: req.source.name, profile: req.source.ssh },
        );
        const session: SessionMeta = { id: meta.id, kind: meta.kind, title: meta.title, sshProfile: req.source.ssh };
        tabs.add(session);
        workspacePage = 'sessions';
        recordRestore(meta.id, { kind: 'ssh', title: req.source.name, profile: req.source.ssh as unknown as Record<string, unknown> });
        sendInitialCd(session);
        requestAnimationFrame(() => focusActivePane());
      } catch (e) {
        onError(`ssh ${(e as Error).message}`);
      }
      return;
    }
    onError(i18n.t('sftp.openTerminalUnsupported'));
  }

  function retryProfilePane(pane: SessionMeta) {
    void retryProfileConnection(pane, profileConnectionDeps());
  }

  function openRemoteExternalPane(pane: SessionMeta) {
    if (!pane.profileId) return;
    void rpc.call('remote.openProfile', { profile_id: pane.profileId }).catch(onError);
  }

  async function reconnectRemotePaneFromGrid(
    pane: SessionMeta,
    opts?: { overrideIgnoreCert?: boolean; password?: string },
  ) {
    await reconnectRemotePane(pane, opts, profileConnectionDeps());
  }

  async function onPickerSplit(profile: StoredProfile, direction: SplitDir, side: SplitSide = 'after'): Promise<boolean> {
    if (pickerConnecting) return false;
    const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
    const pane = tab?.kind === 'terminal' ? tabs.activePane(tab) : undefined;
    if (!tab || !pane) return false;
    const target = { tabId: tab.id, paneId: pane.id, direction, side };
    pickerConnecting = true;
    try {
      const opened = await connectProfile(profile, target);
      if (opened) {
        pickerOpen = false;
        requestAnimationFrame(() => focusActivePane());
      }
      return opened;
    } finally {
      pickerConnecting = false;
    }
  }

  // M2 — open a chosen profile-picker item (user profile, built-in shell,
  // ~/.ssh/config entry, or quick-connect address).
  async function onPickerItem(item: PickerItem) {
    if (pickerConnecting) return;
    if (item.kind !== 'address') {
      pickerOpen = false;
    }
    if (item.kind === 'profile') {
      await connectProfile(item.profile);
      return;
    }
    if (item.kind === 'shell') {
      try {
        const meta = await rpc.call<{ id: string; kind: string; title: string }>(
          'session.openLocal',
          { title: item.shell.label, shell: item.shell.command, shell_args: item.shell.args },
        );
        tabs.add({ id: meta.id, kind: meta.kind, title: meta.title, shellCommand: item.shell.command, shellArgs: item.shell.args });
        recordRestore(meta.id, {
          kind: 'shell',
          command: item.shell.command,
          args: item.shell.args,
          label: item.shell.label,
        });
      } catch (e) { onError(`shell: ${(e as Error).message}`); }
      return;
    }
    if (item.kind === 'ssh-config') {
      let catalog: SshConfigEntry[] = [];
      try {
        const d = await rpc.call<{ sshConfig: SshConfigEntry[] }>('profile.discover');
        catalog = d.sshConfig ?? [];
      } catch { catalog = []; }
      const entry: SshConfigEntry = {
        ...item.entry,
        proxy_jump: item.entry.proxy_jump ?? [],
      };
      const sshProfile = sshProfileFromSshConfig(entry, catalog);
      try {
        const meta = await rpc.call<{ id: string; kind: string; title: string }>(
          'session.openSsh',
          { title: item.entry.alias, profile: sshProfile },
        );
        tabs.add({ id: meta.id, kind: meta.kind, title: meta.title, sshProfile });
        recordRestore(meta.id, { kind: 'ssh', title: item.entry.alias, profile: sshProfile as unknown as Record<string, unknown> });
      } catch (e) { onError(`ssh-config ${item.entry.alias} (${sshSpecEndpointLabel(sshProfile)}): ${(e as Error).message}`); }
      return;
    }
    if (item.kind === 'address') {
      const parsed = item.spec ? null : parseQuickConnectAddress(item.address);
      const sshProfile: SshProfileSpec | null = item.spec
        ?? (parsed ? { host: parsed.host, port: parsed.port, user: parsed.user, auth: 'Agent', jump_via: [] } : null);
      if (!sshProfile) {
        if (!item.spec) pickerOpen = false;
        onError(`bad address: ${item.address}`);
        return;
      }
      const title = item.address || sshProfile.host;
      pickerConnecting = true;
      try {
        if (item.saveAsProfile) {
          const saved: StoredProfile = {
            id: uuidv4(),
            name: title,
            kind: 'ssh',
            ssh: sshProfile,
          };
          await getProfileCatalog(rpc).upsert(saved);
          pickerOpen = false;
          workspacePage = 'sessions';
          await connectProfile(saved);
        } else {
          const meta = await rpc.call<{ id: string; kind: string; title: string }>(
            'session.openSsh',
            { title, profile: sshProfile },
          );
          workspacePage = 'sessions';
          tabs.add({ id: meta.id, kind: meta.kind, title: meta.title, sshProfile });
          recordRestore(meta.id, { kind: 'ssh', title, profile: sshProfile as unknown as Record<string, unknown> });
          pickerOpen = false;
          requestAnimationFrame(() => focusActivePane());
        }
      } catch (e) {
        if (item.spec) throw e;
        pickerOpen = false;
        onError(`quick-connect ${sshSpecEndpointLabel(sshProfile)}: ${(e as Error).message}`);
      } finally {
        pickerConnecting = false;
      }
    }
  }


  function buildActions(): Action[] {
    const sk = (id: string, fallback?: string) => hotkeyLabel(id) ?? fallback;
    const acts: Action[] = [
      ...(webCapabilities.localShell
        ? [{ id: 'new-tab', title: i18n.t('action.newLocalTab'), shortcut: sk('new-tab'), run: () => openLocal() }]
        : []),
      { id: 'split-right', title: i18n.t('action.splitRight'), shortcut: sk('split-right'), run: () => splitActive('row') },
      { id: 'split-left', title: i18n.t('action.splitLeft'), shortcut: sk('split-left'), run: () => splitActive('row', 'before') },
      { id: 'split-down', title: i18n.t('action.splitDown'), shortcut: sk('split-down'), run: () => splitActive('col') },
      { id: 'split-up', title: i18n.t('action.splitUp'), shortcut: sk('split-up'), run: () => splitActive('col', 'before') },
      { id: 'maximize-pane', title: i18n.t('action.maximizePane'), shortcut: sk('maximize-pane'), run: () => toggleActivePaneMaximize() },
      { id: 'close-pane', title: i18n.t('action.closePane'), shortcut: sk('close-pane'), run: () => closeActivePane() },
      { id: 'next-tab', title: i18n.t('action.nextTab'), shortcut: sk('next-tab'), run: () => cycleTab(1) },
      { id: 'prev-tab', title: i18n.t('action.previousTab'), shortcut: sk('prev-tab'), run: () => cycleTab(-1) },
      { id: 'focus-left', title: i18n.t('action.focusPaneLeft'), shortcut: sk('focus-left'), run: () => focusPaneDirection('left') },
      { id: 'focus-right', title: i18n.t('action.focusPaneRight'), shortcut: sk('focus-right'), run: () => focusPaneDirection('right') },
      { id: 'focus-up', title: i18n.t('action.focusPaneUp'), shortcut: sk('focus-up'), run: () => focusPaneDirection('up') },
      { id: 'focus-down', title: i18n.t('action.focusPaneDown'), shortcut: sk('focus-down'), run: () => focusPaneDirection('down') },
      { id: 'next-pane', title: i18n.t('action.nextPane'), shortcut: sk('next-pane'), run: () => cyclePane(1) },
      { id: 'prev-pane', title: i18n.t('action.previousPane'), shortcut: sk('prev-pane'), run: () => cyclePane(-1) },
      { id: 'settings', title: i18n.t('action.openSettings'), shortcut: sk('settings'), run: () => openSettings() },
      { id: 'profile-health', title: i18n.t('action.profileHealthCheck'), subtitle: i18n.t('settings.nav.profiles'), run: () => openSettings('profiles') },
      { id: 'sync-status', title: i18n.t('action.syncStatus'), subtitle: i18n.t('settings.nav.configSync'), run: () => showSyncStatusFromPalette() },
      { id: 'sync-now', title: i18n.t('action.syncNow'), subtitle: i18n.t('settings.nav.configSync'), run: () => syncNowFromPalette() },
      { id: 'sync-settings', title: i18n.t('action.openSyncSettings'), subtitle: i18n.t('settings.nav.configSync'), run: () => openSettings('configsync') },
      { id: 'workspace-save', title: i18n.t('action.saveSessionWorkspace'), run: () => saveCurrentSessionWorkspace() },
      { id: 'diagnostics-export', title: i18n.t('application.exportDiagnostics'), subtitle: i18n.t('application.diagnostics'), run: () => exportDiagnosticsFromPalette() },
      { id: 'toggle-sidebar', title: sidebarVisible ? i18n.t('action.hideSidebar') : i18n.t('action.showSidebar'), shortcut: sk('toggle-sidebar'), run: () => { void setSidebarVisible(!sidebarVisible); } },
      { id: 'new-profile', title: i18n.t('action.newSshProfile'), run: () => profileModal?.open() },
      ...(webCapabilities.localShell
        ? [{
            id: 'import-connections',
            title: i18n.t('action.importConnections'),
            subtitle: i18n.t('settings.nav.profiles'),
            keywords: ['import', 'windterm', 'termius', 'putty', 'mobaxterm', 'xshell', 'securecrt', 'tabby', 'csv', 'ssh'],
            run: () => { importWizardOpen = true; },
          }]
        : []),
      ...(webCapabilities.serial
        ? [{ id: 'new-serial', title: i18n.t('action.newSerialConnection'), run: () => serialModal?.open() }]
        : []),
      ...(!isDesktop
        ? [{
            id: 'web-logout',
            title: i18n.t('web.palette.lock'),
            keywords: ['logout', 'lock', 'web', 'auth'],
            run: () => { void handleWebLogout(); },
          }]
        : []),
    ];
    for (const workspace of sessionWorkspaces) {
      acts.push({
        id: `workspace-open-${workspace.id}`,
        title: i18n.t('action.openSessionWorkspace', { name: workspace.name }),
        subtitle: i18n.t('workspace.tabsSummary', { count: workspace.tabs.length, suffix: workspace.tabs.length === 1 ? '' : 's' }),
        run: () => openSessionWorkspace(workspace),
      });
      acts.push({
        id: `workspace-delete-${workspace.id}`,
        title: i18n.t('action.deleteSessionWorkspace', { name: workspace.name }),
        subtitle: i18n.t('workspace.tabsSummary', { count: workspace.tabs.length, suffix: workspace.tabs.length === 1 ? '' : 's' }),
        run: () => deleteSessionWorkspace(workspace),
      });
    }
    acts.push({
      id: 'batch-command',
      title: i18n.t('action.batchCommand'),
      subtitle: i18n.t('batchCommand.scopeActiveTab'),
      keywords: ['batch', 'command', 'writeMany', 'multiplex'],
      shortcut: sk('batch-command'),
      run: () => {
        const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
        const hasSsh = tab?.panes.some((p) => isSshPane(p));
        if (!hasSsh) {
          onError(i18n.t('batchCommand.noSshPanes'));
          return;
        }
        batchCommandOpen = true;
      },
    });
    acts.push({
      id: 'toggle-broadcast',
      title: broadcastOn ? i18n.t('action.broadcastOff') : i18n.t('action.broadcastOn'),
      subtitle: i18n.t('action.broadcastHint'),
      keywords: ['broadcast', 'multiplex', 'fanout'],
      shortcut: sk('toggle-broadcast'),
      run: () => toggleBroadcast(),
    });
    for (const p of savedProfiles) {
      acts.push({
        id: `connect-${p.id}`,
        title: i18n.t('action.connectProfile', { name: p.name }),
        subtitle: profileCommandSubtitle(p),
        keywords: profileCommandKeywords(p),
        run: async () => { await connectProfile(p); },
      });
      if (p.kind === 'ssh') {
        acts.push({
          id: `sftp-${p.id}`,
          title: i18n.t('action.sftpBrowserProfile', { name: p.name }),
          subtitle: profileCommandSubtitle(p),
          keywords: ['sftp', 'transfer', ...profileCommandKeywords(p)],
          run: () => openSftpDock({ profileId: p.id, name: p.name, ssh: p.ssh }),
        });
        acts.push({
          id: `file-transfer-${p.id}`,
          title: i18n.t('action.fileTransferProfile', { name: p.name }),
          subtitle: profileCommandSubtitle(p),
          keywords: ['file', 'transfer', 'sftp', ...profileCommandKeywords(p)],
          run: () => { void openFileTransferWindow({ profileId: p.id, name: p.name, ssh: p.ssh }, p.id); },
        });
      }
    }
    acts.push({
      id: 'open-sftp',
      title: i18n.t('action.openSftpCurrent'),
      shortcut: sk('open-sftp'),
      run: () => { void openSftpForActivePane(); },
    });
    acts.push({
      id: 'open-sftp-window',
      title: i18n.t('action.openSftpWindowCurrent'),
      run: () => { void openSftpWindowForActivePane(); },
    });
    acts.push({
      id: 'open-file-transfer-window',
      title: i18n.t('action.openFileTransferWindow'),
      keywords: ['file', 'transfer', 'sftp', 'remote'],
      run: () => { void openFileTransferWindow(); },
    });
    acts.push({
      id: 'toggle-sftp-dock',
      title: currentSftpCollapsed ? i18n.t('action.expandSftpDock') : i18n.t('action.collapseSftpDock'),
      shortcut: sk('toggle-sftp-dock'),
      run: () => toggleCurrentSftpDock(),
    });
    return acts;
  }

  let kbdHandler: ((e: KeyboardEvent) => void) | null = null;

  const onProfilesChanged = () => {
    void refreshProfileList(true);
    void sidebar?.refresh();
  };

  async function refreshProfileList(invalidate = false) {
    try {
      const catalog = getProfileCatalog(rpc);
      await catalog.refresh({ invalidate });
    } catch { /* Retain the last successful catalog on a transient refresh failure. */ }
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let closing = false;
    void listenTauriEvent<void>('aerotab:prepare-close', () => {
      if (closing || disposed) return;
      closing = true;
      void getNotesStore(rpc)
        .prepareClose()
        .then(() => invokeTauri<void>('authorize_main_window_close'))
        .catch(error => onError(String(error)))
        .finally(() => { closing = false; });
    }, { kind: 'Any' }).then(stop => {
      if (disposed) stop?.();
      else if (stop) unlisten = stop;
    }).catch(error => onError(String(error)));
    return () => { disposed = true; unlisten?.(); };
  });

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let focused = false;
    let frame = 0;
    let retryTimer = 0;
    const restore = (value: boolean) => {
      if (disposed || focused === value) return;
      focused = value;
      const overlayWhy = [
        document.body.dataset.modalOverlay === 'true' ? 'modal' : '',
        document.querySelector('dialog[open]') ? 'dialog' : '',
        document.querySelector('[data-aerotab-modal]') ? 'aerotab-modal' : '',
        document.querySelector('[data-aerotab-tab-list]') ? 'tab-list' : '',
        document.querySelector('[data-aerotab-menu-open]') ? 'menu-open' : '',
      ].filter(Boolean).join(',') || 'none';
      focusTrace(`window-focus=${value} hidden=${document.hidden} overlay=${isOverlayBlockingInput()}(${overlayWhy}) activeEl=${document.activeElement?.tagName ?? '-'}`);
      if (frame) cancelAnimationFrame(frame);
      frame = 0;
      if (!value) return;
      // Win11 activation race: the synchronous MoveFocus issued by the backend
      // (and this rAF pass) can be dropped by WebView2 while Chromium restores
      // its own focus. One delayed retry closes the remaining gap.
      if (retryTimer) clearTimeout(retryTimer);
      retryTimer = window.setTimeout(() => {
        retryTimer = 0;
        if (disposed || !focused) return;
        if (document.hidden || isOverlayBlockingInput()) {
          focusTrace(`retry: blocked hidden=${document.hidden} overlay=${isOverlayBlockingInput()} activeEl=${document.activeElement?.tagName ?? '-'}`);
          return;
        }
        const tab2 = tabs.tabs.find(candidate => candidate.id === tabs.activeId);
        const pane2 = tab2 ? tabs.activePane(tab2) : undefined;
        const host2 = pane2 && document.querySelector(`[data-pane-drop-pane="${CSS.escape(pane2.id)}"]`);
        const ok = !!(host2 && shouldAutoFocusTerminal(host2));
        focusTrace(`retry: pane=${pane2?.id ?? '-'} host=${!!host2} shouldFocus=${ok} activeEl=${document.activeElement?.tagName}.${(document.activeElement?.className ?? '').toString().slice(0, 40)}`);
        if (host2 && shouldAutoFocusTerminal(host2)) focusActivePane();
      }, 350);
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (disposed || !focused || document.hidden || isOverlayBlockingInput()) return;
        const tab = tabs.tabs.find(candidate => candidate.id === tabs.activeId);
        const pane = tab ? tabs.activePane(tab) : undefined;
        const host = pane && document.querySelector(`[data-pane-drop-pane="${CSS.escape(pane.id)}"]`);
        if (host && shouldAutoFocusTerminal(host)) focusActivePane();
      });
    };
    void listenTauriEvent<boolean>('aerotab:window-focus', restore, { kind: 'WebviewWindow', label: 'main' }).then(stop => {
      if (!stop) return;
      if (disposed) stop();
      else unlisten = stop;
    }).catch(() => {});
    return () => {
      disposed = true;
      if (frame) cancelAnimationFrame(frame);
      if (retryTimer) clearTimeout(retryTimer);
      unlisten?.();
    };
  });

  onMount(() => {
    if (isDesktop) return;
    webWsStatus = getWebEventsStatus();
    return subscribeWebEventsStatus((status) => {
      webWsStatus = status;
    });
  });

  // MCP open_terminal only requests a visible connection. The backend must not
  // create a hidden session first: connectProfile owns session + tab creation.
  onMount(() => {
    const eventName = 'aerotab:mcp-open-terminal';
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const handler = (payload: { profileId?: unknown }) => {
      const profileId = payload?.profileId;
      if (disposed || typeof profileId !== 'string' || !profileId) return;
      void (async () => {
        try {
          const profiles = await rpc.call<StoredProfile[]>('profile.list');
          const profile = profiles.find((candidate) => candidate.id === profileId);
          if (!profile || (profile.kind && profile.kind !== 'ssh')) {
            throw new Error(i18n.t('mcp.profileUnavailable'));
          }
          if (!disposed) await connectProfile(profile);
        } catch (error) { onError(`MCP: ${(error as Error).message}`); }
      })();
    };
    void listenTauriEvent<{ profileId?: unknown }>(eventName, handler, { kind: 'Any' })
      .then((stop) => {
        if (disposed) stop?.();
        else if (stop) unlisten = stop;
      })
      .catch((error) => { if (!disposed) onError(`MCP: ${(error as Error).message}`); });
    return () => { disposed = true; unlisten?.(); };
  });

  onMount(() => {
    // Wire action handlers (M5). Bindings are owned by HotkeyManager and
    // loaded from settings asynchronously below.
    hotkeys.registerHandler('new-tab',     () => { void openLocal(); });
    hotkeys.registerHandler('open-profile', () => { pickerOpen = true; });
    hotkeys.registerHandler('close-pane',  () => { void closeActivePane(); });
    hotkeys.registerHandler('next-tab',    () => cycleTab(1));
    hotkeys.registerHandler('prev-tab',    () => cycleTab(-1));
    hotkeys.registerHandler('split-right', () => { void splitActive('row'); });
    hotkeys.registerHandler('split-left',  () => { void splitActive('row', 'before'); });
    hotkeys.registerHandler('split-down',  () => { void splitActive('col'); });
    hotkeys.registerHandler('split-up',    () => { void splitActive('col', 'before'); });
    hotkeys.registerHandler('maximize-pane', () => toggleActivePaneMaximize());
    hotkeys.registerHandler('open-sftp', () => { void openSftpForActivePane(); });
    hotkeys.registerHandler('toggle-sftp-dock', () => toggleCurrentSftpDock());
    hotkeys.registerHandler('toggle-broadcast', () => toggleBroadcast());
    hotkeys.registerHandler('batch-command', () => {
      const tab = tabs.tabs.find((t) => t.id === tabs.activeId);
      const hasSsh = tab?.panes.some((p) => isSshPane(p));
      if (!hasSsh) {
        onError(i18n.t('batchCommand.noSshPanes'));
        return;
      }
      batchCommandOpen = true;
    });
    hotkeys.registerHandler('focus-left',  () => focusPaneDirection('left'));
    hotkeys.registerHandler('focus-right', () => focusPaneDirection('right'));
    hotkeys.registerHandler('focus-up',    () => focusPaneDirection('up'));
    hotkeys.registerHandler('focus-down',  () => focusPaneDirection('down'));
    hotkeys.registerHandler('next-pane',   () => cyclePane(1));
    hotkeys.registerHandler('prev-pane',   () => cyclePane(-1));
    hotkeys.registerHandler('palette',     () => { paletteOpen = true; });
    hotkeys.registerHandler('open-files',  () => { workspacePage = 'files'; });
    hotkeys.registerHandler('settings',    () => openSettings());
    hotkeys.registerHandler('toggle-sidebar', () => { void setSidebarVisible(!sidebarVisible); });
    hotkeys.registerHandler('search',      () => {
      document.dispatchEvent(new CustomEvent('aerotab:search'));
    });
    hotkeys.registerHandler('terminal-copy', () => {
      document.dispatchEvent(new CustomEvent('aerotab:terminal-copy'));
    });
    hotkeys.registerHandler('terminal-scroll-up', () => {
      document.dispatchEvent(new CustomEvent('aerotab:terminal-scroll', { detail: 'pageUp' }));
    });
    hotkeys.registerHandler('terminal-scroll-down', () => {
      document.dispatchEvent(new CustomEvent('aerotab:terminal-scroll', { detail: 'pageDown' }));
    });
    hotkeys.registerHandler('terminal-font-increase', () => {
      document.dispatchEvent(new CustomEvent('aerotab:terminal-font-delta', { detail: 1 }));
    });
    hotkeys.registerHandler('terminal-font-decrease', () => {
      document.dispatchEvent(new CustomEvent('aerotab:terminal-font-delta', { detail: -1 }));
    });
    hotkeys.registerHandler('session-ended-close', () => {
      document.dispatchEvent(new CustomEvent('aerotab:session-ended-action', { detail: 'close' }));
    });
    hotkeys.registerHandler('session-ended-reconnect', () => {
      document.dispatchEvent(new CustomEvent('aerotab:session-ended-action', { detail: 'reconnect' }));
    });
    // Only consume Enter/R when the active pane has ended — otherwise sidebar
    // "Enter to connect" and typing in SFTP never receive the key.
    const sessionEndedActive = () =>
      workspacePage === 'sessions'
      && sessionEndedGate.activeExited
      && !document.activeElement?.closest('[data-aerotab-sftp-pane]');
    hotkeys.registerGuard('session-ended-close', sessionEndedActive);
    hotkeys.registerGuard('session-ended-reconnect', sessionEndedActive);

    const profileActionKeyById = Object.fromEntries(
      Object.entries(PROFILE_SIDEBAR_ACTION_IDS).map(([key, id]) => [id, key]),
    ) as Record<string, ProfileSidebarActionKey>;
    // Only consume profile shortcuts while the sidebar list is focused —
    // otherwise Ctrl+D / Delete / etc. must reach the terminal PTY.
    const profileSidebarActive = () => sidebarFocus.isListFocused();
    for (const actionId of Object.values(PROFILE_SIDEBAR_ACTION_IDS)) {
      hotkeys.registerGuard(actionId, profileSidebarActive);
      hotkeys.registerHandler(actionId, () => {
        if (!sidebarFocus.isListFocused()) return;
        const profileId = sidebarFocus.focusedProfileId;
        if (!profileId) return;
        const profile = savedProfiles.find((p) => p.id === profileId);
        if (!profile) return;
        const handlers = getSidebarProfileHandlers();
        if (!handlers) return;
        const key = profileActionKeyById[actionId];
        if (!key) return;
        runProfileSidebarAction(key, handlers, profile);
      });
    }

    // Load user-overridden bindings from settings.
    void (async () => {
      try {
        const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'hotkeys' });
        if (r.value && typeof r.value === 'object') {
          hotkeys.loadFromMap(r.value as Record<string, string[]>);
        }
      } catch {
        // ignore — defaults remain in effect
      }
    })();

    const isSftpPaneLocalShortcut = (e: KeyboardEvent): boolean => {
      const k = e.key.toLowerCase();
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && ['t', 'f', 'l', 'd', 'a'].includes(k)) return true;
      if ((e.ctrlKey || e.metaKey) && e.altKey && k === 'c') return true;
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && !e.altKey && k === 'c') return true;
      if (e.altKey && !e.ctrlKey && !e.metaKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) return true;
      if (!e.ctrlKey && !e.altKey && !e.metaKey) {
        if (['F2', 'F5', 'Delete', 'Enter'].includes(e.key)) return true;
        if (e.shiftKey && k === 'r') return true;
      }
      return false;
    };

    kbdHandler = (e: KeyboardEvent) => {
      if (mobileNavOpen && e.key === 'Escape') {
        mobileNavOpen = false;
        e.preventDefault();
        return;
      }
      const terminalFocused = (() => {
        const el = e.target instanceof Element ? e.target : document.activeElement;
        if (!(el instanceof Element)) return false;
        return !!el.closest('.xterm, .terminal-host, [data-aerotab-terminal]');
      })();
      const inSftpPane = (() => {
        const el = e.target instanceof Element ? e.target : document.activeElement;
        return el instanceof Element && !!el.closest('[data-aerotab-sftp-pane]');
      })();
      // Block WebView reload (including inside modals/overlays), while letting terminal Ctrl+R/F5 and non-input SFTP F5 pass through.
      if (!terminalFocused && (e.key === 'F5' || ((e.ctrlKey || e.metaKey) && !e.altKey && (e.key === 'r' || e.key === 'R')))) {
        e.preventDefault();
        if (!(inSftpPane && e.key === 'F5' && !isEditableTarget(e.target))) return;
      }
      if (isOverlayBlockingInput()) return;
      if (document.querySelector('[data-remote-grab-active="true"]')) return;
      // Native HWND/GTK/NSView focus does not emit DOM focusin. Do not let
      // the previously focused sidebar keep profile-action guards enabled.
      if (e.target instanceof Element && e.target.closest('[data-native-session]')) sidebarFocus.clearFocused();
      if (
        isAiCopyShortcut(e)
        || shouldDeferToTextInput(e, { allowTerminalHelper: sessionEndedGate.activeExited })
      ) return;
      if (inSftpPane && isSftpPaneLocalShortcut(e)) return;
      // Let focused buttons inside the ended-session chip handle their own Enter activation.
      if (
        sessionEndedGate.activeExited
        && e.key === 'Enter' && !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey
        && e.target instanceof HTMLButtonElement
        && e.target.closest('.terminal-status-chip')
      ) return;
      hotkeys.dispatch(e);
    };
    window.addEventListener('keydown', kbdHandler, true);
    const onFocusIn = (ev: FocusEvent) => {
      const target = ev.target;
      if (!(target instanceof Element)) return;
      if (!target.closest('[data-aerotab-sidebar-profiles]')) {
        sidebarFocus.clearFocused();
      }
    };
    document.addEventListener('focusin', onFocusIn, true);
    const onSessionReplaced = (ev: Event) => {
      const detail = (ev as CustomEvent<{ oldId: string; session: SessionMeta }>).detail;
      if (!detail?.oldId || !detail.session) return;
      const restore = restoreMap.get(detail.oldId);
      if (restore) {
        restoreMap.delete(detail.oldId);
        restoreMap.set(detail.session.id, restore);
        schedulePersistOpenTabs();
      }
    };
    document.addEventListener('aerotab:settings-changed', onAppSettingsChanged);
    document.addEventListener(PROFILES_CHANGED, onProfilesChanged);
    document.addEventListener('aerotab:session-replaced', onSessionReplaced);
    const onImportConnectionsOpen = () => { importWizardOpen = true; };
    document.addEventListener(IMPORT_CONNECTIONS_OPEN, onImportConnectionsOpen);
    installPaneDragGlobalHandlers();
    let winResizeTimer: ReturnType<typeof setTimeout> | null = null;
    const onWindowResize = () => {
      if (winResizeTimer) clearTimeout(winResizeTimer);
      winResizeTimer = setTimeout(() => {
        winResizeTimer = null;
        const ids = tabs.tabs.flatMap((t) => t.panes.map((p) => p.id));
        if (ids.length) dispatchFitAllPanes(ids);
      }, 100);
    };
    window.addEventListener('resize', onWindowResize);
    const unsubPaneDrop = subscribePanePointerDrop(({ source, hit }) => {
      if (hit.kind === 'pane') {
        tabs.movePaneBetweenTabs(source.tabId, source.paneId, hit.tabId, hit.paneId, hit.side);
      } else {
        tabs.mergePaneIntoTab(source.tabId, source.paneId, hit.tabId);
        tabs.activate(hit.tabId);
      }
      requestAnimationFrame(() => dispatchFocusPane(source.paneId));
    });
    return () => {
      window.removeEventListener('resize', onWindowResize);
      if (winResizeTimer) clearTimeout(winResizeTimer);
      document.removeEventListener('focusin', onFocusIn, true);
      document.removeEventListener(PROFILES_CHANGED, onProfilesChanged);
      document.removeEventListener('aerotab:session-replaced', onSessionReplaced);
      document.removeEventListener(IMPORT_CONNECTIONS_OPEN, onImportConnectionsOpen);
      unsubPaneDrop();
    };
  });
  onDestroy(() => {
    if (kbdHandler) window.removeEventListener('keydown', kbdHandler, true);
    if (authRequiredListener) {
      window.removeEventListener(WEB_AUTH_REQUIRED_EVENT, authRequiredListener);
      authRequiredListener = null;
    }
    document.removeEventListener('aerotab:settings-changed', onAppSettingsChanged);
    document.removeEventListener(PROFILES_CHANGED, onProfilesChanged);
    clearHostStatsPoll();
  });
  // Keep palette profile list fresh whenever it opens.
  $effect(() => {
    if (paletteOpen) {
      void refreshProfileList();
      void loadSessionWorkspaces();
    }
  });

  // M9 — re-persist the open-tabs list whenever it changes (add / close /
  // reorder). Reads `tabs.revision` and `activeId` so Svelte tracks both.
  $effect(() => {
    void tabs.revision;
    void tabs.activeId;
    // resizeSplit replaces layout without bumping revision; traverse the actual tree.
    void JSON.stringify(snapshotSessionLayout(tabs.tabs,restoreMap));
    schedulePersistOpenTabs();
  });

  // Live-preview bridge: any section that calls `settingsCoord.bumpRev()`
  // (e.g. ColorScheme, Window) needs every open TerminalPane to re-read its
  // settings. PaneGrid passes `settingsRev` down to TerminalPane, which has
  // an effect reacting to it.
  $effect(() => {
    settingsRev = settingsCoord.rev;
  });

  // Block wheel/pointer from reaching xterm while a full-screen modal is open.
  $effect(() => {
    const overlayOpen =
      settingsOpen
      || paletteOpen
      || pickerOpen
      || batchCommandOpen
      || importWizardOpen
      || sftpWindows.length > 0;
    if (overlayOpen) {
      document.body.dataset.modalOverlay = 'true';
      syncAerotabOverlayMarker(true);
      const active = document.activeElement;
      if (active instanceof HTMLElement && active.closest('.xterm, .terminal-surface')) {
        active.blur();
      }
    } else {
      delete document.body.dataset.modalOverlay;
      syncAerotabOverlayMarker(false);
    }
  });

  // Sync overlay marker for data-aerotab-modal, data-aerotab-menu-open,
  // data-aerotab-tab-list, and dialog[open] so focus guards see overlays promptly.
  onMount(() => {
    const sync = () => {
      syncAerotabOverlayMarker(isOverlayBlockingInput());
    };
    const observer = new MutationObserver(sync);
    observer.observe(document.body, {
      subtree: true, childList: true, attributes: true,
      attributeFilter: ['open', 'data-modal-overlay', 'data-aerotab-modal',
        'data-aerotab-menu-open', 'data-aerotab-tab-list'],
    });
    sync();
    return () => { observer.disconnect(); syncAerotabOverlayMarker(false); };
  });

  $effect(() => {
    void tabs.revision;
    void tabs.activeId;
    void hostStatsEnabled;
    void hostStatsIntervalSec;
    const key = activeHostStatsKey();
    const pane = currentActivePane();
    const visible = workspacePage === 'sessions';
    hostStatsSeq += 1;
    clearHostStatsPoll();
    hostStats = null;
    if (!hostStatsEnabled || !key || !visible) {
      hostStatsStatus = 'idle';
      return;
    }
    hostStatsStatus = 'loading';
    if (pane?.profileId) {
      // Only the active pane and polling settings own this lease. Catalog
      // refreshes and synchronous watcher callbacks must not restart its timer.
      const id = pane.profileId;
      return untrack(() => {
        const monitoring = getHostMonitoring(rpc);
        monitoring.setProfiles(savedProfiles);
        const update = () => {
          const snapshot = monitoring.service.snapshot(id);
          // Do not read hostStats: synchronous subscription callbacks must not
          // make the output of this effect one of its own dependencies.
          const stats = snapshot.latest?.stats ?? null;
          hostStats = stats;
          hostStatsStatus = snapshot.error ? 'unavailable' : stats ? 'ok' : 'loading';
          hostStatsUpdatedAt = snapshot.latest?.at ?? null;
        };
        const unwatch = monitoring.service.watch(update);
        const release = monitoring.service.subscribe(id, Math.max(10, hostStatsIntervalSec) * 1000);
        update();
        return () => { release(); unwatch(); };
      });
    }
    void refreshHostStats();
    hostStatsPollHandle = window.setInterval(() => {
      if (document.hidden || workspacePage !== 'sessions') return;
      void refreshHostStats();
    }, Math.max(10, hostStatsIntervalSec) * 1000);
    const onStatsVisibility = () => {
      if (!document.hidden && workspacePage === 'sessions') {
        void refreshHostStats();
      }
    };
    document.addEventListener('visibilitychange', onStatsVisibility);
    return () => {
      document.removeEventListener('visibilitychange', onStatsVisibility);
      clearHostStatsPoll();
    };
  });
</script>

<div class="h-full w-full flex flex-row overflow-hidden app-shell">
  <PrimaryNav page={workspacePage} expanded={sidebarVisible} sessionCount={tabs.tabs.length}
    mobileOpen={mobileNavOpen} onCloseMobile={() => { mobileNavOpen = false; }}
    onNavigate={navigateWorkspace} onToggle={() => { void setSidebarVisible(!sidebarVisible); }}
    onSettings={() => openSettings('application')} onAppearance={() => openSettings('appearance')} />
  <div class="resource-host" class:workspace-hidden={workspacePage !== 'hosts'}>
    <div
      class="flex flex-col h-full min-w-0 flex-1"
    >
      <ResourceWorkspace
        active={workspacePage === 'hosts'}
        onImportProfiles={() => { importWizardOpen = true; }}
        {rpc}
        bind:this={sidebar}
        {connectProfile}
        openProfileModal={(p, opts) => profileModal?.open(p, opts)}
        openSerialModal={() => serialModal?.open()}
        openSftp={(p) => { if (p.kind === 'ssh') { workspacePage = 'sessions'; openSftpDock({ profileId: p.id, name: p.name, ssh: p.ssh }); } }}
        openSettings={() => openSettings()}
        onShowTransfer={() => openFileTransferWindow()}
        {onError}
      />
    </div>
  </div>
  <section class="resource-host" class:workspace-hidden={workspacePage !== 'files'}>
    {#if filesWorkspaceMounted}
      {#await loadLazy('FilesWorkspace', () => import('./components/FilesWorkspace.svelte')) then { default: FilesWorkspace }}
        <FilesWorkspace {rpc} profiles={savedProfiles} onOpenInTerminal={openTerminalFromSftp} {onError} bind:this={filesWorkspace} />
      {/await}
    {/if}
  </section>
  {#if workspacePage !== 'hosts' && workspacePage !== 'sessions' && workspacePage !== 'files'}
    <section class="resource-host">
      {#if workspacePage === 'monitoring'}
        {#await loadLazy('MonitoringWorkspace', () => import('./components/MonitoringWorkspace.svelte')) then { default: MonitoringWorkspace }}
          <MonitoringWorkspace {rpc} profiles={savedProfiles} {onError} />
        {/await}
      {:else if workspacePage === 'notes'}
        {#await loadLazy('NotesWorkspace', () => import('./components/notes/NotesWorkspace.svelte')) then { default: NotesWorkspace }}
          <NotesWorkspace {rpc} profiles={savedProfiles} {onError} />
        {/await}
      {:else if workspacePage === 'scripts'}
        {#await loadLazy('ScriptsWorkspace', () => import('./components/ScriptsWorkspace.svelte')) then { default: ScriptsWorkspace }}
          <ScriptsWorkspace {rpc} profiles={savedProfiles} {onError} />
        {/await}
      {:else if workspacePage === 'proxies'}
        {#await loadLazy('ProxyWorkspace', () => import('./components/ProxyWorkspace.svelte')) then { default: ProxyWorkspace }}
          <ProxyWorkspace {rpc} profiles={savedProfiles} {onError} />
        {/await}
      {:else if workspacePage === 'forwarding'}
        {#await loadLazy('ForwardingWorkspace', () => import('./components/ForwardingWorkspace.svelte')) then { default: ForwardingWorkspace }}
          <ForwardingWorkspace {rpc} profiles={savedProfiles} {onError} />
        {/await}
      {:else}
        {#await loadLazy('ResourcesWorkspace', () => import('./components/ResourcesWorkspace.svelte')) then { default: ResourcesWorkspace }}
          <ResourcesWorkspace {rpc} profiles={savedProfiles} {onError} section={workspacePage === 'keychain' ? 'vault' : workspacePage === 'knownHosts' ? 'known-hosts' : 'logs'} />
        {/await}
      {/if}
    </section>
  {/if}
  <main class="session-workspace flex flex-col flex-1 min-w-0 min-h-0 overflow-hidden bg-[var(--color-panel)]" class:workspace-hidden={workspacePage !== 'sessions'}>
    <div class="flex flex-col flex-1 min-h-0 min-w-0">
      <TabBar
        {rpc}
        onAddTab={() => (pickerOpen = true)}
        onAddTransferTab={() => openFileTransferWindow()}
        onSplit={(direction) => { void splitActive(direction); }}
        onSplitLeft={() => { void splitActive('row', 'before'); }}
        onSplitUp={() => { void splitActive('col', 'before'); }}
        onOpenSftp={() => { void openSftpForActivePane(); }}
        onDuplicateTab={(tab) => { void duplicateTab(tab); }}
        onCloseTab={(tab) => { closeTabSessions(tab); }}
        onCloseOthers={(id) => { closeOtherTabs(id); }}
        onCloseToRight={(idx) => { closeTabsToRight(idx); }}
        onCloseAll={() => { closeAllTabs(); }}
      />

      <div class="session-auxiliary-toolbar">
        {#if tabs.tabs.length > 0}
          <div class="quick-opacity-wrap" bind:this={opacityPopoverRef}>
            <button
              type="button"
              class="btn-ghost quick-opacity-trigger"
              aria-expanded={opacityPopoverOpen}
              aria-haspopup="dialog"
              aria-pressed={quickOpacity < 100}
              title={i18n.t('shell.opacityTitle')}
              onclick={() => { opacityPopoverOpen = !opacityPopoverOpen; syncQuickOpacity(); }}
            >
              <SlidersHorizontal size={12} />
              <span>{i18n.t('shell.opacity')} {quickOpacity}%</span>
            </button>
            {#if opacityPopoverOpen}
              <div
                class="quick-opacity-popover"
                role="dialog"
                aria-label={i18n.t('shell.opacityTitle')}
              >
                <div class="quick-opacity-header">
                  <span>{i18n.t('settings.terminal.opacity', { value: quickOpacity })}</span>
                </div>
                <input
                  type="range"
                  min="40"
                  max="100"
                  step="1"
                  aria-label={i18n.t('shell.opacityTitle')}
                  value={quickOpacity}
                  oninput={(e) => previewQuickOpacity(Number(e.currentTarget.value))}
                  onchange={(e) => { void commitQuickOpacity(Number(e.currentTarget.value)); }}
                />
                <div class="quick-opacity-presets">
                  {#each [65, 80, 90, 100] as preset}
                    <button
                      type="button"
                      class="btn-ghost"
                      aria-pressed={quickOpacity === preset}
                      onclick={() => { void commitQuickOpacity(preset); }}
                    >{preset === 100 ? i18n.t('shell.opacityReset') : `${preset}%`}</button>
                  {/each}
                </div>
                {#if launchedOpaque && quickOpacity < 100}
                  <p class="quick-opacity-hint">{i18n.t('settings.terminal.opacityRestartHint')}</p>
                {/if}
              </div>
            {/if}
          </div>
        {/if}
        <button class="btn-ghost" disabled={!activePane || !isSshPane(activePane)} aria-pressed={hasOpenSftpDock && !currentSftpCollapsed} onclick={()=>{void openSftpForActivePane();}}>{i18n.t('shell.files')}</button>
        <button class="btn-ghost" disabled={!activePane || !isSshPane(activePane)} aria-pressed={sessionPanelVisible.system} onclick={() => toggleSessionAuxiliary('system')}>{i18n.t('shell.system')}</button>
        <button class="btn-ghost" disabled={!tabs.activeId} aria-pressed={sessionPanelVisible.notes} onclick={() => toggleSessionAuxiliary('notes')}>{i18n.t('shell.notes')}</button>
        <button class="btn-ghost" aria-pressed={operationsVisible} onclick={() => operationsVisible = !operationsVisible}>{operationsText.title}</button>
        <button class="btn-ghost" aria-pressed={aiVisible} onclick={() => aiVisible = !aiVisible}>{i18n.t('ai.title')}</button>
      </div>
      {#snippet aiPanel()}
        <AIChat {rpc} {settingsRev} {troubleshootSeed} paneDirectory={aiPaneDirectory} onAddIncidentEvidence={addIncidentEvidence}
          activeSessionId={activePane?.connection ? undefined : activePane?.id}
          panelVisible={aiVisible && workspacePage === 'sessions'}
          onAiEnabled={enabled => { aiTroubleshootEnabled = enabled; if (!enabled) troubleshootSeed = undefined; }}
          onSettings={() => openSettings('ai')} />
      {/snippet}
      {#snippet operationsPanel()}
        {#if operationsVisible}
          {#await loadLazy('OperationsWorkbench', () => import('./components/OperationsWorkbench.svelte')) then { default: OperationsWorkbench }}
            <OperationsWorkbench {rpc} visible={operationsVisible && workspacePage === 'sessions'} bind:record={incident} panes={inspectionPanes}
              onFocusPane={showInspectionPane} onAddEvidence={addIncidentEvidence} captureScene={captureOperationsScene}
              reopenScene={reopenOperationsScene} profileIds={sharedCatalog.profiles.filter(profile => profile.kind === 'ssh').map(profile => profile.id)} />
          {/await}
        {/if}
      {/snippet}
      <Workbench extraPanels={[{id:'ai-chat',type:'ai',title:i18n.t('ai.title'),content:aiPanel,visible:aiVisible},{id:'operations',type:'operations',title:operationsText.title,content:operationsPanel,visible:operationsVisible}]} notesVisible={sessionPanelVisible.notes} systemVisible={sessionPanelVisible.system} sftpVisible={hasOpenSftpDock && !currentSftpCollapsed}>
        {#snippet terminal()}
        <div class="absolute inset-0">
          {#each tabs.tabs as tab (tab.id)}
            <div class="absolute inset-0" hidden={tabs.activeId !== tab.id}>
              {#if tab.kind !== 'transfer'}
                <PaneGrid
                  {rpc}
                  {tab}
                  settingsRev={settingsRev}
                  onRetryProfile={retryProfilePane}
                  onRequestVaultUnlock={() => { void vaultUnlockModal?.open(); }}
                  onOpenRemoteExternal={isDesktop ? openRemoteExternalPane : undefined}
                  onReconnectRemote={reconnectRemotePaneFromGrid}
                  tabVisible={workspacePage === 'sessions' && tabs.activeId === tab.id}
                  broadcastEnabled={broadcastOn}
                  broadcastTargetIds={broadcastTargets}
                  onAiTroubleshoot={aiTroubleshootEnabled ? stageAiTroubleshoot : undefined}
                  onOpenSftp={() => { void openSftpForActivePane(); }}
                  onSplitRight={() => { void splitActive('row'); }}
                  onSplitDown={() => { void splitActive('col'); }}
                  {onError}
                />
              {/if}
            </div>
          {/each}
          {#if tabs.tabs.length === 0}
            <div class="absolute inset-0 grid place-items-center bg-[var(--color-bg)] text-[var(--color-fg-muted)] text-[12.5px]">
              <div class="text-center max-w-[280px]">
                <img src={logoUrl} alt="" class="aerotab-logo mx-auto mb-3 w-12 h-12 rounded-lg opacity-90" width="48" height="48" />
                <div class="text-[var(--color-fg)] font-medium">{i18n.t('app.empty.title')}</div>
                <div class="opacity-70 mt-1">{i18n.t('app.empty.subtitle')}</div>
              </div>
            </div>
          {/if}
        </div>
        {/snippet}
        {#snippet notes()}
          {#if sessionPanelVisible.notes}
            {#await loadLazy('SessionNotesPanel', () => import('./components/notes/SessionNotesPanel.svelte')) then { default: SessionNotesPanel }}
              <SessionNotesPanel {rpc} profileId={activePane?.profileId ?? null} {onError} />
            {/await}
          {/if}
        {/snippet}
        {#snippet system()}<HostSystemPanel {rpc} profileId={activePane && isSshPane(activePane) ? (activePane.profileId ?? null) : null} {onError} />{/snippet}
        {#snippet sftp()}
        <!-- Keep SFTP browsers mounted for every tab with an open dock (like terminal panes). -->
        {#if sftpDockKeepAliveTabs.length > 0}
          {#if hasOpenSftpDock && currentSftpCollapsed}
            <div class="w-9 shrink-0 border-l border-[var(--color-border-soft)] bg-[var(--color-panel)] flex flex-col items-center py-2 gap-1 shadow-[inset_1px_0_0_var(--color-border-soft)]">
              <button
                type="button"
                class="btn-ghost p-1.5 text-[var(--color-accent-text)]"
                title={i18n.t('sftp.expandDock')}
                aria-label={currentSftpDock
                  ? i18n.t('sftp.expandDock') + ': ' + currentSftpDock.name
                  : i18n.t('sftp.expandDock')}
                onclick={() => setCurrentSftpCollapsed(false)}
              >
                <PanelRightOpen size={15} />
              </button>
              {#if currentSftpDock}
                <span class="text-[12px] text-[var(--color-fg-muted)] [writing-mode:vertical-rl] rotate-180 truncate max-h-[120px]" title={currentSftpDock.name}>
                  {currentSftpDock.name}
                </span>
                {#if (dockTransferCounts[activeSftpKey] ?? 0) > 0}
                  <span class="text-[12px] px-1 py-0.5 rounded bg-[var(--color-accent-soft)] text-[var(--color-accent-text)]">
                    {dockTransferCounts[activeSftpKey]}
                  </span>
                {/if}
              {/if}
              <button
                type="button"
                class="btn-ghost mt-auto p-1 hover:!text-[var(--color-danger)]"
                title={i18n.t('sftp.closeDock')}
                aria-label={i18n.t('sftp.closeDock')}
                onclick={() => closeSftpDock()}
              >
                <X size={13} />
              </button>
            </div>
          {/if}
          <div
            class="relative shrink-0 h-full min-w-0 overflow-hidden"
            class:border-l={hasOpenSftpDock && !currentSftpCollapsed}
            class:border-[var(--color-border-soft)]={hasOpenSftpDock && !currentSftpCollapsed}
            style="width:100%;height:100%;"
            aria-hidden={!(hasOpenSftpDock && !currentSftpCollapsed)}
          >
            {#each sftpDockKeepAliveTabs as dockTab (dockTab.id)}
              {@const dockTarget = sftpDockTargetForTab(dockTab)}
              {@const dockLoading = sftpDockLoadingForTab(dockTab)}
              {@const dockVisible = tabs.activeId === dockTab.id && hasOpenSftpDock && !currentSftpCollapsed}
              <div class="absolute inset-0" hidden={!dockVisible}>
                {#if dockLoading && !dockTarget}
                  <div class="h-full grid place-items-center px-3 text-center text-[12px] text-[var(--color-fg-muted)]">
                    {i18n.t('sftp.dockLoading')}
                  </div>
                {:else if dockTarget}
                  {#key `${dockTab.id}|${dockTarget.ssh.host}|${dockTarget.ssh.port}|${dockTarget.ssh.user}`}
                  {#await loadLazy('SftpBrowser', () => import('./components/SftpBrowser.svelte')) then { default: SftpBrowser }}
                  <SftpBrowser
                    {rpc}
                    registryId={`dock-${dockTab.id}`}
                    terminalSessionId={sftpDockSessionIdForTab(dockTab)}
                    source={dockTarget}
                    mode="dock"
                    dockWidthPx={sftpDockWidthPx}
                    transferPanelHeightPx={sftpDockTransferHeightPx}
                    onTransferPanelHeightChange={(h) => {
                      sftpDockTransferHeightPx = h;
                      void persistSftpDockSettings();
                    }}
                    onActiveTransferCountChange={(count) => onDockTransferCountChange(dockTab.id, count)}
                    onRemoteCrossTransfer={onDockRemoteCrossTransfer}
                    onOpenTransferCenter={() => { openFileTransferWindow(); }}
                    onClose={() => closeSftpDock(dockTab.id)}
                    onCollapse={() => { sftpDockCollapsed = { ...sftpDockCollapsed, [dockTab.id]: true }; }}
                    onPopOut={(sudo) => openSftpWindow({ ...dockTarget, sudo })}
                    onOpenInTerminal={openTerminalFromSftp}
                    {onError}
                  />
                  {/await}
                  {/key}
                {:else}
                  <div class="h-full grid place-items-center px-3 text-center text-[12px] text-[var(--color-fg-muted)]">
                    {i18n.t('sftp.dockNoTarget')}
                  </div>
                {/if}
              </div>
            {/each}
          </div>
        {/if}
        {/snippet}
      </Workbench>
    </div>



    <footer class="shrink-0 px-3 py-1.5 border-t border-[var(--color-border-soft)] bg-[var(--color-panel)] flex items-center gap-3
                   text-[12px] text-[var(--color-fg-muted)]">
      <button type="button"
              class="btn-ghost p-0.5 footer-nav-btn"
              title={typeof window !== 'undefined' && window.matchMedia('(max-width: 640px)').matches ? i18n.t(mobileNavOpen ? 'web.mobile.closeNav' : 'web.mobile.openNav') : (sidebarVisible ? i18n.t('app.footer.hideSidebar') : i18n.t('app.footer.showSidebar'))}
              aria-label={typeof window !== 'undefined' && window.matchMedia('(max-width: 640px)').matches ? i18n.t(mobileNavOpen ? 'web.mobile.closeNav' : 'web.mobile.openNav') : (sidebarVisible ? i18n.t('app.footer.hideSidebar') : i18n.t('app.footer.showSidebar'))}
              onclick={() => {
                if (typeof window !== 'undefined' && window.matchMedia('(max-width: 640px)').matches) {
                  mobileNavOpen = !mobileNavOpen;
                } else {
                  void setSidebarVisible(!sidebarVisible);
                }
              }}>
        {#if sidebarVisible}<PanelLeftClose size={13} />{:else}<PanelLeftOpen size={13} />{/if}
      </button>
      <span class="truncate {statusState.level === 'error' ? 'text-[var(--color-danger)]' : ''}" title={statusState.text}>{statusState.text}</span>
      {#if statusState.level === 'error'}
        <button
          type="button"
          class="btn-ghost p-0.5 hover:!text-[var(--color-danger)]"
          title={i18n.t('app.status.dismiss')}
          aria-label={i18n.t('app.status.dismiss')}
          onclick={dismissStatus}
        >
          <X size={12} />
        </button>
      {/if}
      {#if terminalFrontendKind}
        <span
          class="px-1.5 py-0.5 rounded text-[12px] shrink-0 font-sans bg-[var(--color-panel-2)] text-[var(--color-fg-muted)]"
          title={i18n.t('app.footer.terminalFrontendTitle', { kind: terminalFrontendKind })}
        >
          {#if terminalFrontendKind === 'native'}
            {i18n.t('app.footer.terminalNative')}
          {:else if terminalFrontendKind === 'pending'}
            {i18n.t('app.footer.terminalPending')}
          {:else if terminalFrontendKind === 'unavailable'}
            {i18n.t('app.footer.terminalFailed')}
          {:else}
            {i18n.t('app.footer.terminalXterm', { kind: terminalFrontendKind.replace('xterm-', '') })}
          {/if}
        </span>
      {/if}
      {#if hostStatsEnabled && hostStatsStatus === 'ok' && hostStats}
        <span class="hidden lg:inline-flex items-center gap-2 truncate max-w-[520px]" title={hostStatsTitle(hostStats)}>
          <span class="truncate">{formatHostStats(hostStats)}</span>
          {#if hostStatsUpdatedAt}
            <span class="shrink-0 opacity-70">{i18n.t('app.footer.statsUpdated', { time: formatHostStatsUpdated(hostStatsUpdatedAt) })}</span>
          {/if}
        </span>
        <button
          type="button"
          class="btn-ghost hidden lg:inline p-0.5"
          title={i18n.t('app.footer.refreshStats')}
          aria-label={i18n.t('app.footer.refreshStats')}
          onclick={() => { void refreshHostStats(); }}
        >
          <RefreshCw size={12} />
        </button>
      {:else if hostStatsEnabled && hostStatsStatus === 'loading'}
        <span class="hidden lg:inline text-[var(--color-fg-muted)]">{i18n.t('app.footer.statsLoading')}</span>
      {:else if hostStatsEnabled && hostStatsStatus === 'unavailable'}
        <span class="hidden lg:inline text-[var(--color-fg-muted)]" title={i18n.t('app.footer.hostStatsUnavailable')}>{i18n.t('app.footer.statsUnavailable')}</span>
      {/if}
      {#if broadcastOn}
        <span class="px-1.5 py-0.5 rounded text-[12px] bg-[var(--color-accent-soft)] text-[var(--color-accent-text)]" title={i18n.t('app.footer.broadcastOn')}>
          Bcast
        </span>
      {/if}
      <span class="ml-auto">{i18n.t('app.footer.sessions', { count: tabs.tabs.length, suffix: tabs.tabs.length === 1 ? '' : 's' })}</span>
      {#if !isDesktop && webAuthenticated && webWsStatus !== 'idle'}
        <span
          class="inline-flex items-center gap-1.5 rounded-full border border-[var(--color-border-soft)] bg-[var(--color-bg-soft)] px-2 py-0.5 text-[11px]"
          title={webWsStatus === 'connected' ? i18n.t('web.footer.wsConnectedTitle') : i18n.t('web.footer.wsReconnectingTitle')}
        >
          <span
            aria-hidden="true"
            class="h-1.5 w-1.5 rounded-full {webWsStatus === 'connected' ? 'bg-[var(--color-success)]' : 'bg-[var(--color-warning)] animate-pulse'}"
          ></span>
          <span>{webWsStatus === 'connected' ? i18n.t('web.footer.wsConnected') : i18n.t('web.footer.wsReconnecting')}</span>
        </span>
      {/if}
      {#if !isDesktop && webAuthenticated}
        <button
          type="button"
          class="btn-ghost inline-flex items-center gap-1 min-h-[28px] px-2 py-0.5 text-[11px] web-lock-btn"
          title={i18n.t('web.footer.lockTitle')}
          aria-label={i18n.t('web.footer.lockTitle')}
          onclick={() => { void handleWebLogout(); }}
        >
          <LogOut size={12} aria-hidden="true" />
          <span>{i18n.t('web.footer.lock')}</span>
        </button>
      {/if}
      {#if coreVersion}<span>v{coreVersion}</span>{/if}
    </footer>
  </main>
</div>

<ProfileModal
  {rpc}
  bind:this={profileModal}
  onSaved={() => { void refreshProfileList(); void sidebar?.refresh(); }}
  onClosed={() => focusActivePane()}
  onOpenVault={() => openSettings('vault')}
  {onError}
/>
<VaultUnlockModal
  {rpc}
  bind:this={vaultUnlockModal}
  {onError}
  onUnlocked={() => { setStatus(i18n.t('sync.vaultUnlocked')); }}
  onSkip={() => { requestAnimationFrame(() => focusActivePane()); }}
/>
<SerialModal {rpc} bind:this={serialModal} {onError} />
{#if importWizardOpen}
  {#await loadLazy('ImportConnectionsWizard', () => import('./components/ImportConnectionsWizard.svelte')) then { default: ImportConnectionsWizard }}
    <ImportConnectionsWizard
      {rpc}
      open={importWizardOpen}
      onClose={() => { importWizardOpen = false; }}
      {onError}
      onSummary={(msg) => {
        setStatus(msg);
        void refreshProfileList();
        void sidebar?.refresh();
      }}
    />
  {/await}
{/if}
<AppConfirmDialog />
{#if webAuthenticated && webCapabilities.mcp}<McpBatchApproval {rpc} />{/if}
{#if !isDesktop && webAuthChecked && !webAuthenticated}
  <WebAuthGate onAuthenticated={handleWebAuthenticated} />
{/if}
{#if settingsOpen}
  {#await loadLazy('SettingsLayout', () => import('./components/settings/SettingsLayout.svelte')) then { default: SettingsLayout }}
    <SettingsLayout
      {rpc}
      {buildId}
      initialSection={settingsInitialSection}
      onClose={closeSettings}
      onSettingsChanged={() => { void refreshAppFromSettingsStore(); }}
      {onError}
    />
  {/await}
{/if}
{#if paletteOpen}
  <CommandPalette
    actions={buildActions()}
    onClose={() => {
      paletteOpen = false;
      requestAnimationFrame(() => focusActivePane());
    }}
  />
{/if}
{#if batchCommandOpen}
  {#await loadLazy('BatchCommandModal', () => import('./components/BatchCommandModal.svelte')) then { default: BatchCommandModal }}
    <BatchCommandModal
      tabs={tabs.tabs}
      activeTabId={tabs.activeId}
      onSend={async (sessionIds, command) => {
        const data = b64encode(new TextEncoder().encode(command));
        const ids = sessionIds.filter(id => !id.startsWith('pending-profile:'));
        if (ids.length) await rpc.call('session.writeMany', { ids, data });
      }}
      onClose={() => {
        batchCommandOpen = false;
        requestAnimationFrame(() => focusActivePane());
      }}
    />
  {/await}
{/if}
{#if pickerOpen}
  {#await loadLazy('ProfileSelector', () => import('./components/ProfileSelector.svelte')) then { default: ProfileSelector }}
    <ProfileSelector
      {rpc}
      busy={pickerConnecting}
      canSplit={tabs.tabs.some((tab) => tab.id === tabs.activeId && tab.kind === 'terminal' && !!tabs.activePane(tab))}
      onSplit={onPickerSplit}
      onClose={() => {
        if (pickerConnecting) return;
        pickerOpen = false;
        requestAnimationFrame(() => focusActivePane());
      }}
      onOpen={onPickerItem}
    />
  {/await}
{/if}
{#each sftpWindows as win (win.id)}
  {#await loadLazy('SftpBrowser', () => import('./components/SftpBrowser.svelte')) then { default: SftpBrowser }}
    <SftpBrowser
      {rpc}
      registryId={`win-${win.id}`}
      source={win.target}
      mode="modal"
      onOpenInTerminal={(req) => {
        closeSftpWindow(win.id);
        void openTerminalFromSftp(req);
      }}
      onClose={() => closeSftpWindow(win.id)}
      {onError}
    />
  {/await}
{/each}

<style>
  .resource-host {
    display: flex;
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .workspace-hidden {
    display: none !important;
  }
  .session-workspace {
    min-height: 0;
  }
  .session-auxiliary-toolbar {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 4px;
    padding: 3px 10px;
    background: var(--color-panel);
    border-bottom: 1px solid var(--color-border-soft);
  }
  .session-auxiliary-toolbar button {
    min-height: 24px;
    padding: 2px 9px;
    font-size: var(--text-meta);
    font-weight: 500;
    border-radius: var(--radius-xs);
  }
  .session-auxiliary-toolbar button[aria-pressed="true"] {
    color: var(--color-accent-text);
    background: var(--color-accent-soft);
    border-color: color-mix(in oklab, var(--color-accent-text) 35%, var(--color-border-soft));
  }
  .quick-opacity-wrap {
    position: relative;
    margin-right: auto;
    display: inline-flex;
    align-items: center;
  }
  .quick-opacity-trigger {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-variant-numeric: tabular-nums;
  }
  .quick-opacity-popover {
    position: absolute;
    top: calc(100% + 6px);
    left: 0;
    z-index: var(--z-menu);
    width: 260px;
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    background: var(--color-panel);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-lg);
  }
  .quick-opacity-header {
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--color-fg);
    font-variant-numeric: tabular-nums;
  }
  .quick-opacity-popover input[type="range"] {
    width: 100%;
    cursor: pointer;
  }
  .quick-opacity-presets {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .quick-opacity-presets button {
    font-size: 11px;
    padding: 2px 7px;
    min-height: 22px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-xs);
    font-variant-numeric: tabular-nums;
  }
  .quick-opacity-hint {
    margin: 0;
    font-size: 11px;
    line-height: 1.45;
    color: var(--color-warning);
  }
  @media (pointer: coarse), (max-width: 640px) {
    .footer-nav-btn,
    .web-lock-btn {
      min-height: 36px;
      min-width: 36px;
      padding-inline: 8px;
    }
  }
</style>
