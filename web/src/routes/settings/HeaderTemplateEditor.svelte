<script lang="ts">
  import { t, type MessageKey } from '../../lib/i18n/index.svelte';
  import { tick } from 'svelte';

  interface Props {
    value: string;
    disabled?: boolean;
  }
  let { value = $bindable(), disabled = false }: Props = $props();

  const parts = $derived.by(() => {
    const s = value.split('|');
    return [s[0] ?? '', s[1] ?? '', s.slice(2).join('|')];
  });

  let inputs: HTMLInputElement[] = $state([]);
  let focused = $state(0);
  const caret: [number, number][] = [
    [0, 0],
    [0, 0],
    [0, 0],
  ];

  function setPart(i: number, v: string) {
    const p = [...parts];
    p[i] = v.replace(/\|/g, '');
    value = p.join('|');
  }

  function remember(i: number) {
    const el = inputs[i];
    if (el) caret[i] = [el.selectionStart ?? el.value.length, el.selectionEnd ?? el.value.length];
    focused = i;
  }

  async function insert(token: string) {
    const i = focused;
    const cur = parts[i];
    const [s, e] = caret[i][1] ? caret[i] : [cur.length, cur.length];
    const needSpace = s > 0 && cur[s - 1] !== ' ' ? ' ' : '';
    const next = cur.slice(0, s) + needSpace + token + cur.slice(e);
    setPart(i, next);
    await tick();
    const pos = s + needSpace.length + token.length;
    inputs[i]?.focus();
    inputs[i]?.setSelectionRange(pos, pos);
    caret[i] = [pos, pos];
  }

  const chips: { token: string; label: MessageKey }[] = [
    { token: '{date}', label: 'set.tpl.date' },
    { token: '{station_name}', label: 'set.tpl.stationName' },
    { token: '{station_id}', label: 'set.tpl.stationId' },
    { token: '{recipient}', label: 'set.tpl.recipient' },
    { token: '{recipient_number}', label: 'set.tpl.recipientNumber' },
    { token: '{subject}', label: 'set.tpl.subject' },
    { token: '{page_label} {page}/{pages}', label: 'set.tpl.pageXofY' },
  ];
  const labels: MessageKey[] = ['set.tpl.left', 'set.tpl.center', 'set.tpl.right'];
</script>

<div class="hte">
  <div class="parts">
    {#each [0, 1, 2] as i (i)}
      <div class="part">
        <label class="small muted" for="hte-{i}">{t(labels[i])}</label>
        <input
          id="hte-{i}"
          bind:this={inputs[i]}
          class="input mono sm"
          class:focusedpart={focused === i}
          value={parts[i]}
          {disabled}
          oninput={(e) => {
            setPart(i, (e.currentTarget as HTMLInputElement).value);
            remember(i);
          }}
          onfocus={() => remember(i)}
          onkeyup={() => remember(i)}
          onclick={() => remember(i)}
        />
      </div>
    {/each}
  </div>
  <div class="chips" role="group" aria-label={t('set.tpl.insert')}>
    <span class="small muted">{t('set.tpl.insertInto', { part: t(labels[focused]) })}</span>
    {#each chips as c (c.token)}
      <button type="button" class="chip" {disabled} title={c.token} onmousedown={(e) => e.preventDefault()} onclick={() => insert(c.token)}>
        + {t(c.label)}
      </button>
    {/each}
  </div>
</div>

<style>
  .hte {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .parts {
    display: grid;
    grid-template-columns: 1.4fr 1fr 1fr;
    gap: var(--sp-2);
  }
  @media (max-width: 640px) {
    .parts {
      grid-template-columns: 1fr;
    }
  }
  .part label {
    display: block;
    margin-bottom: 4px;
  }
  .focusedpart {
    border-color: color-mix(in srgb, var(--accent) 50%, var(--border-strong));
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .chips > span {
    margin-right: 4px;
  }
  .chip {
    height: 26px;
    padding: 0 10px;
    border-radius: var(--r-full);
    border: 1px dashed var(--border-strong);
    background: var(--bg-elev);
    color: var(--text-2);
    font: inherit;
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  .chip:hover:not(:disabled) {
    border-color: var(--accent);
    color: var(--accent-soft-text);
    background: var(--accent-soft);
  }
  .small {
    font-size: var(--fs-sm);
  }
</style>
