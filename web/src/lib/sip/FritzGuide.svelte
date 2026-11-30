<script lang="ts">
  import { t, type MessageKey } from '../i18n/index.svelte';
  import { ExternalLink } from '@lucide/svelte';

  let { compact = false }: { compact?: boolean } = $props();

  const steps: { title: MessageKey; text: MessageKey; path?: string[] }[] = [
    { title: 'set.fritz.s1', text: 'set.fritz.s1t' },
    { title: 'set.fritz.s2', text: 'set.fritz.s2t', path: ['Telefonie', 'Telefoniegeräte', 'Neues Gerät einrichten'] },
    { title: 'set.fritz.s3', text: 'set.fritz.s3t', path: ['Telefon (mit und ohne Anrufbeantworter)', 'LAN/WLAN (IP-Telefon)'] },
    { title: 'set.fritz.s4', text: 'set.fritz.s4t' },
    { title: 'set.fritz.s5', text: 'set.fritz.s5t' },
    { title: 'set.fritz.s6', text: 'set.fritz.s6t' },
    { title: 'set.fritz.s7', text: 'set.fritz.s7t' },
  ];
</script>

<div class="fg" class:compact>
  <ol>
    {#each steps as s, i (s.title)}
      <li>
        <span class="num" aria-hidden="true">{i + 1}</span>
        <div class="txt">
          <div class="tt">{t(s.title)}</div>
          {#if s.path}
            <div class="path" aria-label={s.path.join(' → ')}>
              {#each s.path as p, j (p)}
                {#if j > 0}<span class="arr" aria-hidden="true">›</span>{/if}<span class="crumb">{p}</span>
              {/each}
            </div>
          {/if}
          <div class="ds">
            {t(s.text)}
            {#if i === 0}
              <a href="http://fritz.box" target="_blank" rel="noopener noreferrer" class="ext">http://fritz.box <ExternalLink size={12} /></a>
            {/if}
          </div>
        </div>
      </li>
    {/each}
  </ol>
  <div class="tip">
    <strong>{t('set.fritz.registrarTip')}</strong>
    <code>fritz.box</code>
    <span class="muted">{t('common.or')}</span>
    <code>192.168.178.1</code>
  </div>
</div>

<style>
  .fg {
    font-size: var(--fs-md);
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    counter-reset: step;
    position: relative;
  }
  li {
    display: flex;
    gap: var(--sp-3);
    position: relative;
  }
  li:not(:last-child)::after {
    content: '';
    position: absolute;
    left: 12px;
    top: 28px;
    bottom: calc(-1 * var(--sp-3) + 2px);
    width: 2px;
    background: var(--border);
  }
  .num {
    width: 26px;
    height: 26px;
    flex-shrink: 0;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    font-weight: 700;
    font-size: var(--fs-sm);
    display: grid;
    place-items: center;
    position: relative;
    z-index: 1;
  }
  .txt {
    min-width: 0;
    padding-top: 2px;
  }
  .tt {
    font-weight: 600;
  }
  .ds {
    color: var(--text-2);
    font-size: var(--fs-sm);
    margin-top: 2px;
    line-height: 1.5;
  }
  .compact .ds {
    font-size: var(--fs-xs);
  }
  .path {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    margin-top: 4px;
  }
  .crumb {
    display: inline-block;
    padding: 1px 8px;
    border-radius: var(--r-sm);
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--text);
  }
  .arr {
    color: var(--text-3);
  }
  .ext {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    font-weight: 600;
  }
  .tip {
    margin-top: var(--sp-4);
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    padding: var(--sp-3);
    border-radius: var(--r-md);
    background: var(--info-soft);
    color: var(--info-soft-text);
    font-size: var(--fs-sm);
  }
  .tip code {
    background: var(--bg-elev);
    color: var(--text);
    padding: 1px 6px;
    border-radius: 4px;
  }
</style>
