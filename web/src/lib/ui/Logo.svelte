<script lang="ts">
  let { size = 32, withText = false }: { size?: number; withText?: boolean } = $props();
</script>

<span class="logo" style:--s="{size}px">
  <svg viewBox="0 0 64 64" width={size} height={size} aria-hidden="true">
    <rect width="64" height="64" rx="14" fill="#e11d48" />
    <text x="32" y="32" dy="0.35em" text-anchor="middle" font-family="ui-sans-serif, system-ui, -apple-system, sans-serif" font-size="32" font-weight="600" fill="#ffffff">M</text>
  </svg>
  {#if withText}<span class="name">MecoFax</span>{/if}
</span>

<style>
  .logo {
    display: inline-flex;
    align-items: center;
    gap: 10px;
  }
  svg {
    display: block;
    flex-shrink: 0;
  }
  .name {
    font-weight: 700;
    font-size: calc(var(--s) * 0.56);
    letter-spacing: -0.02em;
  }
</style>
