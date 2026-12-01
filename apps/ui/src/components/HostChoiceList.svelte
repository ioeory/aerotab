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
  import { i18n } from '../lib/i18n.svelte';
  let { choices, selected = [], onChange, onPick, disabled = false, limit = Infinity, groupSelection = false, roomy = false }: {
    choices: readonly HostChoice[]; selected?: readonly string[]; onChange?: (ids: string[]) => void;
    onPick?: (id: string) => void; disabled?: boolean; limit?: number; groupSelection?: boolean; roomy?: boolean;
  } = $props();
  let query = $state('');
  let activeId = $state<string | null>(null);
  let searchEl: HTMLInputElement | null = $state(null);
  let listEl: HTMLDivElement | null = $state(null);
  const groups = $derived.by(() => {
    const grouped = new Map<string, { label: string; rows: HostChoice[] }>();
    const terms = query.toLowerCase().trim().split(/\s+/).filter(Boolean);
    for (const choice of choices) {
      const text = `${choice.label} ${choice.detail ?? ''} ${choice.group ?? ''}`.toLowerCase();
      if (!terms.every(term => text.includes(term) || (choice.profile && matchesProfileQuery(choice.profile, term)))) continue;
      const label = choice.group ?? '';
      const key = JSON.stringify([choice.section ?? '', label]);
      if (!grouped.has(key)) grouped.set(key, { label, rows: [] });
      grouped.get(key)?.rows.push(choice);
    }
    return grouped;
  });
  const flatRows = $derived.by(() => {
    const rows: HostChoice[] = [];
    for (const group of groups.values()) rows.push(...group.rows);
    return rows;
  });
  const focusableIds = $derived(flatRows.filter(row => !row.disabled).map(row => row.id));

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
    const row = flatRows.find(item => item.id === id);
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
  <div class="host-list" bind:this={listEl} role="listbox" tabindex="-1" aria-label={i18n.t('hostPicker.search')} onkeydown={handleListKey}>
    {#each groups as [key, group] (key)}
      {@const enabled = group.rows.filter(row => !row.disabled).map(row => row.id)}
      {@const allSelected = enabled.every(id => selected.includes(id))}
      {#if group.label || groupSelection}<div class="group">
        <strong>{group.label || i18n.t('sidebar.ungrouped')}</strong>
        {#if groupSelection}<button type="button" disabled={disabled || !enabled.length || (!allSelected && selected.length >= limit)} onclick={() => toggle(enabled)}>{i18n.t(allSelected ? 'hostPicker.clearGroup' : 'hostPicker.selectGroup')}</button>{/if}
      </div>{/if}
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
    {:else}<p>{i18n.t('common.noMatches')}</p>{/each}
  </div>
</div>
<style>
  .choices{display:grid;gap:6px;min-width:0}.host-list{max-height:240px;overflow:auto;overscroll-behavior:contain}.roomy{height:100%;grid-template-rows:auto minmax(0,1fr)}.roomy .host-list{max-height:none}.group,.row{display:flex;align-items:center;gap:8px;padding:5px}.group{justify-content:space-between}.row span{min-width:0;overflow-wrap:anywhere}small{display:block;color:var(--color-fg-muted)}input[type=search],button{min-width:0;color:inherit;background:var(--color-panel);border:1px solid var(--color-border-soft);padding:5px;border-radius:4px}.pick{width:100%;text-align:start;border-color:transparent}.pick:hover,.pick[aria-selected=true],.row.active{background:var(--color-panel-2)}.pick[aria-selected=true]{color:var(--color-accent)}button:disabled{opacity:.5}p{margin:4px 0;color:var(--color-fg-muted)}.row:focus-visible{outline:2px solid var(--color-accent);outline-offset:-2px}
</style>
