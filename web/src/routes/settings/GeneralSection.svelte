<script lang="ts">
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import HeaderPreview from '../../lib/ui/HeaderPreview.svelte';
  import { sd } from './draft.svelte';
  import { isManaged } from '../../lib/stores/app.svelte';
  import { t } from '../../lib/i18n/index.svelte';
  import { stationIdProblem } from '../../lib/util/phone';
  import { formatDatePattern } from '../../lib/util/template';
  import type { Lang, Theme } from '../../lib/api/types';

  const d = $derived(sd.draft!);

  const DATE_PRESETS = ['dd.MM.yyyy HH:mm', 'dd.MM.yy HH:mm', 'yyyy-MM-dd HH:mm', 'dd/MM/yyyy HH:mm', 'MM/dd/yyyy HH:mm'];
  let customDate = $state(false);
  $effect(() => {
    if (!DATE_PRESETS.includes(d.general.date_format)) customDate = true;
  });

  const zones = (() => {
    try {
      const z = (Intl as unknown as { supportedValuesOf?: (k: string) => string[] }).supportedValuesOf?.('timeZone');
      if (z && z.length) return z;
    } catch {
      /* ignore */
    }
    return ['Europe/Berlin', 'Europe/Vienna', 'Europe/Zurich', 'Europe/London', 'UTC'];
  })();
  const zoneList = $derived(zones.includes(d.general.time_zone) ? zones : [d.general.time_zone, ...zones]);

  const sidProblem = $derived(stationIdProblem(d.general.station_id));
  $effect(() => {
    sd.setClientError(
      'general.station_id',
      sidProblem === 'chars' ? t('set.gen.stationIdChars') : sidProblem === 'long' ? t('set.gen.stationIdLong') : null,
    );
  });

  const example = $derived.by(() => {
    try {
      return formatDatePattern(new Date(), d.general.date_format, d.general.time_zone);
    } catch {
      return '';
    }
  });
</script>

<Section title={t('set.gen.stationTitle')} description={t('set.gen.stationDesc')}>
  <div class="grid-2">
    <Field label={t('set.gen.stationName')} for="g-name" help={t('set.gen.stationNameHelp')} managed={isManaged('general.station_name')} error={sd.error('general.station_name')}>
      <input id="g-name" class="input" bind:value={d.general.station_name} disabled={isManaged('general.station_name')} maxlength="60" />
    </Field>
    <Field label={t('set.gen.stationId')} for="g-sid" managed={isManaged('general.station_id')} error={sd.error('general.station_id')} help={t('set.gen.stationIdHelp')}>
      {#snippet aside()}
        <span class="counter" class:over={d.general.station_id.length > 20}>{d.general.station_id.length}/20</span>
      {/snippet}
      <input
        id="g-sid"
        class="input mono"
        bind:value={d.general.station_id}
        disabled={isManaged('general.station_id')}
        aria-invalid={!!sidProblem}
        inputmode="tel"
        placeholder="+49 30 1234567"
      />
    </Field>
    <Field label={t('common.company')} for="g-company" optional help={t('set.gen.companyHelp')} managed={isManaged('general.company')}>
      <input id="g-company" class="input" bind:value={d.general.company} disabled={isManaged('general.company')} />
    </Field>
    <Field label={t('common.email')} for="g-email" optional help={t('set.gen.emailHelp')} managed={isManaged('general.email')} error={sd.error('general.email')}>
      <input id="g-email" type="email" class="input" bind:value={d.general.email} disabled={isManaged('general.email')} />
    </Field>
  </div>
  <div>
    <div class="label">{t('set.gen.headerPreview')}</div>
    <HeaderPreview
      stationName={d.general.station_name}
      stationId={d.general.station_id}
      dateFormat={d.general.date_format}
      timeZone={d.general.time_zone}
      lang={d.general.language}
      template={d.fax.header_template}
      subject={t('set.gen.sampleSubject')}
    />
  </div>
</Section>

<Section title={t('set.gen.regionTitle')} description={t('set.gen.regionDesc')}>
  <Field label={t('set.gen.serverLanguage')} help={t('set.gen.serverLanguageHelp')} managed={isManaged('general.language')}>
    <Segmented
      bind:value={d.general.language}
      label={t('set.gen.serverLanguage')}
      disabled={isManaged('general.language')}
      options={[
        { value: 'de' as Lang, label: 'Deutsch' },
        { value: 'en' as Lang, label: 'English' },
      ]}
    />
  </Field>
  <div class="grid-2">
    <Field label={t('set.gen.dateFormat')} for="g-df" managed={isManaged('general.date_format')} help={example ? t('set.gen.example', { ex: example }) : undefined}>
      {#if customDate}
        <div class="row">
          <input id="g-df" class="input mono" bind:value={d.general.date_format} disabled={isManaged('general.date_format')} />
          <button class="btn ghost sm" type="button" onclick={() => { customDate = false; d.general.date_format = DATE_PRESETS[0]; }}>{t('set.gen.presets')}</button>
        </div>
      {:else}
        <select
          id="g-df"
          class="select"
          disabled={isManaged('general.date_format')}
          value={d.general.date_format}
          onchange={(e) => {
            const v = (e.currentTarget as HTMLSelectElement).value;
            if (v === '__custom') customDate = true;
            else d.general.date_format = v;
          }}
        >
          {#each DATE_PRESETS as p (p)}
            <option value={p}>{formatDatePattern(new Date(), p, d.general.time_zone)} ({p})</option>
          {/each}
          <option value="__custom">{t('set.gen.customFormat')}</option>
        </select>
      {/if}
    </Field>
    <Field label={t('set.gen.timeZone')} for="g-tz" managed={isManaged('general.time_zone')} help={t('set.gen.timeZoneHelp')}>
      <select id="g-tz" class="select" bind:value={d.general.time_zone} disabled={isManaged('general.time_zone')}>
        {#each zoneList as z (z)}
          <option value={z}>{z.replace(/_/g, ' ')}</option>
        {/each}
      </select>
    </Field>
  </div>
</Section>

<Section title={t('set.gen.appearanceTitle')} description={t('set.gen.appearanceDesc')}>
  <Field label={t('set.gen.defaultTheme')} help={t('set.gen.defaultThemeHelp')} managed={isManaged('ui.theme')}>
    <Segmented
      bind:value={d.ui.theme}
      label={t('set.gen.defaultTheme')}
      disabled={isManaged('ui.theme')}
      options={[
        { value: 'system' as Theme, label: t('theme.system') },
        { value: 'light' as Theme, label: t('theme.light') },
        { value: 'dark' as Theme, label: t('theme.dark') },
      ]}
    />
  </Field>
</Section>

<style>
  .counter {
    font-size: var(--fs-xs);
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .counter.over {
    color: var(--danger);
    font-weight: 600;
  }
</style>
