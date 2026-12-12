<script lang="ts">
  // M2 — Profile picker dropdown. Modelled after classic terminal's "Select profile or
  // enter an address" overlay: address input at top; grouped lists of
  // Recent, custom groups, user-saved profiles, built-in shells, and
  // entries imported from ~/.ssh/config.
  //
  // The picker is purely presentational: it asks the parent to open the
  // chosen entry via `onOpen`. Recent profiles are persisted under the
  // settings key `recentProfiles` as an array of profile-id strings.

  import { onMount, tick } from 'svelte';
  import {
    Eraser, Monitor, Terminal as TerminalIcon, ArrowRight, Zap, ArrowLeft, Eye, EyeOff, FolderOpen,
  } from '@lucide/svelte';
  import type { RpcClient } from '../lib/rpc';
  import type { SshAuth, SshProfileSpec, StoredProfile } from '../lib/types';
  import { i18n } from '../lib/i18n.svelte';
  import { hotkeys } from '../lib/hotkeys';
  import { getProfileCatalog } from '../lib/profileCatalog.svelte';
  import { scheduleModalFieldFocus } from '../lib/modalFocus';
  import { clampMenuToViewport } from '../lib/contextMenuPosition';
  import { pickPrivateKeyPath } from '../lib/localFiles';
  import {
    parseQuickConnectAddress,
    looksLikeQuickAddress,
    formatQuickAddressLabel,
  } from '../lib/quickConnect';
  import type { SplitDir, SplitSide } from '../lib/tabs.svelte';
  import { matchesProfileQuery, profileEndpointLabel, profileGroupName, sortProfiles, displayGroupName, isUngroupedGroupKey, UNGROUPED_GROUP_KEY } from '../lib/profileMeta';
  import ProfileIcon from './ProfileIcon.svelte';
  import ProfileKindBadge from './ProfileKindBadge.svelte';
  import ProfileTag from './ProfileTag.svelte';

  // Backend-supplied discovery payload.
  interface ShellEntry {
    id: string;
    label: string;
    command: string;
    args: string[];
    icon: string;
  }
  interface SshConfigEntry {
    alias: string;
    host: string;
    port: number;
    user: string | null;
    identity_file: string | null;
    proxy_jump?: string[];
  }

  // Discriminated union of every clickable item the picker can show.
  export type PickerItem =
    | { kind: 'profile'; profile: StoredProfile }
    | { kind: 'shell'; shell: ShellEntry }
    | { kind: 'ssh-config'; entry: SshConfigEntry }
    | { kind: 'address'; address: string; spec?: SshProfileSpec; saveAsProfile?: boolean };

  type PickerBlock =
    | { kind: 'header'; title: string; key: string }
    | { kind: 'row'; key: string; item: PickerItem; navIndex: number }
    | { kind: 'clearRecent'; key: string };

  interface Props {
    rpc: RpcClient;
    onClose: () => void;
    onOpen: (item: PickerItem) => void | Promise<void>;
    onSplit: (profile: StoredProfile, direction: SplitDir, side?: SplitSide) => Promise<boolean>;
    canSplit?: boolean;
    busy?: boolean;
  }
  let { rpc, onClose, onOpen, onSplit, canSplit = false, busy = false }: Props = $props();

  let menuEl = $state<HTMLDialogElement | null>(null);
  let menuProfile = $state<StoredProfile | null>(null);
  let menuX = $state(0);
  let menuY = $state(0);
  let menuReturnFocus: HTMLElement | null = null;

  async function showProfileMenu(profile: StoredProfile, ev: MouseEvent | KeyboardEvent) {
    ev.preventDefault();
    ev.stopPropagation();
    if (busy) return;
    if (profile.kind === 'rdp' || profile.kind === 'vnc') return;
    menuReturnFocus = ev.currentTarget instanceof HTMLElement ? ev.currentTarget : inputEl;
    const rect = menuReturnFocus?.getBoundingClientRect();
    menuX = ev instanceof MouseEvent && ev.button === 2 ? ev.clientX : (rect?.left ?? 8);
    menuY = ev instanceof MouseEvent && ev.button === 2 ? ev.clientY : (rect?.bottom ?? 8);
    menuProfile = profile;
    await tick();
    if (!menuEl) return;
    if (!menuEl.open) menuEl.showModal();
    const position = clampMenuToViewport(menuX, menuY, menuEl);
    menuX = position.x;
    menuY = position.y;
    menuEl.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus();
  }

  function closeMenu() {
    menuEl?.close();
    menuProfile = null;
    menuReturnFocus?.focus();
  }

  async function splitProfile(direction: SplitDir) {
    if (busy || !canSplit || !menuProfile) return;
    const profile = menuProfile;
    closeMenu();
    if (await onSplit(profile, direction)) pushRecent(profile.id);
  }

  function onMenuKey(ev: KeyboardEvent) {
    ev.stopPropagation();
    if (ev.key === 'Escape' || ev.key === 'Tab') {
      ev.preventDefault(); closeMenu(); return;
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(ev.key)) return;
    ev.preventDefault();
    const buttons = Array.from(menuEl?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? []);
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = ev.key === 'Home' ? 0 : ev.key === 'End' ? buttons.length - 1
      : (index + (ev.key === 'ArrowUp' ? -1 : 1) + buttons.length) % buttons.length;
    buttons[next]?.focus();
  }

  function onProfileKey(profile: StoredProfile, ev: KeyboardEvent) {
    if (ev.key === 'ContextMenu' || (ev.shiftKey && ev.key === 'F10')) void showProfileMenu(profile, ev);
  }

  let profiles = $state<StoredProfile[]>([]);
  let shells = $state<ShellEntry[]>([]);
  let sshConfig = $state<SshConfigEntry[]>([]);
  let recentIds = $state<string[]>([]);
  let query = $state('');
  let inputEl: HTMLInputElement | null = $state(null);
  let scrollEl: HTMLDivElement | null = $state(null);
  /** Index into `navItems` (keyboard/mouse selection). */
  let hover = $state(0);

  // ----- load -----
  onMount(() => {
    // Focus before the catalog/discover RPCs: typing must work as soon as the picker opens.
    scheduleModalFieldFocus(() => inputEl?.focus());
    void (async () => {
      try {
        const catalog = getProfileCatalog(rpc);
        await catalog.refresh();
        profiles = catalog.profiles;
      } catch { profiles = getProfileCatalog(rpc).profiles; }
      try {
        const d = await rpc.call<{ shells: ShellEntry[]; sshConfig: SshConfigEntry[] }>(
          'profile.discover',
        );
        shells = d.shells ?? [];
        sshConfig = d.sshConfig ?? [];
      } catch {
        shells = []; sshConfig = [];
      }
      try {
        const r = await rpc.call<{ value: unknown }>('settings.get', { key: 'recentProfiles' });
        if (Array.isArray(r.value)) recentIds = r.value.filter((x) => typeof x === 'string') as string[];
      } catch { recentIds = []; }
    })();
  });

  // ----- derived: filtered groups -----
  const q = $derived(query.trim().toLowerCase());
  const matchProfile = (p: StoredProfile) => matchesProfileQuery(p, query);
  const matchShell = (s: ShellEntry) =>
    !q || s.label.toLowerCase().includes(q) || s.command.toLowerCase().includes(q);
  const matchSshConfig = (s: SshConfigEntry) =>
    !q || s.alias.toLowerCase().includes(q) || s.host.toLowerCase().includes(q);

  const recentProfiles = $derived(
    recentIds
      .map((id) => profiles.find((p) => p.id === id))
      .filter((p): p is StoredProfile => !!p)
      .filter(matchProfile),
  );

  // Group user profiles by their `group` label. Ungrouped go into '' bucket.
  const groupedProfiles = $derived.by(() => {
    const map = new Map<string, StoredProfile[]>();
    for (const p of profiles) {
      if (!matchProfile(p)) continue;
      const g = profileGroupName(p);
      if (!map.has(g)) map.set(g, []);
      map.get(g)!.push(p);
    }
    // Stable order: ungrouped first, then alphabetical by group name.
    return Array.from(map.entries())
      .map(([groupName, ps]) => [groupName, sortProfiles(ps)] as [string, StoredProfile[]])
      .sort(([a], [b]) => {
        if (isUngroupedGroupKey(a)) return -1;
        if (isUngroupedGroupKey(b)) return 1;
        return a.localeCompare(b);
      });
  });

  const visibleShells = $derived(shells.filter(matchShell));
  const visibleSshConfig = $derived(sshConfig.filter(matchSshConfig));
  const quickParsed = $derived(parseQuickConnectAddress(query));

  const { blocks, navItems } = $derived.by((): { blocks: PickerBlock[]; navItems: PickerItem[] } => {
    const blocks: PickerBlock[] = [];
    const navItems: PickerItem[] = [];
    const pushRow = (key: string, item: PickerItem) => {
      const navIndex = navItems.length;
      navItems.push(item);
      blocks.push({ kind: 'row', key, item, navIndex });
    };

    if (recentProfiles.length > 0) {
      blocks.push({ kind: 'header', title: i18n.t('picker.recent'), key: 'hdr:recent' });
      for (const p of recentProfiles) {
        pushRow(`recent:${p.id}`, { kind: 'profile', profile: p });
      }
      blocks.push({ kind: 'clearRecent', key: 'clear-recent' });
    }

    for (const [groupName, ps] of groupedProfiles) {
      blocks.push({
        kind: 'header',
        title: `${displayGroupName(groupName, (key) => i18n.t(key))} · ${ps.length}`,
        key: `hdr:${groupName || UNGROUPED_GROUP_KEY}`,
      });
      for (const p of ps) {
        pushRow(`group:${groupName}:${p.id}`, { kind: 'profile', profile: p });
      }
    }

    if (visibleShells.length > 0) {
      blocks.push({ kind: 'header', title: i18n.t('picker.builtInShells'), key: 'hdr:shells' });
      for (const s of visibleShells) {
        pushRow(`shell:${s.id}`, { kind: 'shell', shell: s });
      }
    }

    if (visibleSshConfig.length > 0) {
      blocks.push({ kind: 'header', title: i18n.t('picker.importedSshConfig'), key: 'hdr:ssh-config' });
      for (const e of visibleSshConfig) {
        pushRow(`ssh-config:${e.alias}`, { kind: 'ssh-config', entry: e });
      }
    }

    if (quickParsed && (navItems.length === 0 || looksLikeQuickAddress(query))) {
      if (blocks.length > 0) {
        blocks.push({ kind: 'header', title: i18n.t('picker.quickConnect'), key: 'hdr:quick' });
      }
      pushRow('quick-address', { kind: 'address', address: query.trim() });
    }

    return { blocks, navItems };
  });

  $effect(() => {
    void q;
    hover = 0;
  });

  $effect(() => {
    const idx = hover;
    void navItems.length;
    void tick().then(() => {
      if (!scrollEl || idx < 0) return;
      const row = scrollEl.querySelector<HTMLElement>(`[data-picker-nav="${idx}"]`);
      row?.scrollIntoView({ block: 'nearest' });
    });
  });

  // ----- inline quick-connect form state -----
  let qcOpen = $state(false);
  let qcHost = $state('');
  let qcPort = $state(22);
  let qcUser = $state('root');
  let qcAuth = $state<'password' | 'key' | 'agent'>('password');
  let qcPassword = $state('');
  let showQcPassword = $state(false);
  let qcKeyPath = $state('');
  let qcKeyPassphrase = $state('');
  let qcSaveProfile = $state(false);
  let qcError = $state('');
  let qcPasswordEl: HTMLInputElement | null = $state(null);
  let qcUserEl: HTMLInputElement | null = $state(null);
  let qcKeyEl: HTMLInputElement | null = $state(null);

  async function openQuickForm(address: string) {
    const parsed = parseQuickConnectAddress(address);
    qcHost = parsed?.host ?? address.trim();
    qcPort = parsed?.port ?? 22;
    qcUser = parsed?.user ?? 'root';
    qcPassword = '';
    qcKeyPassphrase = '';
    qcError = '';
    qcOpen = true;
    await tick();
    if (qcAuth === 'password') {
      if (parsed?.explicitUser) qcPasswordEl?.focus();
      else qcUserEl?.focus();
    } else if (qcAuth === 'key') {
      qcKeyEl?.focus();
    } else {
      qcUserEl?.focus();
    }
  }

  async function exitQuickForm() {
    if (busy) return;
    qcOpen = false;
    qcError = '';
    await tick();
    inputEl?.focus();
  }

  async function pickQcKey() {
    try {
      const p = await pickPrivateKeyPath();
      if (p) qcKeyPath = p;
    } catch (e) {
      qcError = (e as Error).message;
    }
  }

  async function submitQuickConnect(ev?: SubmitEvent) {
    ev?.preventDefault();
    if (busy) return;
    qcError = '';
    const host = qcHost.trim();
    const port = Number(qcPort);
    const user = qcUser.trim() || 'root';
    if (!host || !Number.isInteger(port) || port < 1 || port > 65535) {
      qcError = i18n.t('profileModal.hostRequired');
      return;
    }
    let auth: SshAuth;
    if (qcAuth === 'password') {
      if (!qcPassword) {
        qcError = i18n.t('picker.quickPasswordRequired');
        qcPasswordEl?.focus();
        return;
      }
      auth = { Password: { secret: qcPassword } };
    } else if (qcAuth === 'key') {
      const key_path = qcKeyPath.trim();
      if (!key_path) {
        qcError = i18n.t('picker.quickKeyRequired');
        qcKeyEl?.focus();
        return;
      }
      auth = {
        PublicKey: {
          key_path,
          ...(qcKeyPassphrase ? { passphrase: qcKeyPassphrase } : {}),
        },
      };
    } else {
      auth = 'Agent';
    }
    const spec: SshProfileSpec = { host, port, user, auth, jump_via: [] };
    const label = formatQuickAddressLabel({
      host,
      port,
      user,
      explicitUser: Boolean(qcUser.trim()),
      explicitPort: port !== 22,
    });
    try {
      await onOpen({ kind: 'address', address: label, spec, saveAsProfile: qcSaveProfile });
    } catch (e) {
      qcError = (e as Error).message;
    }
  }

  // ----- actions -----
  async function chooseRecord(item: PickerItem) {
    if (busy) return;
    if (item.kind === 'address' && !item.spec) {
      await openQuickForm(item.address);
      return;
    }
    if (item.kind === 'profile') {
      pushRecent(item.profile.id);
    }
    await onOpen(item);
  }
  function pushRecent(id: string) {
    const next = [id, ...recentIds.filter((x) => x !== id)].slice(0, 8);
    recentIds = next;
    void rpc.call('settings.set', { key: 'recentProfiles', value: next })
      .catch(() => {}); // best-effort
  }
  function clearRecent() {
    if (busy) return;
    recentIds = [];
    void rpc.call('settings.set', { key: 'recentProfiles', value: [] }).catch(() => {});
  }
  function submitAddress() {
    if (busy) return;
    const addr = query.trim();
    if (!addr) return;
    void openQuickForm(addr);
  }
  function wrapHover(next: number): number {
    const count = navItems.length;
    return count ? ((next % count) + count) % count : 0;
  }
  function onKey(ev: KeyboardEvent) {
    if (ev.defaultPrevented || ev.isComposing || ev.getModifierState?.('AltGraph')) return;
    if (busy) { ev.preventDefault(); return; }
    const selected = navItems[hover];
    if (canSplit && selected?.kind === 'profile' && selected.profile.kind !== 'rdp' && selected.profile.kind !== 'vnc') {
      const split = ([
        ['split-right', 'row', 'after'], ['split-left', 'row', 'before'],
        ['split-down', 'col', 'after'], ['split-up', 'col', 'before'],
      ] as const).find(([action]) => hotkeys.matchesAction(ev, action));
      if (split) {
        const [, direction, side] = split;
        ev.preventDefault();
        ev.stopPropagation();
        if (!ev.repeat) {
          const profile = selected.profile;
          void onSplit(profile, direction, side).then(opened => { if (opened) pushRecent(profile.id); });
        }
        return;
      }
    }
    if (ev.key === 'ContextMenu' || (ev.shiftKey && ev.key === 'F10')) {
      const item = navItems[hover];
      if (item?.kind === 'profile') void showProfileMenu(item.profile, ev);
      return;
    }
    if (ev.key === 'Escape') { ev.preventDefault(); ev.stopPropagation(); onClose(); return; }
    if (ev.key === 'ArrowDown') {
      ev.preventDefault();
      hover = wrapHover(hover + 1);
      return;
    }
    if (ev.key === 'ArrowUp') {
      ev.preventDefault();
      hover = wrapHover(hover - 1);
      return;
    }
    if (ev.key === 'Home') {
      ev.preventDefault();
      hover = 0;
      return;
    }
    if (ev.key === 'End') {
      ev.preventDefault();
      hover = wrapHover(navItems.length - 1);
      return;
    }
    if (ev.key === 'Enter') {
      ev.preventDefault();
      if (navItems.length > 0) {
        const item = navItems[hover];
        if (item) void chooseRecord(item);
      } else if (query.trim()) {
        submitAddress();
      }
      return;
    }
  }
</script>

<div
  data-aerotab-modal=""
  role="dialog"
  aria-modal="true"
  aria-label={i18n.t('picker.aria')}
  class="fixed inset-0 z-50 bg-black/50 grid place-items-start pt-12"
  onclick={(e) => { if (e.target === e.currentTarget && !busy) onClose(); }}
  onkeydown={(e) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      if (qcOpen) void exitQuickForm();
      else if (!busy) onClose();
    }
  }}
  tabindex="-1"
>
  <div class="picker-shell">
    {#if !qcOpen}
      <input
        bind:this={inputEl}
        bind:value={query}
        onkeydown={onKey}
        type="text"
        role="combobox"
        aria-expanded="true"
        aria-controls="picker-listbox"
        aria-activedescendant={navItems.length > 0 ? `picker-option-${hover}` : undefined}
        aria-autocomplete="list"
        placeholder={i18n.t('picker.placeholder')}
        class="picker-search"
      />

      <div id="picker-listbox" bind:this={scrollEl} class="picker-scroll" role="listbox">
        {#each blocks as block (block.key)}
          {#if block.kind === 'header'}
            <div class="picker-cat">{block.title}</div>
          {:else if block.kind === 'clearRecent'}
            <button type="button" class="picker-row text-[var(--color-fg-muted)]" onclick={clearRecent}>
              <Eraser size={13} />
              <span class="picker-label">{i18n.t('picker.clearRecent')}</span>
            </button>
          {:else if block.item.kind === 'profile'}
            {@const p = block.item.profile}
            <button
              id="picker-option-{block.navIndex}"
              type="button"
              role="option"
              aria-selected={hover === block.navIndex}
              data-picker-nav={block.navIndex}
              class="picker-row"
              class:active={hover === block.navIndex}
              onclick={() => chooseRecord(block.item)}
              oncontextmenu={(ev) => showProfileMenu(p, ev)}
              onkeydown={(ev) => onProfileKey(p, ev)}
              onmouseenter={() => { hover = block.navIndex; }}
            >
              <ProfileIcon icon={p.icon} name={p.name} kind={p.kind} size={13} />
              <span class="picker-label">{p.name}</span>
              <ProfileKindBadge kind={p.kind} compact />
              {#if p.favorite}<span class="picker-pill">{i18n.t('picker.favorite')}</span>{/if}
              {#each (p.tags ?? []).slice(0, 2) as tag (tag)}
                <ProfileTag {tag} compact />
              {/each}
              <span class="picker-sub">{profileEndpointLabel(p)}</span>
              {#if hover === block.navIndex}
                <span class="picker-kbd">ENTER <ArrowRight size={10} /></span>
              {/if}
            </button>
          {:else if block.item.kind === 'shell'}
            {@const s = block.item.shell}
            <button
              id="picker-option-{block.navIndex}"
              type="button"
              role="option"
              aria-selected={hover === block.navIndex}
              data-picker-nav={block.navIndex}
              class="picker-row"
              class:active={hover === block.navIndex}
              onclick={() => chooseRecord(block.item)}
              onmouseenter={() => { hover = block.navIndex; }}
            >
              <TerminalIcon size={13} />
              <span class="picker-label">{s.label}</span>
              <span class="picker-sub">{s.command}</span>
              {#if hover === block.navIndex}
                <span class="picker-kbd">ENTER <ArrowRight size={10} /></span>
              {/if}
            </button>
          {:else if block.item.kind === 'ssh-config'}
            {@const e = block.item.entry}
            <button
              id="picker-option-{block.navIndex}"
              type="button"
              role="option"
              aria-selected={hover === block.navIndex}
              data-picker-nav={block.navIndex}
              class="picker-row"
              class:active={hover === block.navIndex}
              onclick={() => chooseRecord(block.item)}
              onmouseenter={() => { hover = block.navIndex; }}
            >
              <Monitor size={13} />
              <span class="picker-label">{e.alias} (.ssh/config)</span>
              <span class="picker-sub">{e.host}</span>
              {#if hover === block.navIndex}
                <span class="picker-kbd">ENTER <ArrowRight size={10} /></span>
              {/if}
            </button>
          {:else if block.item.kind === 'address'}
            {@const addrLabel = quickParsed ? formatQuickAddressLabel(quickParsed) : block.item.address}
            <button
              id="picker-option-{block.navIndex}"
              type="button"
              role="option"
              aria-selected={hover === block.navIndex}
              data-picker-nav={block.navIndex}
              class="picker-row"
              class:active={hover === block.navIndex}
              onclick={() => chooseRecord(block.item)}
              onmouseenter={() => { hover = block.navIndex; }}
            >
              <Zap size={13} />
              <span class="picker-label">{i18n.t('picker.connectTo', { address: addrLabel })}</span>
              <span class="picker-sub">{i18n.t('picker.quickConnectSub')}</span>
              {#if hover === block.navIndex}
                <span class="picker-kbd">ENTER <ArrowRight size={10} /></span>
              {/if}
            </button>
          {/if}
        {/each}
      </div>
    {:else}
      <form class="qc-form" onsubmit={(e) => void submitQuickConnect(e)}>
        <div class="qc-header">
          <button type="button" class="qc-back" disabled={busy} onclick={() => void exitQuickForm()}>
            <ArrowLeft size={14} aria-hidden="true" />
            <span>{i18n.t('picker.quickBack')}</span>
          </button>
          <span class="qc-title">{i18n.t('picker.quickConnect')}</span>
        </div>

        <div class="qc-endpoint">
          <div class="qc-field">
            <label for="qc-user">{i18n.t('profileModal.user')}</label>
            <input
              id="qc-user"
              bind:this={qcUserEl}
              bind:value={qcUser}
              type="text"
              required
              autocorrect="off"
              autocapitalize="none"
              spellcheck="false"
            />
          </div>
          <div class="qc-field qc-host">
            <label for="qc-host">{i18n.t('profileModal.host')}</label>
            <input
              id="qc-host"
              bind:value={qcHost}
              type="text"
              required
              autocorrect="off"
              autocapitalize="none"
              spellcheck="false"
            />
          </div>
          <div class="qc-field qc-port">
            <label for="qc-port">{i18n.t('profileModal.port')}</label>
            <input id="qc-port" bind:value={qcPort} type="number" min="1" max="65535" required />
          </div>
        </div>

        <fieldset class="qc-auth-fieldset">
          <legend>{i18n.t('picker.quickAuthLabel')}</legend>
          <div class="qc-auth-radios">
            <label class="qc-radio" class:selected={qcAuth === 'password'}>
              <input type="radio" name="qc-auth" value="password" bind:group={qcAuth} />
              <span>{i18n.t('picker.quickAuthPassword')}</span>
            </label>
            <label class="qc-radio" class:selected={qcAuth === 'key'}>
              <input type="radio" name="qc-auth" value="key" bind:group={qcAuth} />
              <span>{i18n.t('picker.quickAuthKey')}</span>
            </label>
            <label class="qc-radio" class:selected={qcAuth === 'agent'}>
              <input type="radio" name="qc-auth" value="agent" bind:group={qcAuth} />
              <span>{i18n.t('picker.quickAuthAgent')}</span>
            </label>
          </div>
        </fieldset>

        {#if qcAuth === 'password'}
          <div class="qc-field">
            <label for="qc-password">{i18n.t('profileModal.password')}</label>
            <div class="qc-inline">
              <input
                id="qc-password"
                bind:this={qcPasswordEl}
                type={showQcPassword ? 'text' : 'password'}
                bind:value={qcPassword}
                autocomplete="current-password"
                required
              />
              <button
                type="button"
                class="qc-icon-btn"
                aria-pressed={showQcPassword}
                aria-label={showQcPassword ? i18n.t('sync.hidePassword') : i18n.t('sync.showPassword')}
                onclick={() => { showQcPassword = !showQcPassword; }}
              >
                {#if showQcPassword}
                  <EyeOff size={14} aria-hidden="true" />
                {:else}
                  <Eye size={14} aria-hidden="true" />
                {/if}
              </button>
            </div>
          </div>
        {:else if qcAuth === 'key'}
          <div class="qc-field">
            <label for="qc-key-path">{i18n.t('profileModal.keyPath')}</label>
            <div class="qc-inline">
              <input
                id="qc-key-path"
                bind:this={qcKeyEl}
                type="text"
                bind:value={qcKeyPath}
                autocorrect="off"
                autocapitalize="none"
                spellcheck="false"
                placeholder="~/.ssh/id_ed25519"
                required
              />
              <button type="button" class="qc-sec-btn" onclick={() => void pickQcKey()}>
                <FolderOpen size={13} aria-hidden="true" />
                <span>{i18n.t('sync.gitSshKeyBrowse')}</span>
              </button>
            </div>
          </div>
          <div class="qc-field">
            <label for="qc-key-pass">{i18n.t('profileModal.passphrase')}</label>
            <input id="qc-key-pass" type="password" bind:value={qcKeyPassphrase} autocomplete="off" />
          </div>
        {:else}
          <p class="qc-hint">{i18n.t('picker.quickAgentHint')}</p>
        {/if}

        {#if qcError}
          <div class="qc-error" role="alert">{qcError}</div>
        {/if}

        <div class="qc-footer">
          <label class="qc-save">
            <input type="checkbox" bind:checked={qcSaveProfile} />
            <span>{i18n.t('picker.quickSaveProfile')}</span>
          </label>
          <div class="qc-actions">
            <button type="button" class="qc-sec-btn" disabled={busy} onclick={() => void exitQuickForm()}>
              {i18n.t('picker.quickBack')}
            </button>
            <button type="submit" class="qc-primary-btn" disabled={busy}>
              {busy ? i18n.t('picker.connecting') : i18n.t('picker.quickSubmit')}
            </button>
          </div>
        </div>
      </form>
    {/if}
    {#if busy && !qcOpen}<div class="picker-progress" role="status">{i18n.t('picker.connecting')}</div>{/if}
  </div>
</div>

<dialog
  bind:this={menuEl}
  class="picker-menu"
  style:left="{menuX}px"
  style:top="{menuY}px"
  aria-label={i18n.t('picker.splitMenu')}
  oncancel={(ev) => { ev.preventDefault(); closeMenu(); }}
  onclick={(ev) => { if (ev.target === menuEl) closeMenu(); }}
  onkeydown={onMenuKey}
>
  <div role="menu" aria-label={i18n.t('picker.splitMenu')}>
    <button type="button" role="menuitem" disabled={!canSplit || busy} onclick={() => splitProfile('row')}>{i18n.t('picker.splitRight')}</button>
    <button type="button" role="menuitem" disabled={!canSplit || busy} onclick={() => splitProfile('col')}>{i18n.t('picker.splitDown')}</button>
  </div>
</dialog>

<style>
  .picker-menu {
    position: fixed;
    margin: 0;
    padding: 4px;
    max-width: calc(100vw - 16px);
    max-height: calc(100vh - 16px);
    background: var(--color-panel);
    color: var(--color-fg);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-panel);
    font-family: var(--font-sans, system-ui, sans-serif);
  }
  .picker-menu::backdrop { background: transparent; }
  .picker-menu button {
    display: block;
    width: 100%;
    padding: 8px 12px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    text-align: left;
    cursor: pointer;
  }
  .picker-menu button:disabled { opacity: 0.45; cursor: default; }
  .picker-menu button:not(:disabled):hover, .picker-menu button:focus-visible {
    background: var(--color-panel-2);
    outline: 1px solid var(--color-accent);
  }
  .picker-progress { padding: 8px 14px; color: var(--color-fg-muted); }
  .picker-shell {
    width: min(720px, calc(100vw - 24px));
    font-family: var(--font-sans, system-ui, sans-serif);
    margin: 0 auto;
    background: var(--color-panel);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-panel);
    overflow: hidden;
    display: flex;
    flex-direction: column;
    max-height: 70vh;
  }
  .picker-search {
    width: 100%;
    border: none;
    outline: 2px solid var(--color-accent);
    outline-offset: -2px;
    background: transparent;
    color: var(--color-fg);
    padding: 12px 14px;
    font-size: var(--text-ui, 16px);
    font-family: inherit;
  }
  .picker-scroll {
    overflow-y: auto;
    padding: 6px 0 8px;
  }
  .picker-cat {
    padding: 8px 14px 4px;
    font-size: var(--text-meta, 12px);
    text-transform: uppercase;
    letter-spacing: 0.12em;
    color: var(--color-fg-muted);
  }
  .picker-row {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 6px 14px;
    background: transparent;
    border: none;
    color: var(--color-fg);
    cursor: pointer;
    font-size: var(--text-compact, 14px);
    line-height: 1.5;
    flex-wrap: wrap;
    overflow-wrap: anywhere;
    text-align: left;
    font-family: inherit;
  }
  .picker-row:hover { background: var(--color-panel-2); }
  .picker-row.active {
    background: color-mix(in srgb, var(--color-accent) 22%, var(--color-panel-2));
    color: var(--color-fg);
    border-radius: var(--radius-md);
    margin: 1px 6px;
    width: calc(100% - 12px);
    padding-left: 8px;
    outline: 1px solid color-mix(in srgb, var(--color-accent) 55%, transparent);
    outline-offset: -1px;
  }
  .picker-row.active .picker-sub { color: var(--color-fg-muted); }
  .picker-label { font-weight: 500; min-width: 0; overflow-wrap: anywhere; }
  .picker-row > :global(svg) { flex-shrink: 0; }
  .picker-pill {
    font-size: var(--text-meta, 12px);
    color: var(--color-fg-muted);
    border: 1px solid var(--color-border-soft);
    border-radius: 999px;
    padding: 0 5px;
    line-height: 1.5;
    max-width: 120px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .picker-sub {
    color: var(--color-fg-muted);
    font-size: var(--text-meta, 12px);
    min-width: 0;
    overflow-wrap: anywhere;
    margin-left: 4px;
  }
  .picker-kbd {
    margin-left: auto;
    font-size: var(--text-meta, 12px);
    font-family: var(--font-mono);
    background: var(--color-bg);
    color: var(--color-fg-muted);
    border: 1px solid var(--color-border);
    padding: 1px 6px;
    border-radius: var(--radius-sm);
    display: inline-flex;
    align-items: center;
    gap: 3px;
  }
  .qc-form {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 14px 16px;
    color: var(--color-fg);
    font-size: var(--text-compact, 13px);
  }
  .qc-header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--color-border-soft);
  }
  .qc-back {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 8px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--color-border-soft);
    background: var(--color-panel-2);
    color: var(--color-fg);
    cursor: pointer;
    font-size: 12px;
  }
  .qc-title {
    font-weight: 600;
    font-size: 13.5px;
  }
  .qc-endpoint {
    display: grid;
    grid-template-columns: minmax(90px, 1fr) minmax(180px, 2fr) 92px;
    gap: 8px;
  }
  .qc-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .qc-field label,
  .qc-auth-fieldset legend {
    font-size: 11.5px;
    color: var(--color-fg-muted);
    font-weight: 500;
  }
  .qc-field input {
    min-height: 32px;
    padding: 6px 9px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--color-border-soft);
    background: var(--color-bg);
    color: var(--color-fg);
    font: inherit;
    min-width: 0;
  }
  .qc-field input:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: 1px;
  }
  .qc-field input:user-invalid {
    border-color: var(--color-danger);
  }
  .qc-auth-fieldset {
    border: 0;
    padding: 0;
    margin: 0;
  }
  .qc-auth-fieldset legend {
    margin-bottom: 6px;
  }
  .qc-auth-radios {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 6px;
  }
  .qc-radio {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    min-height: 32px;
    padding: 4px 8px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-panel-2);
    color: var(--color-fg-muted);
    cursor: pointer;
    font-size: 12px;
  }
  .qc-radio input {
    accent-color: var(--color-accent);
  }
  .qc-radio.selected {
    color: var(--color-accent-text);
    background: var(--color-surface-selected);
    border-color: color-mix(in oklab, var(--color-accent) 55%, var(--color-border-soft));
    font-weight: 600;
  }
  .qc-inline {
    display: flex;
    gap: 6px;
  }
  .qc-inline input {
    flex: 1 1 auto;
  }
  .qc-icon-btn,
  .qc-sec-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    min-height: 32px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--color-border-soft);
    background: var(--color-panel-2);
    color: var(--color-fg);
    cursor: pointer;
    font: inherit;
    font-size: 12px;
  }
  .qc-primary-btn {
    min-height: 32px;
    padding: 0 14px;
    border-radius: var(--radius-sm);
    border: 1px solid transparent;
    background: var(--color-accent);
    color: var(--color-accent-fg);
    font: inherit;
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
  }
  .qc-primary-btn:disabled,
  .qc-sec-btn:disabled,
  .qc-back:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .qc-hint {
    margin: 0;
    font-size: 12px;
    color: var(--color-fg-muted);
  }
  .qc-error {
    padding: 7px 10px;
    border-radius: var(--radius-sm);
    background: var(--color-danger-soft);
    border: 1px solid color-mix(in oklab, var(--color-danger) 50%, var(--color-border-soft));
    color: var(--color-danger);
    font-size: 12px;
    overflow-wrap: anywhere;
  }
  .qc-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    padding-top: 4px;
  }
  .qc-save {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--color-fg-muted);
    cursor: pointer;
  }
  .qc-actions {
    display: flex;
    gap: 8px;
    margin-left: auto;
  }
</style>
