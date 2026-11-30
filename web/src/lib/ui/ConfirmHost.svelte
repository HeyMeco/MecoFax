<script lang="ts">
  import Modal from './Modal.svelte';
  import { confirmState } from '../stores/confirm.svelte';
  import { t } from '../i18n/index.svelte';

  let open = $state(false);
  $effect(() => {
    open = !!confirmState.current;
  });

  function finish(ok: boolean) {
    const c = confirmState.current;
    confirmState.current = null;
    c?.resolve(ok);
  }
</script>

<Modal bind:open size="sm" title={confirmState.current?.title} onclose={() => finish(false)}>
  {#if confirmState.current?.message}
    <p class="text-2">{confirmState.current.message}</p>
  {/if}
  {#snippet footer()}
    <button class="btn" onclick={() => finish(false)}>{confirmState.current?.cancelLabel ?? t('common.cancel')}</button>
    <!-- svelte-ignore a11y_autofocus -->
    <button class="btn {confirmState.current?.danger ? 'danger' : 'primary'}" onclick={() => finish(true)} autofocus>
      {confirmState.current?.confirmLabel ?? t('common.ok')}
    </button>
  {/snippet}
</Modal>
