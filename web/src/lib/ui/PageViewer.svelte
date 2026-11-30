<script lang="ts">
  // Continuous-scroll page viewer with thumbnails, zoom, fit modes and view rotation.
  import { onMount } from 'svelte';
  import PageImage from './PageImage.svelte';
  import { t } from '../i18n/index.svelte';
  import { prefs } from '../stores/prefs.svelte';
  import { isTypingTarget } from '../util/keys';
  import { ZoomIn, ZoomOut, RotateCw, ChevronUp, ChevronDown, MoveHorizontal, Maximize } from '@lucide/svelte';

  interface Props {
    /** Returns the preview URL (without w) for page index i (0-based). */
    pageUrl: (i: number) => string;
    pages: number;
    /** Extra label for page i (e.g. "Cover"). */
    pageLabel?: (i: number) => string | null;
    keyboard?: boolean;
    thumbs?: boolean;
    initial?: number;
  }
  let { pageUrl, pages, pageLabel, keyboard = true, thumbs = true, initial = 0 }: Props = $props();

  const RATIO = 2339 / 1728;
  let scroller: HTMLDivElement | undefined = $state();
  let cw = $state(800);
  let ch = $state(600);
  let zoom = $state(1); // multiplier on the fit size
  let rotation = $state(0);
  let current = $state(0);
  const fit = $derived(prefs.viewerFit);

  const rotated = $derived(rotation % 180 !== 0);
  const aspect = $derived(rotated ? 1 / RATIO : RATIO); // height / width of the displayed box
  const baseW = $derived.by(() => {
    const availW = Math.max(200, cw - 48);
    const availH = Math.max(200, ch - 48);
    if (fit === 'page') return Math.min(availW, availH / aspect);
    return Math.min(availW, 980);
  });
  const boxW = $derived(Math.round(baseW * zoom));
  const boxH = $derived(Math.round(boxW * aspect));
  // width of the unrotated image
  const imgW = $derived(rotated ? boxH : boxW);

  onMount(() => {
    if (!scroller) return;
    const ro = new ResizeObserver(() => {
      cw = scroller!.clientWidth;
      ch = scroller!.clientHeight;
    });
    ro.observe(scroller);
    if (initial > 0) {
      requestAnimationFrame(() => {
        const el = scroller?.querySelector<HTMLElement>(`[data-page="${initial}"]`);
        if (el && scroller) scroller.scrollTop = el.offsetTop - 16;
        current = initial;
      });
    }
    return () => ro.disconnect();
  });

  function onScroll() {
    if (!scroller) return;
    const items = scroller.querySelectorAll<HTMLElement>('[data-page]');
    const mid = scroller.scrollTop + scroller.clientHeight / 3;
    let cur = 0;
    items.forEach((el, i) => {
      if (el.offsetTop <= mid) cur = i;
    });
    current = cur;
  }

  export function goTo(i: number) {
    const idx = Math.max(0, Math.min(pages - 1, i));
    const el = scroller?.querySelector<HTMLElement>(`[data-page="${idx}"]`);
    if (el && scroller) scroller.scrollTo({ top: el.offsetTop - 16, behavior: 'smooth' });
    current = idx;
  }

  function zoomBy(f: number) {
    zoom = Math.max(0.4, Math.min(4, Math.round(zoom * f * 100) / 100));
  }
  function setFit(f: 'width' | 'page') {
    prefs.viewerFit = f;
    zoom = 1;
  }

  function onKey(e: KeyboardEvent) {
    if (!keyboard || e.metaKey || e.ctrlKey || e.altKey || isTypingTarget(e.target)) return;
    if (document.querySelector('dialog[open]')) return;
    if (e.key === 'ArrowRight' || e.key === 'PageDown') {
      e.preventDefault();
      goTo(current + 1);
    } else if (e.key === 'ArrowLeft' || e.key === 'PageUp') {
      e.preventDefault();
      goTo(current - 1);
    } else if (e.key === '+' || e.key === '=') {
      zoomBy(1.2);
    } else if (e.key === '-') {
      zoomBy(1 / 1.2);
    } else if (e.key === 'r') {
      rotation = (rotation + 90) % 360;
    } else if (e.key === '0') {
      zoom = 1;
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="pv">
  {#if thumbs && pages > 1}
    <div class="thumbs" role="tablist" aria-label={t('viewer.pages')}>
      {#each Array(pages) as _, i (i)}
        <button
          class="th"
          class:active={i === current}
          role="tab"
          aria-selected={i === current}
          aria-label={t('viewer.pageN', { n: i + 1 })}
          onclick={() => goTo(i)}
        >
          <PageImage src={pageUrl(i)} width={90} alt="" />
          <span class="th-n">{pageLabel?.(i) ?? i + 1}</span>
        </button>
      {/each}
    </div>
  {/if}
  <div class="stage">
    <div class="tools" role="toolbar" aria-label={t('viewer.tools')}>
      <div class="grp">
        <button class="btn ghost icon sm" onclick={() => goTo(current - 1)} disabled={current === 0} aria-label={t('viewer.prev')}><ChevronUp size={16} /></button>
        <span class="pg tabular">{t('viewer.pageOf', { n: current + 1, total: pages })}</span>
        <button class="btn ghost icon sm" onclick={() => goTo(current + 1)} disabled={current >= pages - 1} aria-label={t('viewer.next')}><ChevronDown size={16} /></button>
      </div>
      <div class="grp">
        <button class="btn ghost icon sm" onclick={() => zoomBy(1 / 1.2)} aria-label={t('viewer.zoomOut')}><ZoomOut size={16} /></button>
        <button class="btn ghost sm zl tabular" onclick={() => (zoom = 1)} title={t('viewer.resetZoom')}>{Math.round(zoom * 100)}%</button>
        <button class="btn ghost icon sm" onclick={() => zoomBy(1.2)} aria-label={t('viewer.zoomIn')}><ZoomIn size={16} /></button>
        <span class="sep"></span>
        <button class="btn ghost icon sm" class:on={fit === 'width' && zoom === 1} onclick={() => setFit('width')} aria-label={t('viewer.fitWidth')} title={t('viewer.fitWidth')}><MoveHorizontal size={16} /></button>
        <button class="btn ghost icon sm" class:on={fit === 'page' && zoom === 1} onclick={() => setFit('page')} aria-label={t('viewer.fitPage')} title={t('viewer.fitPage')}><Maximize size={16} /></button>
        <button class="btn ghost icon sm" onclick={() => (rotation = (rotation + 90) % 360)} aria-label={t('viewer.rotate')} title={t('viewer.rotate')}><RotateCw size={16} /></button>
      </div>
    </div>
    <div class="scroller" bind:this={scroller} onscroll={onScroll} tabindex="-1">
      {#each Array(pages) as _, i (i)}
        <div class="pagebox" data-page={i} style:width="{boxW}px" style:height="{boxH}px">
          <div
            class="rot"
            style:width="{imgW}px"
            style:transform="translate(-50%, -50%) rotate({rotation}deg)"
          >
            <PageImage src={pageUrl(i)} width={imgW} alt={t('viewer.pageN', { n: i + 1 })} eager={i < 2} />
          </div>
          {#if pageLabel?.(i)}<span class="plabel">{pageLabel(i)}</span>{/if}
        </div>
      {/each}
    </div>
  </div>
</div>

<style>
  .pv {
    display: flex;
    height: 100%;
    min-height: 0;
    background: var(--bg-sunken);
  }
  .thumbs {
    width: 116px;
    flex-shrink: 0;
    overflow-y: auto;
    padding: var(--sp-3);
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    border-right: 1px solid var(--border);
    background: var(--bg);
  }
  .th {
    border: 2px solid transparent;
    border-radius: 6px;
    padding: 2px;
    background: none;
    cursor: pointer;
    position: relative;
  }
  .th.active {
    border-color: var(--accent);
  }
  .th-n {
    display: block;
    text-align: center;
    font-size: var(--fs-xs);
    color: var(--text-3);
    margin-top: 4px;
  }
  .th.active .th-n {
    color: var(--accent);
    font-weight: 700;
  }
  .stage {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    position: relative;
  }
  .tools {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: 6px var(--sp-3);
    border-bottom: 1px solid var(--border);
    background: var(--bg-elev);
    flex-wrap: wrap;
  }
  .grp {
    display: flex;
    align-items: center;
    gap: 2px;
  }
  .pg {
    font-size: var(--fs-sm);
    color: var(--text-2);
    padding: 0 6px;
    white-space: nowrap;
  }
  .zl {
    min-width: 56px;
    font-size: var(--fs-xs);
  }
  .on {
    background: var(--bg-active) !important;
    color: var(--accent);
  }
  .sep {
    width: 1px;
    height: 18px;
    background: var(--border);
    margin: 0 4px;
  }
  .scroller {
    flex: 1;
    overflow: auto;
    padding: var(--sp-6);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-5);
    outline: none;
  }
  .pagebox {
    position: relative;
    flex-shrink: 0;
  }
  .rot {
    position: absolute;
    left: 50%;
    top: 50%;
    transition: transform var(--dur) var(--ease);
  }
  .plabel {
    position: absolute;
    top: 8px;
    right: 8px;
    font-size: var(--fs-xs);
    background: var(--accent);
    color: #fff;
    padding: 2px 8px;
    border-radius: var(--r-full);
    font-weight: 600;
  }
  @media (max-width: 760px) {
    .thumbs {
      display: none;
    }
    .scroller {
      padding: var(--sp-3);
      gap: var(--sp-3);
    }
  }
</style>
