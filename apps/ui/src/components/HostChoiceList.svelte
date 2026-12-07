<script lang="ts" module>
  import type { StoredProfile } from '../lib/types';
  import { matchesProfileQuery, profileEndpointLabel, sortProfiles } from '../lib/profileMeta';

  export interface HostChoice {
    id: string;
    label: string;
    detail?: string;
    group?: string;
    section?: string;
    profile?: StoredProfile;
    disabled?: boolean;
  }
  export function profileChoice(profile: StoredProfile): HostChoice {
    return { id: profile.id, label: profile.name, group: profile.group ?? undefined, profile, detail: profileEndpointLabel(profile) };
  }
  export function profileChoices(profiles: StoredProfile[], sshOnly = false): HostChoice[] {
    return sortProfiles(sshOnly ? profiles.filter(profile => profile.kind === 'ssh') : profiles).map(profileChoice);
  }
</script>
<script lang="ts">
  import { tick } from 'svelte';
  import { ChevronDown } from '@lucide/svelte';
  import { i18n } from '../lib/i18n.svelte';
  let {
    choices,
    selected = [],
    onChange,
    onPick,
    disabled = false,
    limit = Infinity,
    groupSelection = false,
    collapsibleGroups = false,
    selectedFirst = false,
    selectedLabel,
    roomy = false,
  }: {
    choices: readonly HostChoice[];
    selected?: readonly string[];
    onChange?: (ids: string[]) => void;
    onPick?: (id: string) => void;
    disabled?: boolean;
    limit?: number;
    groupSelection?: boolean;
    collapsibleGroups?: boolean;
    selectedFirst?: boolean;
    selectedLabel?: string;
    roomy?: boolean;
  } = $props();
  let query = $state('');
  let activeId = $state<string | null>(null);
  let searchEl: HTMLInputElement | null = $state(null);
  let listEl: HTMLDivElement | null = $state(null);
  let collapsedGroups = $state<Record<string, boolean>>({});
  let pinnedCollapsed = $state(false);

  const normalizedTerms = $derived(query.toLowerCase().trim().split(/\s+/).filter(Boolean));
  const isSearching = $derived(normalizedTerms.length > 0);

  function matchesTerms(choice: HostChoice): boolean {
    if (!normalizedTerms.length) return true;
    const text = `${choice.label} ${choice.detail ?? ''} ${choice.group ?? ''}`.toLowerCase();
    return normalizedTerms.every(term => text.includes(term) || (choice.profile && matchesProfileQuery(choice.profile, term)));
  }

  const pinnedRows = $derived.by(() => {
    if (!selectedFirst || onPick || !selected.length) return [];
    const byId = new Map(choices.map(c => [c.id, c]));
    const rows: HostChoice[] = [];
    const seen = new Set<string>();
    for (const id of selected) {
      if (seen.has(id)) continue;
      seen.add(id);
      const choice = byId.get(id) ?? { id, label: id };
      if (matchesTerms(choice)) rows.push(choice);
    }
    return rows;
  });

  const groups = $derived.by(() => {
    const grouped = new Map<string, { label: string; rows: HostChoice[] }>();
    for (const choice of choices) {
      if (!matchesTerms(choice)) continue;
      const label = choice.group ?? '';
      const key = JSON.stringify([choice.section ?? '', label]);
      if (!grouped.has(key)) grouped.set(key, { label, rows: [] });
      grouped.get(key)?.rows.push(choice);
    }
    return grouped;
  });

  const groupKeys = $derived([...groups.keys()]);
  const allGroupsCollapsed = $derived(
    collapsibleGroups && groupKeys.length > 0 && groupKeys.every(key => !!collapsedGroups[key]),
  );

  function isGroupOpen(key: string): boolean {
    if (!collapsibleGroups || isSearching) return true;
    return !collapsedGroups[key];
  }

  function toggleGroupCollapse(key: string) {
    collapsedGroups = { ...collapsedGroups, [key]: !collapsedGroups[key] };
  }

  function toggleAllGroups() {
    const collapse = !allGroupsCollapsed;
    const next: Record<string, boolean> = {};
    for (const key of groupKeys) next[key] = collapse;
    collapsedGroups = next;
  }

  const visibleGroupRows = $derived.by(() => {
    const rows: HostChoice[] = [];
    if (!pinnedCollapsed && pinnedRows.length) rows.push(...pinnedRows);
    for (const [key, group] of groups) {
      if (isGroupOpen(key)) rows.push(...group.rows);
    }
    return rows;
  });

  const focusableIds = $derived([...new Set(visibleGroupRows.filter(row => !row.disabled).map(row => row.id))]);

  $effect(() => {
    // Keep highlight valid when filtering; do not yank focus back to search.
    void query;
    if (activeId && !focusableIds.includes(activeId)) activeId = focusableIds[0] ?? null;
  });

  function rowSelector(id: string): string {
    return `.row[data-host-id=${JSON.stringify(id)}]`;
  }

  async function focusRow(id: string) {
    activeId = id;
    await tick();
    const el = listEl?.querySelector<HTMLElement>(rowSelector(id));
    el?.focus();
    el?.scrollIntoView({ block: 'nearest' });
  }

  async function moveActive(delta: number, fromSearch = false) {
    if (disabled || !focusableIds.length) return;
    const current = activeId && focusableIds.includes(activeId) ? focusableIds.indexOf(activeId) : -1;
    let next: number;
    if (fromSearch && delta > 0) next = current < 0 ? 0 : Math.min(focusableIds.length - 1, current + 1);
    else if (current < 0) next = delta > 0 ? 0 : focusableIds.length - 1;
    else next = Math.max(0, Math.min(focusableIds.length - 1, current + delta));
    const id = focusableIds[next];
    if (id) await focusRow(id);
  }

  function activateRow(id: string) {
    const row = visibleGroupRows.find(item => item.id === id);
    if (!row || row.disabled || disabled) return;
    if (onPick) onPick(id);
    else toggle([id]);
  }

  function handleSearchKey(event: KeyboardEvent) {
    if (event.isComposing) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      void moveActive(1, true);
      return;
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault();
      void moveActive(-1, true);
      return;
    }
    if (event.key === 'Enter') {
      event.preventDefault();
      const id = activeId && focusableIds.includes(activeId) ? activeId : focusableIds[0];
      if (id) activateRow(id);
    }
  }

  function handleListKey(event: KeyboardEvent) {
    if (event.isComposing || disabled) return;
    const target = event.target instanceof HTMLElement ? event.target.closest<HTMLElement>('.row[data-host-id]') : null;
    if (!target) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      event.stopPropagation();
      void moveActive(1);
      return;
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault();
      event.stopPropagation();
      const current = activeId && focusableIds.includes(activeId) ? focusableIds.indexOf(activeId) : -1;
      if (current <= 0) {
        activeId = null;
        searchEl?.focus();
        return;
      }
      void moveActive(-1);
      return;
    }
    if (event.key === 'Home') {
      event.preventDefault();
      const id = focusableIds[0];
      if (id) void focusRow(id);
      return;
    }
    if (event.key === 'End') {
      event.preventDefault();
      const id = focusableIds[focusableIds.length - 1];
      if (id) void focusRow(id);
      return;
    }
    if (event.key === 'Enter' || event.key === ' ') {
      const id = target.dataset.hostId;
      if (!id) return;
      event.preventDefault();
      activateRow(id);
    }
  }

  function toggle(ids: string[]) {
    if (disabled || !ids.length) return;
    if (ids.every(id => selected.includes(id))) onChange?.(selected.filter(id => !ids.includes(id)));
    else onChange?.([...new Set([...selected, ...ids])].slice(0, limit));
  }
</script>
<div class="choices" class:roomy>
  <input bind:this={searchEl} type="search" aria-label={i18n.t('hostPicker.search')} placeholder={i18n.t('hostPicker.search')} bind:value={query} disabled={disabled} onkeydown={handleSearchKey} />
  {#if (collapsibleGroups && groupKeys.length > 1 && !isSearching) || (!onPick && selected.length > 0)}
    <div class="list-actions">
      {#if collapsibleGroups && groupKeys.length > 1 && !isSearching}
        <button type="button" class="mini-btn" onclick={toggleAllGroups}>
          {i18n.t(allGroupsCollapsed ? 'hostPicker.expandAll' : 'hostPicker.collapseAll')}
        </button>
      {/if}
      {#if !onPick && selected.length > 0}
        <button type="button" class="mini-btn clear-btn" {disabled} onclick={() => onChange?.([])}>
          {i18n.t('hostPicker.clearSelected')} ({selected.length})
        </button>
      {/if}
    </div>
  {/if}
  <div class="host-list" bind:this={listEl} role="listbox" tabindex="-1" aria-label={i18n.t('hostPicker.search')} onkeydown={handleListKey}>
    {#if selectedFirst && !onPick && pinnedRows.length > 0}
      <div class="group pinned">
        <button type="button" class="group-toggle" aria-expanded={!pinnedCollapsed} onclick={() => { pinnedCollapsed = !pinnedCollapsed; }}>
          <ChevronDown size={13} class={`chev ${pinnedCollapsed ? 'collapsed' : ''}`} aria-hidden="true" />
          <strong>{selectedLabel ?? i18n.t('hostPicker.selectedHosts')}</strong>
          <span class="count">{pinnedRows.length}</span>
        </button>
      </div>
      {#if !pinnedCollapsed || isSearching}
        {#each pinnedRows as row (`pinned:${row.id}`)}
          <div
            class="row pinned-row"
            class:active={activeId === row.id}
            data-host-id={row.id}
            tabindex={disabled || row.disabled ? -1 : activeId === row.id ? 0 : -1}
            role="option"
            aria-selected={selected.includes(row.id)}
            aria-disabled={disabled || row.disabled || undefined}
            onfocus={() => { activeId = row.id; }}
            onclick={() => { if (!disabled && !row.disabled) { activeId = row.id; toggle([row.id]); } }}
            onkeydown={(e) => {
              if (!e.isComposing && (e.key === 'Enter' || e.key === ' ')) {
                e.preventDefault();
                e.stopPropagation();
                if (!disabled && !row.disabled) activateRow(row.id);
              }
            }}
          >
            <input type="checkbox" tabindex="-1" checked={selected.includes(row.id)} disabled={disabled || row.disabled} onclick={(e) => e.stopPropagation()} onchange={() => toggle([row.id])} />
            <span>{row.label}{#if row.detail || row.group}<small>{[row.group, row.detail].filter(Boolean).join(' · ')}</small>{/if}</span>
          </div>
        {/each}
      {/if}
    {/if}

    {#each groups as [key, group] (key)}
      {@const enabled = group.rows.filter(row => !row.disabled).map(row => row.id)}
      {@const allSelected = enabled.length > 0 && enabled.every(id => selected.includes(id))}
      {@const selectedInGroup = enabled.filter(id => selected.includes(id)).length}
      {@const open = isGroupOpen(key)}
      {#if group.label || groupSelection || collapsibleGroups}
        <div class="group">
          {#if collapsibleGroups}
            <button type="button" class="group-toggle" aria-expanded={open} onclick={() => toggleGroupCollapse(key)}>
              <ChevronDown size={13} class={`chev ${open ? '' : 'collapsed'}`} aria-hidden="true" />
              <strong>{group.label || i18n.t('sidebar.ungrouped')}</strong>
              <span class="count">{selectedInGroup > 0 ? `${selectedInGroup}/${group.rows.length}` : group.rows.length}</span>
            </button>
          {:else}
            <strong>{group.label || i18n.t('sidebar.ungrouped')}</strong>
          {/if}
          {#if groupSelection}
            <button type="button" class="mini-btn" disabled={disabled || !enabled.length || (!allSelected && selected.length >= limit)} onclick={() => toggle(enabled)}>
              {i18n.t(allSelected ? 'hostPicker.clearGroup' : 'hostPicker.selectGroup')}
            </button>
          {/if}
        </div>
      {/if}
      {#if open}
        {#each group.rows as row (row.id)}
          {#snippet content()}
            <span>{row.label}{#if row.detail}<small>{row.detail}</small>{/if}</span>
          {/snippet}
          {#if onPick}
            <button
              class="row pick"
              class:active={activeId === row.id}
              type="button"
              role="option"
              data-host-id={row.id}
              aria-selected={selected.includes(row.id)}
              disabled={disabled || row.disabled}
              tabindex={activeId === row.id ? 0 : -1}
              onclick={() => { activeId = row.id; onPick?.(row.id); }}
            >{@render content()}</button>
          {:else}
            <div
              class="row"
              class:active={activeId === row.id}
              data-host-id={row.id}
              tabindex={disabled || row.disabled ? -1 : activeId === row.id ? 0 : -1}
              role="option"
              aria-selected={selected.includes(row.id)}
              aria-disabled={disabled || row.disabled || undefined}
              onfocus={() => { activeId = row.id; }}
              onclick={() => { if (!disabled && !row.disabled) { activeId = row.id; toggle([row.id]); } }}
              onkeydown={(e) => {
                if (!e.isComposing && (e.key === 'Enter' || e.key === ' ')) {
                  e.preventDefault();
                  e.stopPropagation();
                  if (!disabled && !row.disabled) activateRow(row.id);
                }
              }}
            >
              <input type="checkbox" tabindex="-1" checked={selected.includes(row.id)} disabled={disabled || row.disabled || (!selected.includes(row.id) && selected.length >= limit)} onclick={(e) => e.stopPropagation()} onchange={() => toggle([row.id])} />
              {@render content()}
            </div>
          {/if}
        {/each}
      {/if}
    {:else}
      {#if !pinnedRows.length}<p>{i18n.t('common.noMatches')}</p>{/if}
    {/each}
  </div>
</div>
<style>
  .choices{display:grid;gap:6px;min-width:0}
  .list-actions{display:flex;align-items:center;justify-content:space-between;gap:6px;flex-wrap:wrap}
  .clear-btn{margin-left:auto}
  .host-list{max-height:260px;overflow:auto;overscroll-behavior:contain}
  .roomy{height:100%;grid-template-rows:auto minmax(0,1fr)}
  .roomy .host-list{max-height:none}
  .group,.row{display:flex;align-items:center;gap:8px;padding:5px}
  .group{justify-content:space-between;gap:6px;padding:4px 5px}
  .group.pinned{border-bottom:1px solid var(--color-border-soft)}
  .group-toggle{display:flex;align-items:center;gap:6px;flex:1;min-width:0;padding:2px 4px;border:0;background:transparent;color:inherit;text-align:start;cursor:pointer;border-radius:4px}
  .group-toggle:hover{background:var(--color-surface-hover)}
  .group-toggle strong{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:12px}
  .group-toggle :global(.chev){flex-shrink:0;color:var(--color-fg-muted);transition:transform .15s ease}
  .group-toggle :global(.chev.collapsed){transform:rotate(-90deg)}
  @media (prefers-reduced-motion: reduce){.group-toggle :global(.chev){transition:none}}
  .count{font-size:11px;color:var(--color-fg-muted);flex-shrink:0}
  .mini-btn{padding:2px 7px;font-size:11px;border-radius:4px;flex-shrink:0}
  .row{border-radius:4px;cursor:pointer}
  .row:hover,.pinned-row{background:color-mix(in oklab,var(--color-surface-hover) 50%,transparent)}
  .pinned-row{border-left:2px solid var(--color-accent)}
  .row span{min-width:0;overflow-wrap:anywhere}
  small{display:block;color:var(--color-fg-muted)}
  input[type=search],button{min-width:0;color:inherit;background:var(--color-panel);border:1px solid var(--color-border-soft);padding:5px;border-radius:4px}
  .pick{width:100%;text-align:start;border-color:transparent}
  .pick:hover,.pick[aria-selected=true],.row.active{background:var(--color-panel-2)}
  .pick[aria-selected=true]{color:var(--color-accent)}
  button:disabled{opacity:.5;cursor:default}
  p{margin:4px 0;color:var(--color-fg-muted)}
  .row:focus-visible,.group-toggle:focus-visible{outline:2px solid var(--color-accent);outline-offset:-2px}
</style>
