<script lang="ts">
  import type { DayStat } from '../api/types';
  import { fmtDate, t } from '../i18n/index.svelte';

  let { data }: { data: DayStat[] } = $props();
  let hover = $state<number | null>(null);

  const W = 600;
  const H = 140;
  const PAD_B = 18;
  const max = $derived(Math.max(1, ...data.map((d) => d.received + d.sent)));
  const nice = $derived(max <= 4 ? 4 : Math.ceil(max / 4) * 4);
  const bw = $derived(data.length ? W / data.length : W);
  function y(v: number) {
    return ((H - PAD_B) * v) / nice;
  }
  const totals = $derived(
    data.reduce((a, d) => ({ r: a.r + d.received, s: a.s + d.sent, f: a.f + d.failed }), { r: 0, s: 0, f: 0 }),
  );
</script>

<div class="chart">
  <div class="legend">
    <span><i class="sw rec"></i>{t('dash.chart.received')} <b class="tabular">{totals.r}</b></span>
    <span><i class="sw snt"></i>{t('dash.chart.sent')} <b class="tabular">{totals.s}</b></span>
    <span><i class="sw fl"></i>{t('dash.chart.failed')} <b class="tabular">{totals.f}</b></span>
  </div>
  <div class="plot">
    <svg viewBox="0 0 {W} {H}" preserveAspectRatio="none" role="img" aria-label={t('dash.chart.aria', { r: totals.r, s: totals.s, f: totals.f })}>
      {#each [0.25, 0.5, 0.75, 1] as g (g)}
        <line x1="0" x2={W} y1={H - PAD_B - (H - PAD_B) * g} y2={H - PAD_B - (H - PAD_B) * g} class="grid" />
      {/each}
      {#each data as d, i (d.date)}
        {@const x = i * bw + bw * 0.18}
        {@const w = bw * 0.64}
        {@const hr = y(d.received)}
        {@const hs = y(d.sent)}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <g onmouseenter={() => (hover = i)} onmouseleave={() => (hover = null)} class:dim={hover !== null && hover !== i}>
          <rect x={i * bw} y="0" width={bw} height={H} fill="transparent" />
          <rect {x} y={H - PAD_B - hr} width={w} height={Math.max(0, hr - (hs > 0 && hr > 0 ? 1 : 0))} class="rec" rx="1.5" />
          <rect {x} y={H - PAD_B - hr - hs} width={w} height={Math.max(0, hs - 1)} class="snt" rx="1.5" />
          {#if d.failed > 0}
            <circle cx={x + w / 2} cy={H - PAD_B - hr - hs - 5} r="2.4" class="fl" />
          {/if}
        </g>
      {/each}
      <line x1="0" x2={W} y1={H - PAD_B} y2={H - PAD_B} class="axis" />
    </svg>
    {#if hover !== null && data[hover]}
      {@const d = data[hover]}
      <div class="tip" style:left="{((hover + 0.5) / data.length) * 100}%">
        <div class="tip-date">{fmtDate(d.date, { weekday: 'short', day: 'numeric', month: 'short' })}</div>
        <div>{t('dash.chart.received')}: <b>{d.received}</b></div>
        <div>{t('dash.chart.sent')}: <b>{d.sent}</b></div>
        {#if d.failed}<div>{t('dash.chart.failed')}: <b>{d.failed}</b></div>{/if}
      </div>
    {/if}
    <div class="xlabels">
      {#if data.length}
        <span>{fmtDate(data[0].date, { day: 'numeric', month: 'short' })}</span>
        <span>{fmtDate(data[data.length - 1].date, { day: 'numeric', month: 'short' })}</span>
      {/if}
    </div>
  </div>
</div>

<style>
  .legend {
    display: flex;
    gap: var(--sp-4);
    flex-wrap: wrap;
    font-size: var(--fs-sm);
    color: var(--text-2);
    margin-bottom: var(--sp-3);
  }
  .legend span {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .sw {
    width: 10px;
    height: 10px;
    border-radius: 3px;
    display: inline-block;
  }
  .sw.rec {
    background: var(--chart-1);
  }
  .sw.snt {
    background: var(--chart-2);
  }
  .sw.fl {
    background: var(--chart-3);
    border-radius: 50%;
  }
  .plot {
    position: relative;
  }
  svg {
    width: 100%;
    height: 150px;
    display: block;
    overflow: visible;
  }
  .grid {
    stroke: var(--border);
    stroke-width: 1;
    vector-effect: non-scaling-stroke;
    stroke-dasharray: 2 3;
  }
  .axis {
    stroke: var(--border-strong);
    vector-effect: non-scaling-stroke;
  }
  .rec {
    fill: var(--chart-1);
  }
  .snt {
    fill: var(--chart-2);
  }
  .fl {
    fill: var(--chart-3);
  }
  g {
    transition: opacity var(--dur-fast);
  }
  g.dim {
    opacity: 0.45;
  }
  .xlabels {
    display: flex;
    justify-content: space-between;
    font-size: var(--fs-xs);
    color: var(--text-3);
    margin-top: -14px;
  }
  .tip {
    position: absolute;
    top: -8px;
    transform: translate(-50%, -100%);
    background: var(--text);
    color: var(--text-inverse);
    font-size: var(--fs-xs);
    padding: 6px 10px;
    border-radius: var(--r-md);
    white-space: nowrap;
    pointer-events: none;
    box-shadow: var(--shadow-md);
    z-index: 2;
  }
  .tip-date {
    font-weight: 700;
    margin-bottom: 2px;
  }
</style>
