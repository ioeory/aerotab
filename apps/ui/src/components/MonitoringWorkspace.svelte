<script lang="ts">
  import { Plus, Play, Square, Pencil, Trash2, X, List, LineChart, Search, Server } from '@lucide/svelte';
  import type { RpcClient } from '../lib/rpc';
  import type { StoredProfile } from '../lib/types';
  import type { MonitoringSample, MonitoringPanel } from '../lib/monitoringTypes';
  import { getHostMonitoring } from '../lib/hostMonitoring.svelte';
  import { monitoringMessage as m, monitoringNumber as number, monitoringBytes as bytes } from '../lib/monitoringMessages';
  import MonitoringHostPicker from './MonitoringHostPicker.svelte';
  import MonitoringChart from './MonitoringChart.svelte';
  import HostSystemPanel from './HostSystemPanel.svelte';

  let { rpc, profiles, onError }: { rpc: RpcClient; profiles: StoredProfile[]; onError: (message: string) => void } = $props();
  const monitoring = $derived(getHostMonitoring(rpc));
  const panel = $derived(monitoring.panels.find((item) => item.id === monitoring.selectedPanelId));
  const running = $derived(!!panel && monitoring.running.includes(panel.id));
  let picker = $state<'new' | 'edit' | null>(null);
  let nameMode = $state<'new' | 'rename' | null>(null);
  let draftName = $state('');
  let confirmDelete = $state(false);
  let detailProfileId = $state<string | null>(null);
  let clock = $state(Date.now());

  $effect(() => {
    monitoring.setProfiles(profiles);
  });
  $effect(() => {
    const timer = setInterval(() => {
      clock = Date.now();
    }, 1000);
    return () => clearInterval(timer);
  });
  $effect(() => {
    if (monitoring.persistenceError) onError(m('persistenceError'));
  });

  const rows = $derived.by(() => {
    void monitoring.revision;
    if (!panel) return [];
    return panel.profileIds
      .map((id) => ({ id, profile: profiles.find((p) => p.id === id), snapshot: monitoring.service.snapshot(id) }))
      .filter((row) =>
        `${row.profile?.name ?? row.id} ${row.profile?.kind === 'ssh' ? row.profile.ssh.host : ''}`
          .toLowerCase()
          .includes(panel.search.toLowerCase()),
      )
      .sort((a, b) =>
        panel.sort === 'cpu'
          ? (b.snapshot.latest?.stats.cpu_percent ?? -1) - (a.snapshot.latest?.stats.cpu_percent ?? -1)
          : panel.sort === 'memory'
            ? (b.snapshot.latest?.stats.mem_percent ?? -1) - (a.snapshot.latest?.stats.mem_percent ?? -1)
            : (a.profile?.name ?? a.id).localeCompare(b.profile?.name ?? b.id),
      );
  });

  function update(patch: Partial<MonitoringPanel>): void {
    if (panel) monitoring.update(panel.id, patch);
  }
  function history(samples: MonitoringSample[]): MonitoringSample[] {
    return samples.filter((s) => s.at >= clock - (panel?.rangeMinutes ?? 15) * 60000);
  }
  function newPanel(): void {
    draftName = `${m('title')} ${monitoring.panels.length + 1}`;
    nameMode = 'new';
  }
  function nameConfirm(): void {
    if (!draftName.trim()) return;
    if (nameMode === 'new') {
      nameMode = null;
      picker = 'new';
    } else {
      update({ name: draftName.trim() });
      nameMode = null;
    }
  }
  function picked(ids: string[]): void {
    if (picker === 'new') monitoring.create(draftName.trim(), ids);
    else update({ profileIds: ids });
    picker = null;
  }
  function sumNetwork(sample: MonitoringSample | undefined): number | null {
    if (!sample?.network_rates.length || sample.network_rates.some((r) => r.rx_bytes_per_second == null || r.tx_bytes_per_second == null)) return null;
    return sample.network_rates.reduce((total, row) => total + row.rx_bytes_per_second! + row.tx_bytes_per_second!, 0);
  }
  function status(hasSample: boolean, error: boolean): string {
    void monitoring.revision;
    return monitoring.service.isPaused()
      ? m('paused')
      : error
        ? m('probeFailed')
        : running
          ? hasSample
            ? m('sampling')
            : m('waiting')
          : hasSample
            ? m('stopped')
            : m('notStarted');
  }
</script>

<section class="ws-shell monitoring-workspace" aria-label={m('title')}>
  <header class="ws-header">
    <div class="ws-header-text">
      <h1>{m('title')}</h1>
      <p>{m('keepRunning')}</p>
    </div>
    <div class="ws-header-actions">
      <button type="button" class="btn-primary" onclick={newPanel}>
        <Plus size={14} aria-hidden="true" />
        <span>{m('newPanel')}</span>
      </button>
    </div>
  </header>

  <nav aria-label={m('title')} class="panels">
    {#each monitoring.panels as item (item.id)}
      <button
        type="button"
        class="panel-tab"
        class:active={panel?.id === item.id}
        aria-current={panel?.id === item.id ? 'page' : undefined}
        onclick={() => monitoring.select(item.id)}
      >
        <span class:live={monitoring.running.includes(item.id)} class="dot" aria-hidden="true"></span>
        <span>{item.name}</span>
        <small>{item.profileIds.length}</small>
      </button>
    {/each}
  </nav>

  {#if monitoring.persistenceError}
    <div class="ws-banner ws-banner--warn inline-banner" role="alert">
      <span>{m('persistenceError')}</span>
      <button type="button" class="btn-secondary" onclick={() => { if (panel) monitoring.update(panel.id, {}); }}>{m('retry')}</button>
    </div>
  {/if}

  {#if panel}
    <div class="panel-heading">
      <div class="panel-heading-meta">
        <h2>{panel.name}</h2>
        <span class="ws-badge">{panel.profileIds.length} {m('hosts')}</span>
      </div>
      <div class="panel-heading-actions">
        <button type="button" class="btn-secondary" onclick={() => { draftName = panel.name; nameMode = 'rename'; }}>
          <Pencil size={13} aria-hidden="true" />
          <span>{m('rename')}</span>
        </button>
        <button type="button" class="btn-danger" onclick={() => { confirmDelete = true; }}>
          <Trash2 size={13} aria-hidden="true" />
          <span>{m('delete')}</span>
        </button>
      </div>
    </div>

    {#if confirmDelete}
      <div class="ws-banner ws-banner--danger inline-banner" role="alert">
        <span class="confirm-text">{m('deleteConfirm')}</span>
        <button type="button" class="btn-danger" onclick={() => { monitoring.remove(panel.id); confirmDelete = false; }}>{m('confirm')}</button>
        <button type="button" class="btn-secondary" onclick={() => { confirmDelete = false; }}>{m('cancel')}</button>
      </div>
    {/if}

    <div class="ws-toolbar">
      <button
        type="button"
        class={running ? 'btn-danger' : 'btn-primary'}
        onclick={() => (running ? monitoring.stop(panel.id) : monitoring.start(panel.id))}
        disabled={!panel.profileIds.length}
      >
        {#if running}
          <Square size={12} aria-hidden="true" />
          <span>{m('stop')}</span>
        {:else}
          <Play size={12} aria-hidden="true" />
          <span>{m('start')}</span>
        {/if}
      </button>

      <button type="button" class="btn-secondary" onclick={() => { picker = 'edit'; }}>
        <Server size={13} aria-hidden="true" />
        <span>{m('editHosts')}</span>
      </button>

      <label class="ctrl-label">
        <span>{m('interval')}</span>
        <select class="ctrl-select" value={panel.intervalMs} onchange={(event) => update({ intervalMs: Number(event.currentTarget.value) })}>
          {#each [1000, 2000, 5000, 10000, 30000, 60000] as interval}
            <option value={interval}>{interval / 1000} {m('seconds')}</option>
          {/each}
        </select>
      </label>

      <label class="ctrl-label">
        <span>{m('range')}</span>
        <select class="ctrl-select" value={panel.rangeMinutes} onchange={(event) => update({ rangeMinutes: Number(event.currentTarget.value) })}>
          {#each [5, 15, 30, 60] as range}
            <option value={range}>{range} {m('minutes')}</option>
          {/each}
        </select>
      </label>

      <label class="ctrl-label">
        <span>{m('sort')}</span>
        <select class="ctrl-select" value={panel.sort} onchange={(event) => update({ sort: event.currentTarget.value as MonitoringPanel['sort'] })}>
          <option value="name">{m('name')}</option>
          <option value="cpu">{m('cpu')}</option>
          <option value="memory">{m('memory')}</option>
        </select>
      </label>

      <div class="spacer"></div>

      <div class="segmented" role="group" aria-label={m('title')}>
        <button type="button" class="seg-btn" aria-pressed={panel.view === 'list'} onclick={() => update({ view: 'list' })}>
          <List size={13} aria-hidden="true" />
          <span>{m('list')}</span>
        </button>
        <button type="button" class="seg-btn" aria-pressed={panel.view === 'chart'} onclick={() => update({ view: 'chart' })}>
          <LineChart size={13} aria-hidden="true" />
          <span>{m('chart')}</span>
        </button>
      </div>

      <div class="search-box">
        <Search size={13} class="search-icon" aria-hidden="true" />
        <input
          class="search-input"
          type="search"
          aria-label={m('search')}
          placeholder={m('search')}
          value={panel.search}
          oninput={(event) => update({ search: event.currentTarget.value })}
        />
      </div>
    </div>

    <div class="content">
      {#if panel.view === 'list'}
        <div class="table-scroll">
          <table>
            <thead>
              <tr>
                <th scope="col">{m('name')}</th>
                <th scope="col">{m('cpu')}</th>
                <th scope="col">{m('memory')}</th>
                <th scope="col">{m('disk')}</th>
                <th scope="col">{m('network')} ↓↑</th>
                <th scope="col">{m('latency')}</th>
                <th scope="col">{m('lastSample')}</th>
                <th scope="col"><span class="visually-hidden">{m('removeHost')}</span></th>
              </tr>
            </thead>
            <tbody>
              {#each rows as row (row.id)}
                <tr>
                  <td>
                    <button type="button" class="host-name" onclick={() => { detailProfileId = row.id; }}>
                      {row.profile?.name ?? row.id}
                    </button>
                    <small class:error-status={!row.profile || !!row.snapshot.error}>
                      {!row.profile ? m('missingProfile') : status(!!row.snapshot.latest, !!row.snapshot.error)}
                    </small>
                  </td>
                  <td>{number(row.snapshot.latest?.stats.cpu_percent, '%')}</td>
                  <td>{number(row.snapshot.latest?.stats.mem_percent, '%')}</td>
                  <td>{number(row.snapshot.latest?.stats.disk_percent, '%')}</td>
                  <td>{bytes(sumNetwork(row.snapshot.latest), true)}</td>
                  <td>{number(row.snapshot.latest?.probeMs, ' ms')}</td>
                  <td class="muted-cell">{row.snapshot.latest ? new Date(row.snapshot.latest.at).toLocaleTimeString() : '—'}</td>
                  <td>
                    <button
                      type="button"
                      class="toolbtn"
                      aria-label={`${m('removeHost')}: ${row.profile?.name ?? row.id}`}
                      title={m('removeHost')}
                      onclick={() => update({ profileIds: panel.profileIds.filter((id) => id !== row.id) })}
                    >
                      <X size={13} aria-hidden="true" />
                    </button>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else}
        <div class="host-charts">
          {#each rows as row (row.id)}
            {@const samples = history(row.snapshot.history)}
            <article class="ws-card chart-card">
              <header class="chart-card-header">
                <div class="min-w-0">
                  <button type="button" class="host-name" onclick={() => { detailProfileId = row.id; }}>
                    {row.profile?.name ?? row.id}
                  </button>
                  <small class:error-status={!!row.snapshot.error}>{status(!!row.snapshot.latest, !!row.snapshot.error)}</small>
                </div>
                <button
                  type="button"
                  class="toolbtn"
                  aria-label={`${m('removeHost')}: ${row.profile?.name ?? row.id}`}
                  title={m('removeHost')}
                  onclick={() => update({ profileIds: panel.profileIds.filter((id) => id !== row.id) })}
                >
                  <X size={13} aria-hidden="true" />
                </button>
              </header>
              <div class="charts">
                <MonitoringChart {samples} metric="cpu" label={m('cpuHistory')} />
                <MonitoringChart {samples} metric="memory" label={m('memoryHistory')} />
                <MonitoringChart {samples} metric="disk" label={m('diskHistory')} />
                <MonitoringChart {samples} metric="network" label={m('networkHistory')} />
              </div>
              <p class="actual-range">
                {m('actualRange')}: {samples.length ? `${new Date(samples[0]!.at).toLocaleTimeString()} – ${new Date(samples.at(-1)!.at).toLocaleTimeString()}` : m('waiting')}
              </p>
            </article>
          {/each}
        </div>
      {/if}

      {#if !rows.length}
        <div class="ws-empty">
          <p>{panel.profileIds.length ? m('noResults') : m('noHosts')}</p>
          <button type="button" class="btn-secondary" onclick={() => { picker = 'edit'; }}>{m('addHosts')}</button>
        </div>
      {/if}
    </div>
  {:else}
    <div class="ws-empty">
      <h2>{m('title')}</h2>
      <p>{m('empty')}</p>
      <button type="button" class="btn-primary" onclick={newPanel}>
        <Plus size={14} aria-hidden="true" />
        <span>{m('newPanel')}</span>
      </button>
    </div>
  {/if}

  <footer class="ws-footer">{m('historyHint')}</footer>

  {#if nameMode}
    <div class="name-overlay" role="presentation" onclick={(e) => { if (e.target === e.currentTarget) nameMode = null; }}>
      <form
        class="panel name-form"
        onsubmit={(event) => {
          event.preventDefault();
          nameConfirm();
        }}
      >
        <label class="name-label">
          <span>{m('panelName')}</span>
          <input class="input" aria-label={m('panelName')} bind:value={draftName} maxlength="120" required />
        </label>
        <div class="name-actions">
          <button type="button" class="btn-secondary" onclick={() => { nameMode = null; }}>{m('cancel')}</button>
          <button class="btn-primary" type="submit" disabled={!draftName.trim()}>{m('confirm')}</button>
        </div>
      </form>
    </div>
  {/if}

  {#if picker}
    <MonitoringHostPicker
      {profiles}
      selected={picker === 'edit' ? panel?.profileIds ?? [] : []}
      onConfirm={picked}
      onClose={() => { picker = null; }}
    />
  {/if}

  {#if detailProfileId}
    <div class="system-detail">
      <div class="detail-bar">
        <button type="button" class="btn-ghost" onclick={() => { detailProfileId = null; }}>
          <X size={14} aria-hidden="true" />
          <span>{m('cancel')}</span>
        </button>
      </div>
      <HostSystemPanel {rpc} profileId={detailProfileId} {onError} />
    </div>
  {/if}
</section>

<style>
  .panels {
    display: flex;
    flex-shrink: 0;
    gap: 6px;
    padding: 8px 20px;
    overflow-x: auto;
    background: var(--color-panel);
    border-bottom: 1px solid var(--color-border-soft);
  }

  .panel-tab {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    min-height: 30px;
    padding: 4px 10px;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--color-fg-muted);
    font: inherit;
    font-size: var(--text-compact);
    font-weight: 500;
    white-space: nowrap;
    cursor: pointer;
    transition: background-color var(--duration-fast) ease, color var(--duration-fast) ease, border-color var(--duration-fast) ease;
  }

  .panel-tab:hover {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }

  .panel-tab.active {
    background: var(--color-surface-selected);
    border-color: color-mix(in oklab, var(--color-accent) 45%, var(--color-border-soft));
    color: var(--color-accent-text);
    font-weight: 600;
  }

  .panel-tab small {
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }

  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--color-fg-muted);
    opacity: 0.4;
  }

  .dot.live {
    background: var(--color-success);
    opacity: 1;
  }

  .inline-banner {
    margin: 10px 20px 0;
  }

  .confirm-text {
    margin-right: auto;
  }

  .panel-heading {
    padding: 12px 20px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    border-bottom: 1px solid var(--color-border-soft);
    background: var(--color-bg);
  }

  .panel-heading-meta {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .panel-heading h2 {
    margin: 0;
    font-size: var(--text-section);
    font-weight: 600;
    color: var(--color-fg);
  }

  .panel-heading-actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .ctrl-label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }

  .ctrl-select {
    min-height: 30px;
    padding: 4px 8px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-bg);
    color: var(--color-fg);
    font: inherit;
    font-size: var(--text-compact);
  }

  .spacer {
    flex: 1;
  }

  .segmented {
    display: inline-flex;
    padding: 2px;
    border-radius: var(--radius-sm);
    background: var(--color-bg);
    border: 1px solid var(--color-border-soft);
  }

  .seg-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    min-height: 26px;
    padding: 3px 9px;
    border: 0;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--color-fg-muted);
    font: inherit;
    font-size: var(--text-meta);
    font-weight: 500;
    cursor: pointer;
    transition: background-color var(--duration-fast) ease, color var(--duration-fast) ease;
  }

  .seg-btn:hover {
    color: var(--color-fg);
  }

  .seg-btn[aria-pressed='true'] {
    background: var(--color-surface-selected);
    color: var(--color-accent-text);
    font-weight: 600;
  }

  .search-box {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 30px;
    padding: 0 8px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-bg);
    color: var(--color-fg-muted);
  }

  .search-box:focus-within {
    border-color: var(--color-accent);
  }

  .search-input {
    width: 148px;
    border: 0;
    background: transparent;
    color: var(--color-fg);
    font: inherit;
    font-size: var(--text-compact);
    outline: none;
  }

  .content {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 0 20px;
  }

  .table-scroll {
    overflow: auto;
  }

  table {
    width: 100%;
    border-collapse: collapse;
    font-variant-numeric: tabular-nums;
    text-align: right;
  }

  th {
    padding: 11px 10px;
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--color-fg-muted);
    white-space: nowrap;
    border-bottom: 1px solid var(--color-border-soft);
  }

  td {
    padding: 10px;
    border-top: 1px solid var(--color-border-soft);
    white-space: nowrap;
    font-size: var(--text-compact);
    color: var(--color-fg);
  }

  tbody tr:hover td {
    background: var(--color-surface-hover);
  }

  td:first-child,
  th:first-child {
    text-align: left;
    max-width: 260px;
  }

  .muted-cell {
    color: var(--color-fg-muted);
    font-family: var(--font-mono);
    font-size: var(--text-meta);
  }

  .host-name {
    font-size: var(--text-compact);
    font-weight: 600;
    border: 0;
    padding: 0;
    background: transparent;
    color: var(--color-fg);
    text-align: left;
    cursor: pointer;
    overflow-wrap: anywhere;
    white-space: normal;
  }

  .host-name:hover {
    color: var(--color-accent-text);
    text-decoration: underline;
  }

  td small,
  article small {
    display: block;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    margin-top: 2px;
    max-width: 300px;
    white-space: normal;
  }

  .error-status {
    color: var(--color-warning);
  }

  .host-charts {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 420px), 1fr));
    gap: 14px;
    padding: 16px 0;
  }

  .chart-card {
    overflow: hidden;
  }

  .chart-card-header {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    margin-bottom: 16px;
    gap: 10px;
  }

  .charts {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 18px 16px;
  }

  .actual-range {
    color: var(--color-fg-muted);
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    margin: 14px 0 0;
  }

  .ws-footer {
    padding: 9px 20px;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    background: var(--color-panel);
    border-top: 1px solid var(--color-border-soft);
    flex-shrink: 0;
  }

  .name-overlay {
    position: absolute;
    inset: 0;
    background: var(--color-overlay, rgba(0, 0, 0, 0.55));
    backdrop-filter: blur(2px);
    z-index: var(--z-drawer);
    display: grid;
    place-items: center;
    padding: 16px;
  }

  .name-form {
    padding: 18px 20px;
    max-width: 380px;
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .name-label {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: var(--text-compact);
    font-weight: 500;
    color: var(--color-fg);
  }

  .name-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }

  .system-detail {
    position: absolute;
    right: 0;
    top: 0;
    bottom: 0;
    width: min(420px, 100%);
    z-index: var(--z-palette);
    background: var(--color-panel);
    border-left: 1px solid var(--color-border);
    box-shadow: var(--shadow-lg);
    display: flex;
    flex-direction: column;
  }

  .system-detail :global(.system-panel) {
    flex: 1;
    min-height: 0;
  }

  .detail-bar {
    display: flex;
    justify-content: flex-end;
    padding: 6px 10px;
    background: var(--color-bg-soft);
    border-bottom: 1px solid var(--color-border-soft);
  }

  @media (max-width: 700px) {
    .panels,
    .panel-heading,
    .content {
      padding-left: 14px;
      padding-right: 14px;
    }
    .spacer {
      display: none;
    }
    .charts {
      grid-template-columns: 1fr;
    }
  }
</style>
