<script lang="ts">
  // Styled mock of the fax header line as it will appear at the top of each sent page.
  import { renderHeader, formatDatePattern } from '../util/template';
  import { i18n } from '../i18n/index.svelte';
  import { app } from '../stores/app.svelte';

  interface Props {
    template?: string;
    stationName?: string;
    stationId?: string;
    dateFormat?: string;
    timeZone?: string;
    subject?: string;
    recipient?: string;
    recipientNumber?: string;
    page?: number;
    pages?: number;
    lang?: 'de' | 'en';
    /** Show part of the page body below for context. */
    withPage?: boolean;
  }
  let {
    template,
    stationName,
    stationId,
    dateFormat,
    timeZone,
    subject = '',
    recipient = '',
    recipientNumber = '',
    page = 1,
    pages = 2,
    lang,
    withPage = true,
  }: Props = $props();

  const s = $derived(app.settings);
  const tpl = $derived(template ?? s?.fax.header_template ?? '{date}  {station_name}  {station_id}|{subject}|{page_label} {page}/{pages}');
  const l = $derived(lang ?? s?.general.language ?? i18n.lang);
  const parts = $derived(
    renderHeader(tpl, {
      date: formatDatePattern(new Date(), dateFormat ?? s?.general.date_format ?? 'dd.MM.yyyy HH:mm', timeZone ?? s?.general.time_zone),
      station_name: stationName ?? s?.general.station_name ?? 'MecoFax',
      station_id: stationId ?? s?.general.station_id ?? '',
      subject,
      recipient,
      recipient_number: recipientNumber,
      page,
      pages,
      page_label: l === 'de' ? 'Seite' : 'Page',
    }),
  );
</script>

<div class="hp" aria-label="Header line preview">
  <div class="line">
    <span class="l">{parts.left}</span>
    <span class="c">{parts.center}</span>
    <span class="r">{parts.right}</span>
  </div>
  {#if withPage}
    <div class="body" aria-hidden="true">
      <i style="width:42%"></i>
      <i style="width:30%"></i>
      <i style="width:0;height:6px"></i>
      <i style="width:88%"></i>
      <i style="width:92%"></i>
      <i style="width:76%"></i>
    </div>
  {/if}
</div>

<style>
  .hp {
    background: #fff;
    color: #000;
    border-radius: 4px;
    box-shadow: var(--paper-shadow);
    padding: 10px 14px 14px;
    overflow: hidden;
  }
  .line {
    display: grid;
    grid-template-columns: minmax(0, auto) minmax(0, 1fr) minmax(0, auto);
    gap: 12px;
    font-family: 'Courier New', Courier, var(--font-mono);
    font-size: 11.5px;
    font-weight: 700;
    letter-spacing: 0.02em;
    white-space: pre;
    border-bottom: 1px solid #000;
    padding-bottom: 4px;
    min-height: 1.6em;
  }
  .l,
  .c,
  .r {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .c {
    text-align: center;
  }
  .r {
    text-align: right;
  }
  .body {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 12px;
  }
  .body i {
    display: block;
    height: 5px;
    background: #222;
    border-radius: 1px;
    opacity: 0.85;
  }
</style>
