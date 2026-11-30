<script lang="ts">
  import Modal from '../ui/Modal.svelte';
  import { t, type MessageKey } from '../i18n/index.svelte';

  let { open = $bindable() }: { open: boolean } = $props();

  const groups: { title: MessageKey; items: [string[], MessageKey][] }[] = [
    {
      title: 'shortcuts.global',
      items: [
        [['c'], 'shortcuts.compose'],
        [['/'], 'shortcuts.search'],
        [['g', 'i'], 'shortcuts.goInbox'],
        [['g', 'o'], 'shortcuts.goOutbox'],
        [['g', 'd'], 'shortcuts.goDashboard'],
        [['g', 'p'], 'shortcuts.goPhonebook'],
        [['?'], 'shortcuts.help'],
      ],
    },
    {
      title: 'shortcuts.inbox',
      items: [
        [['j'], 'shortcuts.next'],
        [['k'], 'shortcuts.prev'],
        [['Enter'], 'shortcuts.open'],
        [['x'], 'shortcuts.select'],
        [['e'], 'shortcuts.archive'],
        [['s'], 'shortcuts.star'],
        [['u'], 'shortcuts.unread'],
        [['#'], 'shortcuts.delete'],
        [['Esc'], 'shortcuts.close'],
      ],
    },
    {
      title: 'shortcuts.viewer',
      items: [
        [['←', '→'], 'shortcuts.pages'],
        [['+', '−'], 'shortcuts.zoom'],
        [['r'], 'shortcuts.rotate'],
      ],
    },
  ];
</script>

<Modal bind:open title={t('shortcuts.title')} size="lg">
  <div class="cols">
    {#each groups as g (g.title)}
      <section>
        <h3>{t(g.title)}</h3>
        <dl>
          {#each g.items as [keys, label] (label)}
            <dt>{#each keys as k, i (i)}{#if i > 0}<span class="then"> </span>{/if}<kbd>{k}</kbd>{/each}</dt>
            <dd>{t(label)}</dd>
          {/each}
        </dl>
      </section>
    {/each}
  </div>
</Modal>

<style>
  .cols {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: var(--sp-6);
  }
  h3 {
    font-size: var(--fs-sm);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-3);
    margin-bottom: var(--sp-3);
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 8px 12px;
    margin: 0;
    align-items: center;
  }
  dt {
    white-space: nowrap;
  }
  dd {
    margin: 0;
    font-size: var(--fs-md);
    color: var(--text-2);
  }
  .then {
    display: inline-block;
    width: 4px;
  }
</style>
