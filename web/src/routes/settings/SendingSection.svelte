<script lang="ts">
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import HeaderPreview from '../../lib/ui/HeaderPreview.svelte';
  import HeaderTemplateEditor from './HeaderTemplateEditor.svelte';
  import { sd } from './draft.svelte';
  import { app, isManaged } from '../../lib/stores/app.svelte';
  import { t, fmtDuration } from '../../lib/i18n/index.svelte';
  import { SPEEDS, speedLabel, estimateSeconds, errorText } from '../../lib/domain';
  import { upload, api, url } from '../../lib/api/client';
  import { toast } from '../../lib/stores/toast.svelte';
  import { confirm } from '../../lib/stores/confirm.svelte';
  import type { Dither, Fit, Resolution, RetryOn } from '../../lib/api/types';
  import { ImagePlus, Trash2 } from '@lucide/svelte';

  const d = $derived(sd.draft!);
  const DEFAULT_TEMPLATE = '{date}  {station_name}  {station_id}|{subject}|{page_label} {page}/{pages}';

  const bps = $derived(SPEEDS.find((s) => s.value === d.fax.max_speed)?.bps ?? 14400);
  const resText = $derived(
    d.fax.default_resolution === 'standard'
      ? t('set.send.resStandardDesc')
      : d.fax.default_resolution === 'fine'
        ? t('set.send.resFineDesc')
        : t('set.send.resSuperDesc'),
  );
  const estimate = $derived(estimateSeconds(3, d.fax.default_resolution, bps));

  const retryOptions: { v: RetryOn; label: 'set.send.retryBusy' | 'set.send.retryNoAnswer' | 'set.send.retryFaxError' | 'set.send.retryNetwork' }[] = [
    { v: 'busy', label: 'set.send.retryBusy' },
    { v: 'no_answer', label: 'set.send.retryNoAnswer' },
    { v: 'fax_error', label: 'set.send.retryFaxError' },
    { v: 'network', label: 'set.send.retryNetwork' },
  ];
  function toggleRetry(v: RetryOn, on: boolean) {
    const set = new Set(d.fax.retry_on);
    if (on) set.add(v);
    else set.delete(v);
    d.fax.retry_on = retryOptions.map((o) => o.v).filter((x) => set.has(x));
  }

  // ---- cover logo ----
  let logoV = $state(Date.now());
  let logoBusy = $state(false);
  let fileInput: HTMLInputElement | undefined = $state();

  function setLogoFlag(v: boolean) {
    if (app.settings) app.settings.fax.cover_logo = v;
    d.fax.cover_logo = v;
  }

  async function onLogo(e: Event) {
    const f = (e.currentTarget as HTMLInputElement).files?.[0];
    (e.currentTarget as HTMLInputElement).value = '';
    if (!f) return;
    logoBusy = true;
    try {
      await upload('/settings/cover-logo', [f]).promise;
      setLogoFlag(true);
      logoV = Date.now();
      toast({ kind: 'success', title: t('set.send.logoUploaded') });
    } catch (err) {
      toast({ kind: 'error', title: t('set.send.logoFailed'), message: errorText(err) });
    } finally {
      logoBusy = false;
    }
  }
  async function removeLogo() {
    if (!(await confirm({ title: t('set.send.logoRemoveConfirm'), confirmLabel: t('common.remove'), danger: true }))) return;
    try {
      await api.del('/settings/cover-logo');
      setLogoFlag(false);
    } catch (err) {
      toast({ kind: 'error', title: t('common.error'), message: errorText(err) });
    }
  }

  function num(path: string) {
    return sd.error(path);
  }
  $effect(() => {
    sd.setClientError('fax.retries', d.fax.retries < 0 || d.fax.retries > 20 ? t('set.rangeError', { min: 0, max: 20 }) : null);
    sd.setClientError('fax.retry_interval_minutes', d.fax.retry_interval_minutes < 1 ? t('set.rangeError', { min: 1, max: 1440 }) : null);
    sd.setClientError('fax.ring_timeout_seconds', d.fax.ring_timeout_seconds < 10 || d.fax.ring_timeout_seconds > 300 ? t('set.rangeError', { min: 10, max: 300 }) : null);
    sd.setClientError('fax.max_concurrent_sends', d.fax.max_concurrent_sends < 1 || d.fax.max_concurrent_sends > 16 ? t('set.rangeError', { min: 1, max: 16 }) : null);
  });
</script>

<Section title={t('set.send.transmissionTitle')} description={t('set.send.transmissionDesc')}>
  <Field label={t('set.send.resolution')} managed={isManaged('fax.default_resolution')}>
    <Segmented
      bind:value={d.fax.default_resolution}
      label={t('set.send.resolution')}
      disabled={isManaged('fax.default_resolution')}
      options={[
        { value: 'standard' as Resolution, label: t('set.send.resStandard') },
        { value: 'fine' as Resolution, label: t('set.send.resFine') },
        { value: 'super_fine' as Resolution, label: t('set.send.resSuper') },
      ]}
    />
    <div class="help">{resText} {t('set.send.estimate', { d: fmtDuration(estimate) })}</div>
  </Field>
  <div class="grid-2">
    <Field label={t('set.send.maxSpeed')} for="s-speed" help={t('set.send.maxSpeedHelp')} managed={isManaged('fax.max_speed')}>
      <select id="s-speed" class="select" bind:value={d.fax.max_speed} disabled={isManaged('fax.max_speed')}>
        {#each SPEEDS as s (s.value)}
          <option value={s.value}>{speedLabel(s.value)}</option>
        {/each}
      </select>
    </Field>
  </div>
  <Switch bind:checked={d.fax.ecm} label={t('set.send.ecm')} description={t('set.send.ecmDesc')} disabled={isManaged('fax.ecm')} />
  <Switch
    bind:checked={d.fax.allow_2d_compression}
    label={t('set.send.compression')}
    description={t('set.send.compressionDesc')}
    disabled={isManaged('fax.allow_2d_compression')}
  />
</Section>

<Section title={t('set.send.headerTitle')} description={t('set.send.headerDesc')}>
  <Switch bind:checked={d.fax.header_enabled} label={t('set.send.headerEnabled')} description={t('set.send.headerEnabledDesc')} disabled={isManaged('fax.header_enabled')} />
  {#if d.fax.header_enabled}
    <Field label={t('set.send.template')} managed={isManaged('fax.header_template')} error={sd.error('fax.header_template')}>
      {#snippet aside()}
        {#if d.fax.header_template !== DEFAULT_TEMPLATE && !isManaged('fax.header_template')}
          <button class="linkbtn" type="button" onclick={() => (d.fax.header_template = DEFAULT_TEMPLATE)}>{t('set.send.resetTemplate')}</button>
        {/if}
      {/snippet}
      <HeaderTemplateEditor bind:value={d.fax.header_template} disabled={isManaged('fax.header_template')} />
    </Field>
    <div>
      <div class="label">{t('set.send.livePreview')}</div>
      <HeaderPreview
        template={d.fax.header_template}
        stationName={d.general.station_name}
        stationId={d.general.station_id}
        dateFormat={d.general.date_format}
        timeZone={d.general.time_zone}
        lang={d.general.language}
        subject={t('set.gen.sampleSubject')}
        recipient="Steuerbüro Becker"
        recipientNumber="+49 341 987650"
        page={1}
        pages={3}
      />
    </div>
  {/if}
</Section>

<Section title={t('set.send.coverTitle')} description={t('set.send.coverDesc')}>
  <Switch bind:checked={d.fax.cover_page_default} label={t('set.send.coverDefault')} description={t('set.send.coverDefaultDesc')} disabled={isManaged('fax.cover_page_default')} />
  <div>
    <div class="label">{t('set.send.logo')}</div>
    <div class="logo-row">
      <div class="logo-box" class:empty={!d.fax.cover_logo}>
        {#if d.fax.cover_logo}
          <img src={url('/settings/cover-logo', { v: logoV })} alt={t('set.send.logo')} />
        {:else}
          <ImagePlus size={22} />
        {/if}
      </div>
      <div class="stack logo-actions">
        <div class="help" style="margin:0">{t('set.send.logoHelp')}</div>
        <div class="row">
          <button class="btn sm" type="button" onclick={() => fileInput?.click()} disabled={logoBusy}>
            <ImagePlus size={15} />
            {logoBusy ? t('common.loading') : d.fax.cover_logo ? t('set.send.logoReplace') : t('set.send.logoUpload')}
          </button>
          {#if d.fax.cover_logo}
            <button class="btn sm ghost danger-text" type="button" onclick={removeLogo}><Trash2 size={15} /> {t('common.remove')}</button>
          {/if}
        </div>
        <input bind:this={fileInput} type="file" accept="image/png,image/jpeg,image/svg+xml,image/gif,image/webp" hidden onchange={onLogo} />
      </div>
    </div>
  </div>
</Section>

<Section title={t('set.send.retryTitle')} description={t('set.send.retryDesc')}>
  <div class="grid-2">
    <Field label={t('set.send.retries')} for="s-ret" help={t('set.send.retriesHelp')} managed={isManaged('fax.retries')} error={num('fax.retries')}>
      <input id="s-ret" type="number" min="0" max="20" class="input" bind:value={d.fax.retries} disabled={isManaged('fax.retries')} />
    </Field>
    <Field label={t('set.send.retryInterval')} for="s-int" help={t('set.minutes')} managed={isManaged('fax.retry_interval_minutes')} error={num('fax.retry_interval_minutes')}>
      <input id="s-int" type="number" min="1" max="1440" class="input" bind:value={d.fax.retry_interval_minutes} disabled={isManaged('fax.retry_interval_minutes')} />
    </Field>
  </div>
  <fieldset class="checks" disabled={isManaged('fax.retry_on') || d.fax.retries === 0}>
    <legend class="label">{t('set.send.retryOn')}</legend>
    {#each retryOptions as o (o.v)}
      <label class="check">
        <input type="checkbox" checked={d.fax.retry_on.includes(o.v)} onchange={(e) => toggleRetry(o.v, (e.currentTarget as HTMLInputElement).checked)} />
        {t(o.label)}
      </label>
    {/each}
  </fieldset>
  <div class="grid-2">
    <Field label={t('set.send.ringTimeout')} for="s-ring" help={t('set.send.ringTimeoutHelp')} managed={isManaged('fax.ring_timeout_seconds')} error={num('fax.ring_timeout_seconds')}>
      <input id="s-ring" type="number" min="10" max="300" class="input" bind:value={d.fax.ring_timeout_seconds} disabled={isManaged('fax.ring_timeout_seconds')} />
    </Field>
    <Field label={t('set.send.concurrent')} for="s-conc" help={t('set.send.concurrentHelp')} managed={isManaged('fax.max_concurrent_sends')} error={num('fax.max_concurrent_sends')}>
      <input id="s-conc" type="number" min="1" max="16" class="input" bind:value={d.fax.max_concurrent_sends} disabled={isManaged('fax.max_concurrent_sends')} />
    </Field>
  </div>
</Section>

<Section title={t('set.send.imageTitle')} description={t('set.send.imageDesc')}>
  <Field label={t('set.send.dither')} managed={isManaged('fax.default_dither')}>
    <Segmented
      bind:value={d.fax.default_dither}
      label={t('set.send.dither')}
      disabled={isManaged('fax.default_dither')}
      options={[
        { value: 'threshold' as Dither, label: t('set.send.ditherText') },
        { value: 'floyd_steinberg' as Dither, label: t('set.send.ditherPhoto') },
        { value: 'ordered' as Dither, label: t('set.send.ditherOrdered') },
      ]}
    />
    <div class="help">
      {d.fax.default_dither === 'threshold'
        ? t('set.send.ditherTextDesc')
        : d.fax.default_dither === 'floyd_steinberg'
          ? t('set.send.ditherPhotoDesc')
          : t('set.send.ditherOrderedDesc')}
    </div>
  </Field>
  {#if d.fax.default_dither === 'threshold'}
    <Field label={t('set.send.threshold')} for="s-thr" managed={isManaged('fax.default_threshold')}>
      {#snippet aside()}<span class="tabular small muted">{d.fax.default_threshold}</span>{/snippet}
      <input id="s-thr" type="range" min="0" max="255" bind:value={d.fax.default_threshold} disabled={isManaged('fax.default_threshold')} />
      <div class="range-legend small muted"><span>{t('set.send.lighter')}</span><span>{t('set.send.darker')}</span></div>
    </Field>
  {/if}
  <div class="grid-2">
    <Field label={t('set.send.fit')} for="s-fit" managed={isManaged('fax.default_fit')}>
      <select id="s-fit" class="select" bind:value={d.fax.default_fit} disabled={isManaged('fax.default_fit')}>
        <option value={'contain' as Fit}>{t('set.send.fitContain')}</option>
        <option value={'width' as Fit}>{t('set.send.fitWidth')}</option>
        <option value={'actual' as Fit}>{t('set.send.fitActual')}</option>
      </select>
    </Field>
  </div>
  <Switch bind:checked={d.fax.default_auto_rotate} label={t('set.send.autoRotate')} description={t('set.send.autoRotateDesc')} disabled={isManaged('fax.default_auto_rotate')} />
</Section>

<style>
  .linkbtn {
    background: none;
    border: 0;
    padding: 0;
    color: var(--accent);
    font: inherit;
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  .linkbtn:hover {
    text-decoration: underline;
  }
  .logo-row {
    display: flex;
    gap: var(--sp-4);
    align-items: center;
    flex-wrap: wrap;
  }
  .logo-box {
    width: 160px;
    height: 80px;
    border-radius: var(--r-md);
    border: 1px solid var(--border);
    background: #fff;
    display: grid;
    place-items: center;
    overflow: hidden;
    color: var(--text-3);
    flex-shrink: 0;
  }
  .logo-box.empty {
    border-style: dashed;
    background: var(--bg-sunken);
  }
  .logo-box img {
    max-width: 90%;
    max-height: 90%;
    object-fit: contain;
    filter: grayscale(1) contrast(1.4);
  }
  .logo-actions {
    gap: var(--sp-2);
    flex: 1;
    min-width: 200px;
  }
  .checks {
    border: 0;
    margin: 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2) var(--sp-5);
  }
  .checks legend {
    width: 100%;
    padding: 0;
  }
  .checks:disabled {
    opacity: 0.6;
  }
  .check {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-md);
    cursor: pointer;
  }
  .range-legend {
    display: flex;
    justify-content: space-between;
    margin-top: 2px;
  }
  .small {
    font-size: var(--fs-sm);
  }
</style>
