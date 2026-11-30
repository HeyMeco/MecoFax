<script lang="ts">
  import type { Dither, DraftOptions, Fit, MaxSpeed, Resolution } from '../../lib/api/types';
  import { t } from '../../lib/i18n/index.svelte';
  import { SPEEDS, speedLabel } from '../../lib/domain';
  import { app } from '../../lib/stores/app.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import { prefs } from '../../lib/stores/prefs.svelte';
  import { ChevronDown, RotateCcw, Type, Image, Grid3x3 } from '@lucide/svelte';

  interface Props {
    options: DraftOptions;
    onchange: (o: DraftOptions) => void;
  }
  let { options, onchange }: Props = $props();

  function set<K extends keyof DraftOptions>(k: K, v: DraftOptions[K]) {
    onchange({ ...options, [k]: v });
  }

  const resolutions: { v: Resolution; dpi: string }[] = [
    { v: 'standard', dpi: '204×98 dpi' },
    { v: 'fine', dpi: '204×196 dpi' },
    { v: 'super_fine', dpi: '204×391 dpi' },
  ];
  const modes: { v: Dither; icon: typeof Type }[] = [
    { v: 'threshold', icon: Type },
    { v: 'floyd_steinberg', icon: Image },
    { v: 'ordered', icon: Grid3x3 },
  ];

  const s = $derived(app.settings);
  const imageDirty = $derived(
    !!s &&
      (options.dither !== s.fax.default_dither ||
        options.threshold !== s.fax.default_threshold ||
        options.brightness !== 0 ||
        options.contrast !== 0 ||
        options.fit !== s.fax.default_fit ||
        options.auto_rotate !== s.fax.default_auto_rotate),
  );

  function resetImage() {
    if (!s) return;
    onchange({
      ...options,
      dither: s.fax.default_dither,
      threshold: s.fax.default_threshold,
      brightness: 0,
      contrast: 0,
      fit: s.fax.default_fit,
      auto_rotate: s.fax.default_auto_rotate,
    });
  }

  function tri(v: boolean | null): 'default' | 'on' | 'off' {
    return v === null ? 'default' : v ? 'on' : 'off';
  }
  function fromTri(v: 'default' | 'on' | 'off'): boolean | null {
    return v === 'default' ? null : v === 'on';
  }
</script>

<div class="opts">
  <section>
    <div class="label">{t('compose.opt.resolution')}</div>
    <div class="res" role="radiogroup" aria-label={t('compose.opt.resolution')}>
      {#each resolutions as r (r.v)}
        <button type="button" role="radio" aria-checked={options.resolution === r.v} class="res-opt" onclick={() => set('resolution', r.v)}>
          <span class="res-name">{t(`res.${r.v}`)}</span>
          <span class="res-dpi">{r.dpi}</span>
          <span class="res-desc">{t(`compose.opt.res.${r.v}`)}</span>
        </button>
      {/each}
    </div>
  </section>

  <section>
    <div class="label">{t('compose.opt.mode')}</div>
    <div class="modes" role="radiogroup" aria-label={t('compose.opt.mode')}>
      {#each modes as m (m.v)}
        {@const Icon = m.icon}
        <button type="button" role="radio" aria-checked={options.dither === m.v} class="mode" onclick={() => set('dither', m.v)}>
          <Icon size={18} />
          <span class="mode-name">{t(`compose.opt.dither.${m.v}`)}</span>
          <span class="mode-desc">{t(`compose.opt.dither.${m.v}.hint`)}</span>
        </button>
      {/each}
    </div>
  </section>

  {#if options.dither === 'threshold'}
    <section class="slider">
      <div class="sl-head">
        <label class="label" for="opt-thr">{t('compose.opt.threshold')}</label>
        <span class="val tabular">{options.threshold}</span>
      </div>
      <input id="opt-thr" type="range" min="40" max="240" step="5" value={options.threshold} oninput={(e) => set('threshold', Number(e.currentTarget.value))} />
      <div class="sl-scale"><span>{t('compose.opt.lighter')}</span><span>{t('compose.opt.darker')}</span></div>
    </section>
  {/if}

  <section class="slider">
    <div class="sl-head">
      <label class="label" for="opt-bri">{t('compose.opt.brightness')}</label>
      <span class="val tabular">{options.brightness > 0 ? '+' : ''}{options.brightness}</span>
    </div>
    <input id="opt-bri" type="range" min="-100" max="100" step="5" value={options.brightness} oninput={(e) => set('brightness', Number(e.currentTarget.value))} ondblclick={() => set('brightness', 0)} />
  </section>
  <section class="slider">
    <div class="sl-head">
      <label class="label" for="opt-con">{t('compose.opt.contrast')}</label>
      <span class="val tabular">{options.contrast > 0 ? '+' : ''}{options.contrast}</span>
    </div>
    <input id="opt-con" type="range" min="-100" max="100" step="5" value={options.contrast} oninput={(e) => set('contrast', Number(e.currentTarget.value))} ondblclick={() => set('contrast', 0)} />
  </section>
  {#if imageDirty}
    <button type="button" class="btn ghost sm reset" onclick={resetImage}><RotateCcw size={14} /> {t('compose.opt.resetImage')}</button>
  {/if}

  <details class="adv" bind:open={prefs.composeAdvancedOpen}>
    <summary><ChevronDown size={16} class="chev" /> {t('compose.opt.advanced')}</summary>
    <div class="adv-body">
      <div>
        <label class="label" for="opt-fit">{t('compose.opt.fit')}</label>
        <select id="opt-fit" class="select sm" value={options.fit} onchange={(e) => set('fit', e.currentTarget.value as Fit)}>
          <option value="contain">{t('compose.opt.fit.contain')}</option>
          <option value="width">{t('compose.opt.fit.width')}</option>
          <option value="actual">{t('compose.opt.fit.actual')}</option>
        </select>
      </div>
      <Switch checked={options.auto_rotate} label={t('compose.opt.autoRotate')} description={t('compose.opt.autoRotate.hint')} size="sm" onchange={(v) => set('auto_rotate', v)} />
      <div>
        <div class="label">{t('compose.opt.header')}</div>
        <Segmented
          size="sm"
          full
          value={tri(options.header)}
          options={[
            { value: 'default', label: `${t('common.default')} (${s?.fax.header_enabled ? t('common.on') : t('common.off')})` },
            { value: 'on', label: t('common.on') },
            { value: 'off', label: t('common.off') },
          ]}
          onchange={(v) => set('header', fromTri(v))}
        />
      </div>
      <div>
        <div class="label">{t('compose.opt.ecm')}</div>
        <Segmented
          size="sm"
          full
          value={tri(options.ecm)}
          options={[
            { value: 'default', label: `${t('common.default')} (${s?.fax.ecm ? t('common.on') : t('common.off')})` },
            { value: 'on', label: t('common.on') },
            { value: 'off', label: t('common.off') },
          ]}
          onchange={(v) => set('ecm', fromTri(v))}
        />
        <p class="help">{t('compose.opt.ecm.hint')}</p>
      </div>
      <div>
        <label class="label" for="opt-speed">{t('compose.opt.speed')}</label>
        <select id="opt-speed" class="select sm" value={options.max_speed ?? ''} onchange={(e) => set('max_speed', (e.currentTarget.value || null) as MaxSpeed | null)}>
          <option value="">{t('common.default')} ({s ? speedLabel(s.fax.max_speed) : ''})</option>
          {#each SPEEDS as sp (sp.value)}
            <option value={sp.value}>{speedLabel(sp.value)}</option>
          {/each}
        </select>
        <p class="help">{t('compose.opt.speed.hint')}</p>
      </div>
    </div>
  </details>
</div>

<style>
  .opts {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
  }
  .res {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .res .res-opt {
    display: grid;
    grid-template-columns: 1fr auto;
    align-items: baseline;
    column-gap: var(--sp-2);
  }
  .res .res-desc {
    grid-column: 1 / -1;
  }
  .res-opt,
  .mode {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--r-md);
    background: var(--bg-elev);
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition:
      border-color var(--dur-fast),
      background var(--dur-fast);
    min-width: 0;
  }
  .res-opt:hover,
  .mode:hover {
    border-color: var(--border-strong);
  }
  .res-opt[aria-checked='true'],
  .mode[aria-checked='true'] {
    border-color: var(--accent);
    background: var(--accent-soft);
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  .res-name,
  .mode-name {
    font-weight: 600;
    font-size: var(--fs-md);
  }
  .res-desc,
  .mode-desc {
    font-size: var(--fs-xs);
    color: var(--text-2);
    line-height: 1.35;
  }
  .res-dpi {
    font-size: 10px;
    color: var(--text-3);
    font-family: var(--font-mono);
  }
  .modes {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 6px;
  }
  .mode :global(svg) {
    color: var(--text-3);
    margin-bottom: 2px;
  }
  .mode[aria-checked='true'] :global(svg) {
    color: var(--accent);
  }
  .slider .label {
    margin: 0;
  }
  .sl-head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    margin-bottom: 2px;
  }
  .val {
    font-size: var(--fs-sm);
    color: var(--text-2);
    font-weight: 600;
  }
  .sl-scale {
    display: flex;
    justify-content: space-between;
    font-size: var(--fs-xs);
    color: var(--text-3);
  }
  .reset {
    align-self: flex-start;
    margin-top: -8px;
  }
  .adv {
    border-top: 1px solid var(--border);
    padding-top: var(--sp-3);
  }
  summary {
    list-style: none;
    display: flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    font-weight: 600;
    font-size: var(--fs-md);
    color: var(--text-2);
    padding: 4px 0;
    border-radius: var(--r-sm);
  }
  summary::-webkit-details-marker {
    display: none;
  }
  summary :global(.chev) {
    transition: transform var(--dur);
    transform: rotate(-90deg);
  }
  .adv[open] summary :global(.chev) {
    transform: none;
  }
  .adv-body {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    padding-top: var(--sp-3);
  }
</style>
