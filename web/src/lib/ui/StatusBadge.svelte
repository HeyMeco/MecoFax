<script lang="ts">
  import type { JobStatus } from '../api/types';
  import { jobStatusLabel, jobTone } from '../domain';
  import { t } from '../i18n/index.svelte';

  let { job, fax }: { job?: JobStatus; fax?: 'ok' | 'partial' | 'failed' } = $props();
  const tone = $derived(job ? jobTone(job) : fax === 'partial' ? 'warning' : fax === 'failed' ? 'danger' : 'success');
  const label = $derived(job ? jobStatusLabel(job) : fax === 'partial' ? t('inbox.status.partial') : fax === 'failed' ? t('inbox.status.failed') : t('inbox.status.ok'));
</script>

<span class="badge {tone === 'neutral' ? '' : tone}">
  {#if job === 'sending'}<span class="live" aria-hidden="true"></span>{/if}
  {label}
</span>

<style>
  .live {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: currentColor;
    animation: pulse 1.2s ease-in-out infinite;
  }
</style>
