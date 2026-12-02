<script lang="ts">
  import type { MonitoringSample } from '../lib/monitoringTypes';
  import { monitoringMessage as m, monitoringNumber, monitoringBytes } from '../lib/monitoringMessages';

  let { samples, metric, label }: { samples: MonitoringSample[]; metric: 'cpu' | 'memory' | 'disk' | 'network'; label: string } = $props();

  const width = 360;
  const height = 88;

  const toneVar = $derived(
    metric === 'cpu'
      ? 'var(--color-info)'
      : metric === 'memory'
        ? 'var(--color-success)'
        : metric === 'disk'
          ? 'var(--color-warning)'
          : 'var(--color-accent)',
  );

  const values = $derived(
    samples.map((sample) => ({
      at: sample.at,
      value:
        metric === 'cpu'
          ? sample.stats.cpu_percent
          : metric === 'memory'
            ? sample.stats.mem_percent
            : metric === 'disk'
              ? sample.stats.disk_percent
              : sample.network_rates.length && sample.network_rates.every((r) => r.rx_bytes_per_second != null && r.tx_bytes_per_second != null)
                ? sample.network_rates.reduce((sum, r) => sum + r.rx_bytes_per_second! + r.tx_bytes_per_second!, 0)
                : null,
    })),
  );
  const ceiling = $derived(metric === 'network' ? Math.max(1, ...values.map((v) => v.value ?? 0)) : 100);
  const start = $derived(samples[0]?.at ?? 0);
  const end = $derived(samples.at(-1)?.at ?? start);
  const segments = $derived.by(() => {
    const paths: string[] = [];
    let path = '';
    for (const point of values) {
      if (point.value == null || !Number.isFinite(point.value)) {
        if (path) paths.push(path);
        path = '';
        continue;
      }
      const x = end > start ? ((point.at - start) / (end - start)) * width : width / 2;
      const y = height - Math.min(1, Math.max(0, point.value / ceiling)) * (height - 4) - 2;
      path += `${path ? ' L' : 'M'}${x.toFixed(1)},${y.toFixed(1)}`;
    }
    if (path) paths.push(path);
    return paths;
  });
</script>

<figure style={`--chart-tone:${toneVar}`}>
  <figcaption>
    <span class="chart-label">{label}</span>
    <strong class="chart-value">
      {metric === 'network' ? monitoringBytes(values.at(-1)?.value, true) : monitoringNumber(values.at(-1)?.value, '%')}
    </strong>
  </figcaption>
  {#if values.some((v) => v.value != null)}
    <svg viewBox={`-2 -2 ${width + 4} ${height + 4}`} role="img" aria-label={`${label}: ${samples.length}`}>
      <path class="grid" d={`M0,${height / 2}H${width} M0,${height}H${width}`} />
      {#each segments as path, index (index)}
        <path d={path} class="line" />
      {/each}
      {#if values.length === 1 && values[0]!.value != null}
        <circle cx={width / 2} cy={height - Math.min(1, values[0]!.value / ceiling) * (height - 4) - 2} r="2.5" />
      {/if}
    </svg>
    <div class="axis">
      <span>{new Date(start).toLocaleTimeString()}</span>
      <span>{new Date(end).toLocaleTimeString()}</span>
    </div>
  {:else}
    <div class="no-data">{m('unavailable')}</div>
  {/if}
</figure>

<style>
  figure {
    margin: 0;
    min-width: 0;
  }

  figcaption,
  .axis {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 8px;
  }

  figcaption {
    font-size: var(--text-meta);
    margin-bottom: 6px;
  }

  .chart-label {
    color: var(--color-fg-muted);
  }

  .chart-value {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
    font-weight: 600;
    color: var(--color-fg);
  }

  svg {
    width: 100%;
    height: 88px;
    display: block;
    overflow: visible;
  }

  .grid {
    stroke: var(--color-border-soft);
    fill: none;
    stroke-width: 1;
    stroke-dasharray: 2 3;
  }

  .line {
    stroke: var(--chart-tone, var(--color-accent));
    fill: none;
    stroke-width: 1.75;
    vector-effect: non-scaling-stroke;
    stroke-linecap: round;
    stroke-linejoin: round;
  }

  circle {
    fill: var(--chart-tone, var(--color-accent));
  }

  .axis {
    font-family: var(--font-mono);
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    font-variant-numeric: tabular-nums;
    margin-top: 4px;
  }

  .no-data {
    height: 104px;
    display: grid;
    place-items: center;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    background: var(--color-bg-soft);
    border: 1px dashed var(--color-border-soft);
    border-radius: var(--radius-sm);
  }
</style>
