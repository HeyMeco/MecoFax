<script lang="ts">
  import EmptyState from '../lib/ui/EmptyState.svelte';
  import { t } from '../lib/i18n/index.svelte';
</script>

<div class="page">
  <EmptyState title={t('nf.title')} text={t('nf.text')} illustration="search">
    <a class="btn primary" href="/">{t('nf.home')}</a>
  </EmptyState>
</div>
