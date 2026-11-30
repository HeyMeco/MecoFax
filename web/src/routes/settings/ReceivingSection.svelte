<script lang="ts">
  import Section from './Section.svelte';
  import Field from '../../lib/ui/Field.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import ChipInput from '../../lib/ui/ChipInput.svelte';
  import { sd } from './draft.svelte';
  import { isManaged } from '../../lib/stores/app.svelte';
  import { t } from '../../lib/i18n/index.svelte';

  const d = $derived(sd.draft!);

  function validateBlocked(v: string): string | null {
    return /^\+?[\d\s\-/()]+\*?$|^\*$/.test(v) ? null : t('set.recv.blockedInvalid');
  }
  $effect(() => {
    sd.setClientError('receive.answer_delay_seconds', d.receive.answer_delay_seconds < 0 || d.receive.answer_delay_seconds > 60 ? t('set.rangeError', { min: 0, max: 60 }) : null);
    sd.setClientError('receive.retention_days', d.receive.retention_days < 0 ? t('set.rangeError', { min: 0, max: 3650 }) : null);
    sd.setClientError('storage.keep_sent_documents_days', d.storage.keep_sent_documents_days < 0 ? t('set.rangeError', { min: 0, max: 3650 }) : null);
  });
</script>

<Section title={t('set.recv.title')} description={t('set.recv.desc')}>
  <Switch bind:checked={d.receive.enabled} label={t('set.recv.enabled')} description={t('set.recv.enabledDesc')} disabled={isManaged('receive.enabled')} />
  <div class="grid-2">
    <Field label={t('set.recv.answerDelay')} for="r-delay" help={t('set.recv.answerDelayHelp')} managed={isManaged('receive.answer_delay_seconds')} error={sd.error('receive.answer_delay_seconds')}>
      <div class="unit">
        <input id="r-delay" type="number" min="0" max="60" class="input" bind:value={d.receive.answer_delay_seconds} disabled={isManaged('receive.answer_delay_seconds') || !d.receive.enabled} />
        <span>{t('set.seconds')}</span>
      </div>
    </Field>
  </div>
  <Switch bind:checked={d.receive.answer_tone} label={t('set.recv.answerTone')} description={t('set.recv.answerToneDesc')} disabled={isManaged('receive.answer_tone') || !d.receive.enabled} />
  <Switch bind:checked={d.receive.mark_read_on_open} label={t('set.recv.markRead')} description={t('set.recv.markReadDesc')} disabled={isManaged('receive.mark_read_on_open')} />
</Section>

<Section title={t('set.recv.blockTitle')} description={t('set.recv.blockDesc')}>
  <Switch bind:checked={d.receive.reject_anonymous} label={t('set.recv.rejectAnon')} description={t('set.recv.rejectAnonDesc')} disabled={isManaged('receive.reject_anonymous')} />
  <Field label={t('set.recv.blocked')} for="r-block" help={t('set.recv.blockedHelp')} managed={isManaged('receive.blocked_numbers')}>
    <ChipInput
      id="r-block"
      bind:values={d.receive.blocked_numbers}
      mono
      placeholder="0301234*"
      validate={validateBlocked}
      disabled={isManaged('receive.blocked_numbers')}
      ariaLabel={t('set.recv.blocked')}
    />
  </Field>
</Section>

<Section title={t('set.recv.storageTitle')} description={t('set.recv.storageDesc')}>
  <div class="grid-2">
    <Field
      label={t('set.recv.retention')}
      for="r-ret"
      managed={isManaged('receive.retention_days')}
      error={sd.error('receive.retention_days')}
      help={d.receive.retention_days > 0 ? t('set.recv.retentionAfter', { n: d.receive.retention_days }) : t('set.keepForever')}
    >
      <div class="unit">
        <input id="r-ret" type="number" min="0" class="input" bind:value={d.receive.retention_days} disabled={isManaged('receive.retention_days')} />
        <span>{t('set.days')}</span>
      </div>
    </Field>
    <Field
      label={t('set.recv.keepSent')}
      for="r-sent"
      managed={isManaged('storage.keep_sent_documents_days')}
      error={sd.error('storage.keep_sent_documents_days')}
      help={d.storage.keep_sent_documents_days > 0 ? t('set.recv.keepSentAfter', { n: d.storage.keep_sent_documents_days }) : t('set.keepForever')}
    >
      <div class="unit">
        <input id="r-sent" type="number" min="0" class="input" bind:value={d.storage.keep_sent_documents_days} disabled={isManaged('storage.keep_sent_documents_days')} />
        <span>{t('set.days')}</span>
      </div>
    </Field>
  </div>
</Section>

<style>
  .unit {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .unit input {
    max-width: 140px;
  }
  .unit span {
    color: var(--text-3);
    font-size: var(--fs-md);
  }
</style>
