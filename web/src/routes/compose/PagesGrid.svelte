<script lang="ts">
  // Page thumbnails with drag-to-reorder (mouse + touch long-press + keyboard).
  import { flip } from 'svelte/animate';
  import type { Rotation, Upload } from '../../lib/api/types';
  import type { GridItem } from './types';
  import PageImage from '../../lib/ui/PageImage.svelte';
  import { t } from '../../lib/i18n/index.svelte';
  import { RotateCcw, RotateCw, Copy, Trash2, Maximize2, GripVertical, PencilLine } from '@lucide/svelte';

  interface Props {
    items: GridItem[];
    uploads: Record<string, Upload>;
    /** Preview URL for an item (without w). */
    previewUrl: (it: GridItem) => string;
    onchange: (items: GridItem[]) => void;
    onopen: (index: number) => void;
    offset?: number; // page number offset (cover page)
    /** Edit the text behind a typed/plain-text page. */
    onedit?: (uploadId: string) => void;
  }
  let { items, uploads, previewUrl, onchange, onopen, offset = 0, onedit }: Props = $props();

  let gridEl: HTMLDivElement | undefined = $state();
  let dragKey = $state<string | null>(null);
  let ghost = $state<{ x: number; y: number; w: number; h: number; it: GridItem } | null>(null);
  let announce = $state('');

  let start: { x: number; y: number; key: string; ox: number; oy: number; w: number; h: number; pointerId: number; touch: boolean } | null = null;
  let longPress: ReturnType<typeof setTimeout> | null = null;
  let order: GridItem[] = [];

  const ROT: Rotation[] = ['0', '90', '180', '270'];
  function rotate(i: number, dir: 1 | -1) {
    const next = [...items];
    const r = ROT[(ROT.indexOf(next[i].rotation) + dir + 4) % 4];
    next[i] = { ...next[i], rotation: r };
    onchange(next);
  }
  function duplicate(i: number) {
    const next = [...items];
    next.splice(i + 1, 0, { ...items[i], key: `${items[i].key}-${Math.random().toString(36).slice(2, 7)}` });
    onchange(next);
  }
  function remove(i: number) {
    onchange(items.filter((_, j) => j !== i));
    announce = t('compose.pages.removed', { n: i + 1 + offset });
  }
  function move(i: number, to: number) {
    if (to < 0 || to >= items.length || to === i) return;
    const next = [...items];
    const [x] = next.splice(i, 1);
    next.splice(to, 0, x);
    onchange(next);
    announce = t('compose.pages.moved', { from: i + 1 + offset, to: to + 1 + offset });
    queueMicrotask(() => gridEl?.querySelector<HTMLElement>(`[data-key="${x.key}"]`)?.focus());
  }

  function onPointerDown(e: PointerEvent, it: GridItem) {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest('button')) return;
    const el = (e.currentTarget as HTMLElement).closest<HTMLElement>('[data-key]')!;
    const r = el.getBoundingClientRect();
    start = { x: e.clientX, y: e.clientY, key: it.key, ox: e.clientX - r.left, oy: e.clientY - r.top, w: r.width, h: r.height, pointerId: e.pointerId, touch: e.pointerType === 'touch' };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onCancel);
    if (start.touch) {
      longPress = setTimeout(() => {
        if (start) begin(start.x, start.y);
        navigator.vibrate?.(15);
      }, 320);
    }
  }

  function begin(x: number, y: number) {
    if (!start) return;
    const it = items.find((i) => i.key === start!.key);
    if (!it) return;
    dragKey = start.key;
    order = [...items];
    ghost = { x: x - start.ox, y: y - start.oy, w: start.w, h: start.h, it };
    document.addEventListener('touchmove', preventScroll, { passive: false });
    document.body.classList.add('dragging-page');
  }

  function preventScroll(e: TouchEvent) {
    if (dragKey) e.preventDefault();
  }

  function onMove(e: PointerEvent) {
    if (!start) return;
    if (!dragKey) {
      const dist = Math.hypot(e.clientX - start.x, e.clientY - start.y);
      if (start.touch) {
        if (dist > 8 && longPress) {
          clearTimeout(longPress);
          longPress = null;
          cleanup();
        }
        return;
      }
      if (dist < 6) return;
      begin(e.clientX, e.clientY);
    }
    if (!ghost || !gridEl) return;
    ghost = { ...ghost, x: e.clientX - start.ox, y: e.clientY - start.oy };
    // find the card under the pointer
    const cards = Array.from(gridEl.querySelectorAll<HTMLElement>('[data-key]'));
    let target = -1;
    let best = Infinity;
    for (let i = 0; i < cards.length; i++) {
      const r = cards[i].getBoundingClientRect();
      const cx = r.left + r.width / 2;
      const cy = r.top + r.height / 2;
      const d = Math.hypot(e.clientX - cx, (e.clientY - cy) * 1.4);
      if (d < best) {
        best = d;
        target = i;
      }
    }
    const from = order.findIndex((x) => x.key === dragKey);
    if (target >= 0 && target !== from) {
      const next = [...order];
      const [x] = next.splice(from, 1);
      next.splice(target, 0, x);
      order = next;
      onchange(next);
    }
    // auto-scroll near viewport edges
    if (e.clientY < 80) window.scrollBy(0, -12);
    else if (e.clientY > window.innerHeight - 80) window.scrollBy(0, 12);
  }

  function onUp() {
    if (dragKey) {
      const i = items.findIndex((x) => x.key === dragKey);
      announce = t('compose.pages.droppedAt', { n: i + 1 + offset });
    }
    cleanup();
  }
  function onCancel() {
    cleanup();
  }
  function cleanup() {
    if (longPress) clearTimeout(longPress);
    longPress = null;
    start = null;
    dragKey = null;
    ghost = null;
    window.removeEventListener('pointermove', onMove);
    window.removeEventListener('pointerup', onUp);
    window.removeEventListener('pointercancel', onCancel);
    document.removeEventListener('touchmove', preventScroll);
    document.body.classList.remove('dragging-page');
  }

  function onKey(e: KeyboardEvent, i: number) {
    if (e.target !== e.currentTarget) return;
    if ((e.altKey || e.ctrlKey || e.metaKey) && (e.key === 'ArrowLeft' || e.key === 'ArrowUp')) {
      e.preventDefault();
      move(i, i - 1);
    } else if ((e.altKey || e.ctrlKey || e.metaKey) && (e.key === 'ArrowRight' || e.key === 'ArrowDown')) {
      e.preventDefault();
      move(i, i + 1);
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault();
      (gridEl?.querySelectorAll<HTMLElement>('[data-key]')[i - 1])?.focus();
    } else if (e.key === 'ArrowRight') {
      e.preventDefault();
      (gridEl?.querySelectorAll<HTMLElement>('[data-key]')[i + 1])?.focus();
    } else if (e.key === 'Delete' || e.key === 'Backspace') {
      e.preventDefault();
      remove(i);
    } else if (e.key === 'r') {
      e.preventDefault();
      rotate(i, 1);
    } else if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      onopen(i);
    }
  }

  function landscape(it: GridItem) {
    return it.rotation === '90' || it.rotation === '270';
  }
</script>

<div class="grid" bind:this={gridEl} role="list" aria-label={t('compose.pages.title')} aria-describedby="pg-kbd-help">
  {#each items as it, i (it.key)}
    {@const up = uploads[it.upload_id]}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div
      class="card-p"
      class:dragging={dragKey === it.key}
      data-key={it.key}
      role="listitem"
      tabindex="0"
      aria-label={t('compose.pages.cardLabel', { n: i + 1 + offset, file: up?.filename ?? '', page: it.source_page + 1 })}
      animate:flip={{ duration: 180 }}
      onpointerdown={(e) => onPointerDown(e, it)}
      onkeydown={(e) => onKey(e, i)}
      ondblclick={() => onopen(i)}
    >
      <div class="thumb-wrap">
        <PageImage src={previewUrl(it)} width={180} alt="" landscape={landscape(it)} />
        <span class="num">{i + 1 + offset}</span>
        <span class="grip" aria-hidden="true"><GripVertical size={14} /></span>
        <div class="hover-acts">
          <button type="button" class="act" onclick={() => onopen(i)} title={t('compose.pages.open')} aria-label={t('compose.pages.open')}><Maximize2 size={15} /></button>
          {#if onedit && up?.kind === 'text'}
            <button type="button" class="act" onclick={() => onedit(it.upload_id)} title={t('compose.text.edit')} aria-label={t('compose.text.edit')}><PencilLine size={15} /></button>
          {/if}
        </div>
      </div>
      <div class="foot">
        <span class="src truncate" title={up?.filename}>{up?.filename ?? '…'}{up && up.source_pages > 1 ? ` · ${it.source_page + 1}` : ''}</span>
        <div class="tools">
          <button type="button" class="tb" onclick={() => rotate(i, -1)} title={t('compose.pages.rotateLeft')} aria-label={t('compose.pages.rotateLeft')}><RotateCcw size={14} /></button>
          <button type="button" class="tb" onclick={() => rotate(i, 1)} title={t('compose.pages.rotateRight')} aria-label={t('compose.pages.rotateRight')}><RotateCw size={14} /></button>
          <button type="button" class="tb" onclick={() => duplicate(i)} title={t('compose.pages.duplicate')} aria-label={t('compose.pages.duplicate')}><Copy size={14} /></button>
          <button type="button" class="tb del" onclick={() => remove(i)} title={t('compose.pages.remove')} aria-label={t('compose.pages.remove')}><Trash2 size={14} /></button>
        </div>
      </div>
    </div>
  {/each}
</div>
<p id="pg-kbd-help" class="kbd-help">{t('compose.pages.kbdHelp')}</p>
<div class="sr-only" aria-live="polite">{announce}</div>

{#if ghost}
  <div class="ghost" style:left="{ghost.x}px" style:top="{ghost.y}px" style:width="{ghost.w}px" aria-hidden="true">
    <PageImage src={previewUrl(ghost.it)} width={180} alt="" landscape={landscape(ghost.it)} />
  </div>
{/if}

<style>
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(140px, 1fr));
    gap: var(--sp-4);
  }
  .card-p {
    position: relative;
    border-radius: var(--r-md);
    padding: 8px;
    background: var(--surface-2);
    border: 1px solid var(--border);
    cursor: grab;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
    touch-action: manipulation;
    transition:
      border-color var(--dur-fast),
      box-shadow var(--dur-fast),
      opacity var(--dur-fast);
  }
  .card-p:hover {
    border-color: var(--border-strong);
    box-shadow: var(--shadow-sm);
  }
  .card-p:focus-visible {
    outline: 2px solid var(--focus);
    outline-offset: 2px;
  }
  .card-p.dragging {
    opacity: 0.35;
    border-style: dashed;
    border-color: var(--accent);
  }
  .thumb-wrap {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    aspect-ratio: 1 / 1.354;
  }
  .num {
    position: absolute;
    left: 6px;
    top: 6px;
    min-width: 22px;
    height: 22px;
    padding: 0 6px;
    border-radius: 11px;
    background: var(--text);
    color: var(--text-inverse);
    font-size: 11px;
    font-weight: 700;
    display: grid;
    place-items: center;
    box-shadow: var(--shadow-sm);
  }
  .grip {
    position: absolute;
    right: 6px;
    top: 6px;
    color: #888;
    opacity: 0;
    transition: opacity var(--dur-fast);
  }
  .hover-acts {
    position: absolute;
    inset: auto 6px 6px auto;
    display: flex;
    gap: 4px;
    opacity: 0;
    transition: opacity var(--dur-fast);
  }
  .card-p:hover .grip,
  .card-p:hover .hover-acts,
  .card-p:focus-within .hover-acts {
    opacity: 1;
  }
  .act {
    width: 30px;
    height: 30px;
    border-radius: 8px;
    border: 0;
    background: rgb(20 20 25 / 0.75);
    color: #fff;
    display: grid;
    place-items: center;
    cursor: pointer;
  }
  .act:hover {
    background: var(--accent);
  }
  .foot {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-top: 8px;
  }
  .src {
    font-size: var(--fs-xs);
    color: var(--text-3);
  }
  .tools {
    display: flex;
    justify-content: space-between;
  }
  .tb {
    width: 28px;
    height: 26px;
    border-radius: 6px;
    border: 0;
    background: none;
    color: var(--text-3);
    cursor: pointer;
    display: grid;
    place-items: center;
  }
  .tb:hover {
    background: var(--bg-active);
    color: var(--text);
  }
  .tb.del:hover {
    color: var(--danger);
    background: var(--danger-soft);
  }
  .kbd-help {
    font-size: var(--fs-xs);
    color: var(--text-3);
    margin-top: var(--sp-3);
  }
  .ghost {
    position: fixed;
    z-index: 1000;
    pointer-events: none;
    padding: 8px;
    transform: rotate(-3deg) scale(1.04);
    filter: drop-shadow(0 12px 24px rgb(0 0 0 / 0.3));
  }
  :global(body.dragging-page) {
    cursor: grabbing;
    user-select: none;
  }
  @media (hover: none) {
    .hover-acts {
      opacity: 1;
    }
  }
  @media (max-width: 480px) {
    .grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: var(--sp-3);
    }
  }
</style>
