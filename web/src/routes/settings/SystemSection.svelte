<script lang="ts">
  import { onMount, tick } from 'svelte';
  import Section from './Section.svelte';
  import Segmented from '../../lib/ui/Segmented.svelte';
  import Switch from '../../lib/ui/Switch.svelte';
  import { api } from '../../lib/api/client';
  import type { LogLine, SystemInfo } from '../../lib/api/types';
  import { t, fmtDuration, fmtBytes, fmtTime, fmtNumber } from '../../lib/i18n/index.svelte';
  import { errorText } from '../../lib/domain';
  import { RefreshCw, Search } from '@lucide/svelte';

  let info = $state<SystemInfo | null>(null);
  let infoError = $state<string | null>(null);
  let logs = $state<LogLine[]>([]);
  let level = $state<'error' | 'warn' | 'info' | 'debug'>('info');
  let filter = $state('');
  let auto = $state(true);
  let loadingLogs = $state(false);
  let box: HTMLDivElement | undefined = $state();

  async function loadInfo() {
    try {
      info = await api.get<SystemInfo>('/system');
      infoError = null;
    } catch (e) {
      infoError = errorText(e);
    }
  }
  async function loadLogs() {
    loadingLogs = true;
    try {
      const r = await api.get<LogLine[] | { items: LogLine[] }>('/system/logs', { level, limit: 500 });
      const items = Array.isArray(r) ? r : r.items;
      const atTop = !box || box.scrollTop < 8;
      logs = [...items].sort((a, b) => b.at.localeCompare(a.at));
      if (atTop) {
        await tick();
        box?.scrollTo({ top: 0 });
      }
    } catch {
      /* keep old */
    } finally {
      loadingLogs = false;
    }
  }

  onMount(() => {
    void loadInfo();
  });
  $effect(() => {
    void level;
    void loadLogs();
  });
  $effect(() => {
    if (!auto) return;
    const iv = setInterval(() => {
      void loadLogs();
      void loadInfo();
    }, 3000);
    return () => clearInterval(iv);
  });

  const shown = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return logs;
    return logs.filter((l) => l.message.toLowerCase().includes(q) || l.target.toLowerCase().includes(q));
  });

  function tone(l: LogLine['level']) {
    return l === 'error' ? 'danger' : l === 'warn' ? 'warning' : l === 'info' ? 'info' : '';
  }
</script>

<Section title={t('set.sys.aboutTitle')} description={t('set.sys.aboutDesc')}>
  {#if infoError}
    <p class="error-text">{infoError}</p>
  {:else if !info}
    <div class="skeleton" style="height:120px"></div>
  {:else}
    <dl class="facts">
      <div><dt>{t('set.sys.version')}</dt><dd class="mono">MecoFax {info.version}</dd></div>
      <div><dt>{t('set.sys.uptime')}</dt><dd>{fmtDuration(info.uptime_secs)}</dd></div>
      <div><dt>{t('set.sys.activeCalls')}</dt><dd class="tabular">{fmtNumber(info.active_calls)}</dd></div>
      <div><dt>{t('set.sys.diskFree')}</dt><dd>{fmtBytes(info.disk_free_bytes)}</dd></div>
      <div><dt>{t('set.sys.dbSize')}</dt><dd>{fmtBytes(info.db_size_bytes)}</dd></div>
      <div class="wide"><dt>{t('set.sys.dataDir')}</dt><dd class="mono">{info.data_dir}</dd></div>
      <div class="wide"><dt>{t('set.sys.configFile')}</dt><dd class="mono">{info.config_file ?? t('set.sys.noConfig')}</dd></div>
    </dl>
    <p class="muted small">{t('set.sys.docs')} <code>README.md</code> · <code>docs/API.md</code> · <code>docs/ARCHITECTURE.md</code></p>
  {/if}
</Section>

<section class="card logs-card" aria-labelledby="logs-h">
  <div class="logs-head">
    <div>
      <h2 id="logs-h">{t('set.sys.logsTitle')}</h2>
      <p class="muted small">{t('set.sys.logsDesc')}</p>
    </div>
    <div class="tools">
      <Segmented
        bind:value={level}
        size="sm"
        label={t('set.sys.level')}
        options={[
          { value: 'error' as const, label: t('set.sys.lvError') },
          { value: 'warn' as const, label: t('set.sys.lvWarn') },
          { value: 'info' as const, label: 'Info' },
          { value: 'debug' as const, label: 'Debug' },
        ]}
      />
      <div class="search">
        <Search size={14} />
        <input class="input sm" type="search" bind:value={filter} placeholder={t('set.sys.filter')} aria-label={t('set.sys.filter')} />
      </div>
      <Switch size="sm" bind:checked={auto} label={t('set.sys.auto')} />
      <button class="btn sm icon" aria-label={t('common.refresh')} title={t('common.refresh')} onclick={loadLogs} disabled={loadingLogs}><RefreshCw size={14} /></button>
    </div>
  </div>
  <div class="logbox" bind:this={box} role="log" aria-live="off">
    {#if shown.length === 0}
      <div class="empty muted small">{loadingLogs ? t('common.loading') : t('set.sys.noLogs')}</div>
    {:else}
      <table>
        <tbody>
          {#each shown as l, i (l.at + i)}
            <tr class={l.level}>
              <td class="ts">{fmtTime(l.at)}<span class="sec">:{new Date(l.at).getSeconds().toString().padStart(2, '0')}</span></td>
              <td class="lv"><span class="badge {tone(l.level)}">{l.level.toUpperCase()}</span></td>
              <td class="tg">{l.target}</td>
              <td class="msg">{l.message}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </div>
</section>

<style>
  .facts {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    gap: var(--sp-4);
    margin: 0;
  }
  .facts .wide {
    grid-column: 1 / -1;
  }
  dt {
    font-size: var(--fs-xs);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-3);
    font-weight: 600;
  }
  dd {
    margin: 4px 0 0;
    font-weight: 560;
    overflow-wrap: anywhere;
  }
  .small {
    font-size: var(--fs-sm);
  }
  .logs-card {
    overflow: hidden;
  }
  .logs-head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    justify-content: space-between;
    gap: var(--sp-3);
    padding: var(--sp-5) var(--sp-5) var(--sp-4);
    border-bottom: 1px solid var(--border);
  }
  .logs-head h2 {
    font-size: var(--fs-lg);
  }
  .tools {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
  }
  .search {
    position: relative;
  }
  .search :global(svg) {
    position: absolute;
    left: 10px;
    top: 50%;
    transform: translateY(-50%);
    color: var(--text-3);
  }
  .search .input {
    padding-left: 30px;
    width: 200px;
  }
  .logbox {
    max-height: 480px;
    overflow: auto;
    background: var(--bg-sunken);
    font-family: var(--font-mono);
    font-size: 12.5px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  td {
    padding: 4px 10px;
    vertical-align: top;
    border-bottom: 1px solid color-mix(in srgb, var(--border) 60%, transparent);
  }
  .ts {
    white-space: nowrap;
    color: var(--text-3);
    width: 1%;
  }
  .sec {
    opacity: 0.7;
  }
  .lv {
    width: 1%;
  }
  .lv .badge {
    height: 18px;
    font-size: 10px;
    font-family: var(--font-sans);
  }
  .tg {
    color: var(--text-3);
    white-space: nowrap;
    width: 1%;
  }
  .msg {
    color: var(--text);
    overflow-wrap: anywhere;
  }
  tr.error .msg {
    color: var(--danger);
  }
  tr.warn .msg {
    color: var(--warning);
  }
  tr.debug .msg,
  tr.trace .msg {
    color: var(--text-3);
  }
  .empty {
    padding: var(--sp-6);
    text-align: center;
    font-family: var(--font-sans);
  }
  @media (max-width: 640px) {
    .tg {
      display: none;
    }
    .search .input {
      width: 100%;
    }
  }
</style>
