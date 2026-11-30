<script lang="ts">
  import { ImageOff } from '@lucide/svelte';
  import { t } from '../i18n/index.svelte';

  interface Props {
    /** URL without the w param. */
    src: string;
    /** CSS display width in px used to pick sizes; srcset covers 1x/2x. */
    width: number;
    alt: string;
    landscape?: boolean;
    class?: string;
    eager?: boolean;
  }
  let { src, width, alt, landscape = false, class: cls = '', eager = false }: Props = $props();

  let loaded = $state(false);
  let failed = $state(false);
  let lastSrc = '';

  const sep = $derived(src.includes('?') ? '&' : '?');
  const w1 = $derived(Math.max(100, Math.ceil(width / 50) * 50));
  const url1 = $derived(`${src}${sep}w=${w1}`);
  const url2 = $derived(`${src}${sep}w=${Math.min(2400, w1 * 2)}`);

  $effect(() => {
    if (src !== lastSrc) {
      lastSrc = src;
      failed = false;
    }
  });
</script>

<div class="pi paper {cls}" class:landscape class:loaded>
  {#if failed}
    <div class="fail" role="img" aria-label={alt}>
      <ImageOff size={22} />
      <span>{t('common.previewFailed')}</span>
    </div>
  {:else}
    <img
      src={url1}
      srcset="{url1} 1x, {url2} 2x"
      {alt}
      loading={eager ? 'eager' : 'lazy'}
      decoding="async"
      draggable="false"
      onload={() => (loaded = true)}
      onerror={() => (failed = true)}
    />
  {/if}
</div>

<style>
  .pi {
    position: relative;
    aspect-ratio: 1728 / 2339;
    width: 100%;
    overflow: hidden;
    background: var(--paper);
  }
  .pi.landscape {
    aspect-ratio: 2339 / 1728;
  }
  .pi:not(.loaded)::before {
    content: '';
    position: absolute;
    inset: 0;
    background: linear-gradient(90deg, #f1f1f1 0%, #fafafa 50%, #f1f1f1 100%);
    background-size: 200% 100%;
    animation: shimmer 1.4s linear infinite;
  }
  img {
    position: relative;
    display: block;
    width: 100%;
    height: 100%;
    object-fit: contain;
    user-select: none;
  }
  .fail {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 6px;
    color: #777;
    font-size: var(--fs-xs);
    background: #f4f4f4;
  }
</style>
